//! 被控端会话编排：配对确认与媒体协商报文流转。
//!
//! 当前切片只打通信令链路：收到 Viewer 配对请求后回批准报文，媒体协商报文
//! 先记录；WebRTC 会话（本地 PeerConnection、视频轨道）在下一切片接入。

use crate::config::AgentConfig;
use crate::signaling::{BrokerConnection, SignalClientError};
use pulsar_shared::{IdentityFingerprint, SignalingMessage};

/// 单次配对会话的运行状态。
pub struct AgentSession {
    config: AgentConfig,
    agent_fingerprint: IdentityFingerprint,
}

impl AgentSession {
    pub fn new(config: AgentConfig, agent_fingerprint: IdentityFingerprint) -> Self {
        Self {
            config,
            agent_fingerprint,
        }
    }

    /// 阻塞运行直到挂断、报错或连接关闭。
    pub async fn run(&mut self, conn: &mut BrokerConnection) -> Result<(), SignalClientError> {
        loop {
            let msg = match conn.recv().await? {
                None => {
                    tracing::info!("信令连接已关闭");
                    break;
                }
                Some(msg) => msg,
            };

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
                }
                SignalingMessage::Offer { .. }
                | SignalingMessage::Answer { .. }
                | SignalingMessage::IceCandidate { .. } => {
                    // 媒体协商报文：PeerConnection 接入后由本地会话处理；
                    // DataChannel 上的键鼠事件再交给 InputIngestor 注入。
                    tracing::debug!("媒体协商报文待 WebRTC 会话接入");
                }
                SignalingMessage::Bye { reason } => {
                    tracing::info!(reason, "收到挂断报文，退出会话");
                    break;
                }
                SignalingMessage::Error { code, message } => {
                    tracing::warn!(?code, message, "Broker 回传信令错误");
                    break;
                }
                SignalingMessage::PairingApproved { .. }
                | SignalingMessage::PairingRejected { .. } => {
                    tracing::warn!("Agent 侧收到非预期的配对结果报文");
                }
            }
        }
        Ok(())
    }
}
