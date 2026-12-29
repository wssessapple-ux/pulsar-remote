//! WebRTC PeerConnection 封装：Offer/Answer 协商、ICE 候选交换、DataChannel 输入报文回灌。
//!
//! 本切片打通传输层信令与数据通道；真机屏幕采集、编码、键鼠注入后端仍由
//! `platform` trait 隔离，编码器产出的码流后续接入本地视频轨道。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::mpsc;
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::peer_connection::{
    register_default_interceptors, MediaEngine, PeerConnection, PeerConnectionBuilder,
    PeerConnectionEventHandler, RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceGatheringState,
    RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription, Registry,
};
use webrtc::runtime::{default_runtime, Runtime};

use crate::input_channel::InputIngestor;

/// WebRTC 会话错误。
#[derive(Debug, thiserror::Error)]
pub enum WebrtcError {
    #[error("WebRTC 初始化失败：{0}")]
    Init(String),
    #[error("WebRTC 协商失败：{0}")]
    Negotiation(String),
}

impl From<webrtc::error::Error> for WebrtcError {
    fn from(e: webrtc::error::Error) -> Self {
        Self::Negotiation(e.to_string())
    }
}

/// 事件回调：把本地 ICE 候选回传信令，把远端 DataChannel 报文回灌输入注入器。
struct PulsarHandler {
    runtime: Arc<dyn Runtime>,
    ice_tx: mpsc::Sender<String>,
    ingestor: Arc<Mutex<InputIngestor>>,
}

#[async_trait]
impl PeerConnectionEventHandler for PulsarHandler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        match event.candidate.to_json() {
            Ok(init) => {
                if self.ice_tx.send(init.candidate).await.is_err() {
                    tracing::debug!("ICE 候选回灌通道已关闭");
                }
            }
            Err(e) => tracing::warn!(%e, "ICE 候选序列化失败"),
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        tracing::info!(?state, "PeerConnection 连接状态");
    }

    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        tracing::debug!(?state, "ICE 收集状态");
    }

    async fn on_data_channel(&self, dc: Arc<dyn DataChannel>) {
        let ingestor = self.ingestor.clone();
        let label = dc.label().await.unwrap_or_default();
        self.runtime.spawn(Box::pin(async move {
            tracing::info!(%label, "远端数据通道已打开");
            loop {
                match dc.poll().await {
                    Some(DataChannelEvent::OnMessage(msg)) => {
                        if let Ok(mut ingestor) = ingestor.lock() {
                            ingestor.feed(&msg.data);
                        }
                    }
                    Some(DataChannelEvent::OnOpen) => {}
                    Some(DataChannelEvent::OnClose) | None => break,
                    _ => {}
                }
            }
            tracing::info!(%label, "数据通道已关闭");
        }));
    }
}

/// 单条 WebRTC 会话：持有 PeerConnection，对外暴露协商与候选收发方法。
pub(crate) struct WebrtcSession {
    pc: Arc<dyn PeerConnection>,
}

impl WebrtcSession {
    /// 建立 PeerConnection；`ice_tx` 用于把本地收集到的 ICE 候选串回传信令。
    pub async fn new(
        ingestor: Arc<Mutex<InputIngestor>>,
        ice_tx: mpsc::Sender<String>,
    ) -> Result<Self, WebrtcError> {
        let runtime =
            default_runtime().ok_or_else(|| WebrtcError::Init("无可用异步运行时".to_string()))?;

        let mut media = MediaEngine::default();
        media.register_default_codecs()?;
        let registry = register_default_interceptors(Registry::new(), &mut media)?;

        let handler = Arc::new(PulsarHandler {
            runtime: runtime.clone(),
            ice_tx,
            ingestor,
        });

        let pc = PeerConnectionBuilder::new()
            .with_configuration(RTCConfigurationBuilder::new().build())
            .with_media_engine(media)
            .with_interceptor_registry(registry)
            .with_handler(handler)
            .with_runtime(runtime)
            .with_udp_addrs(vec!["0.0.0.0:0".to_string()])
            .build()
            .await?;

        Ok(Self { pc: Arc::new(pc) })
    }

    /// 生成本端 Offer 并完成本地描述设置，返回 SDP 文本。
    pub async fn make_offer(&self) -> Result<String, WebrtcError> {
        let offer = self.pc.create_offer(None).await?;
        self.pc.set_local_description(offer).await?;
        let desc = self
            .pc
            .local_description()
            .await
            .ok_or_else(|| WebrtcError::Negotiation("缺少本地 SDP 描述".to_string()))?;
        Ok(desc.sdp)
    }

    /// 接入远端 Answer 描述。
    pub async fn apply_answer(&self, sdp: String) -> Result<(), WebrtcError> {
        let desc = RTCSessionDescription::answer(sdp)?;
        self.pc.set_remote_description(desc).await?;
        Ok(())
    }

    /// 添加远端 ICE 候选（RFC 候选属性串）。
    pub async fn add_remote_candidate(&self, candidate: String) -> Result<(), WebrtcError> {
        let init = RTCIceCandidateInit {
            candidate,
            sdp_mid: Some(String::new()),
            sdp_mline_index: Some(0),
            username_fragment: None,
            url: None,
        };
        self.pc.add_ice_candidate(init).await?;
        Ok(())
    }

    /// 关闭 PeerConnection，释放媒体与通道资源。
    pub async fn close(&self) {
        let _ = self.pc.close().await;
    }
}
