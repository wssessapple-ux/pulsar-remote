//! 被控端会话编排：配对确认、WebRTC 协商报文流转。
//!
//! Agent 作为 Offerer：配对批准后建立 PeerConnection 并发出 Offer，
//! 后续 Answer / ICE 候选经信令双向交换；本地收集到的 ICE 候选再回传 Broker。

use std::sync::{Arc, Mutex};

use pulsar_shared::{IdentityFingerprint, SignalingMessage};
use tokio::sync::mpsc;

use crate::config::AgentConfig;
use crate::input_channel::InputIngestor;
use crate::platform::{default_capture, default_encode, default_input};
use crate::runtime::AgentCounters;
use crate::signaling::{BrokerConnection, SignalClientError};
use crate::webrtc::WebrtcSession;

/// 单次配对会话的运行状态。
pub struct AgentSession {
    config: AgentConfig,
    agent_fingerprint: IdentityFingerprint,
    ingestor: Arc<Mutex<InputIngestor>>,
    counters: Arc<AgentCounters>,
    webrtc: Option<WebrtcSession>,
    ice_rx: Option<mpsc::Receiver<String>>,
    /// 实际生效的编码器后端名（硬编/软编/占位），供日志与面板上报。
    encoder_label: String,
}

impl AgentSession {
    pub fn new(config: AgentConfig, agent_fingerprint: IdentityFingerprint) -> Self {
        let backend = default_input(config.mock_source);
        let counters: Arc<AgentCounters> = Arc::default();
        let ingestor = Arc::new(Mutex::new(InputIngestor::new(backend)));
        if let Ok(mut handle) = ingestor.lock() {
            handle.attach_counters(counters.clone());
        }
        Self {
            config,
            agent_fingerprint,
            ingestor,
            counters,
            webrtc: None,
            ice_rx: None,
            encoder_label: String::new(),
        }
    }

    /// 取共享计数句柄，供运行期刷新任务快照到 GUI 状态。
    pub fn counters(&self) -> Arc<AgentCounters> {
        self.counters.clone()
    }

    /// 实际生效的编码器后端名（硬编/软编/占位）。
    pub fn encoder_label(&self) -> &str {
        &self.encoder_label
    }

    /// 阻塞运行直到挂断、报错或连接关闭。
    pub async fn run(&mut self, conn: &mut BrokerConnection) -> Result<(), SignalClientError> {
        loop {
            tokio::select! {
                incoming = conn.recv() => {
                    let msg = match incoming? {
                        None => {
                            tracing::info!("信令连接已关闭");
                            break;
                        }
                        Some(msg) => msg,
                    };
                    match msg {
                        SignalingMessage::Bye { reason } => {
                            tracing::info!(reason, "收到挂断报文，退出会话");
                            break;
                        }
                        SignalingMessage::Error { code, message } => {
                            tracing::warn!(?code, message, "Broker 回传信令错误");
                            break;
                        }
                        other => self.handle(other, conn).await?,
                    }
                }
                candidate = async_recv_ice(&mut self.ice_rx) => {
                    if let Some(candidate) = candidate {
                        conn.send(&SignalingMessage::IceCandidate { candidate })
                            .await?;
                    }
                }
            }
        }

        if let Some(webrtc) = &self.webrtc {
            webrtc.close().await;
        }
        Ok(())
    }

    /// 处理单条非终止报文。
    async fn handle(
        &mut self,
        msg: SignalingMessage,
        conn: &mut BrokerConnection,
    ) -> Result<(), SignalClientError> {
        match msg {
            SignalingMessage::PairingRequest {
                viewer_fingerprint, ..
            } => {
                tracing::info!(
                    viewer_fp = %viewer_fingerprint.as_str(),
                    "收到 Viewer 配对请求，本地自动确认（真机授权确认待落地）"
                );
                let approved = SignalingMessage::PairingApproved {
                    agent_fingerprint: self.agent_fingerprint.clone(),
                    session: self.config.session.clone(),
                };
                conn.send(&approved).await?;

                if self.config.webrtc {
                    self.start_webrtc(conn).await?;
                }
            }
            SignalingMessage::Answer { sdp } => match &self.webrtc {
                Some(webrtc) => webrtc
                    .apply_answer(sdp)
                    .await
                    .map_err(|e| SignalClientError::Io(e.to_string()))?,
                None => tracing::warn!("收到 Answer 但本地 PeerConnection 尚未建立"),
            },
            SignalingMessage::IceCandidate { candidate } => match &self.webrtc {
                Some(webrtc) => webrtc
                    .add_remote_candidate(candidate)
                    .await
                    .map_err(|e| SignalClientError::Io(e.to_string()))?,
                None => tracing::debug!("ICE 候选到达但 PeerConnection 尚未建立，丢弃"),
            },
            SignalingMessage::Offer { .. } => {
                tracing::warn!("Agent 作为 Offerer，收到非预期 Offer");
            }
            SignalingMessage::PairingApproved { .. } | SignalingMessage::PairingRejected { .. } => {
                tracing::warn!("Agent 侧收到非预期的配对结果报文");
            }
            SignalingMessage::Bye { .. } | SignalingMessage::Error { .. } => {
                // 终止类报文已在 `run` 外层 match 处理，这里兜底忽略。
            }
        }
        Ok(())
    }

    /// 建立 PeerConnection，发起 Offer 并把本地 ICE 候选通道挂上。
    async fn start_webrtc(&mut self, conn: &mut BrokerConnection) -> Result<(), SignalClientError> {
        let (ice_tx, ice_rx) = mpsc::channel::<String>(16);
        let capture = default_capture(self.config.mock_source);
        let encoder = default_encode(
            self.config.mock_source,
            &self.config.session,
            self.config.encoder_threads,
            self.config.encoder_kind,
        );
        self.encoder_label = encoder.backend_label().to_string();
        let session = WebrtcSession::new(
            self.ingestor.clone(),
            ice_tx,
            self.config.ice_servers.clone(),
            &self.config.session,
            capture,
            encoder,
            self.counters.clone(),
        )
        .await
        .map_err(|e| SignalClientError::Io(e.to_string()))?;
        let offer_sdp = session
            .make_offer()
            .await
            .map_err(|e| SignalClientError::Io(e.to_string()))?;

        self.webrtc = Some(session);
        self.ice_rx = Some(ice_rx);

        conn.send(&SignalingMessage::Offer { sdp: offer_sdp })
            .await?;
        Ok(())
    }
}

/// 从可选 ICE 接收端取一条候选；未挂接收端时永远挂起，避免 select! 空转。
async fn async_recv_ice(rx: &mut Option<mpsc::Receiver<String>>) -> Option<String> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}
