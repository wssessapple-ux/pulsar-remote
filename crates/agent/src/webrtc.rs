//! WebRTC PeerConnection 封装：Offer/Answer 协商、ICE 候选交换、本地视频轨道、
//! DataChannel 输入报文回灌。
//!
//! 本切片打通传输层信令、数据通道与一条本地视频轨道；真机屏幕采集、编码、
//! 键鼠注入后端由 `platform` trait 隔离，后台任务按「采集 → 编码 → 写轨道」喂送，
//! 当前 mock 后端产出占位码流，真实编码器接入后出合法帧。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use pulsar_shared::{PulsarError, SessionConfig, VideoCodec, INPUT_DATACHANNEL_LABEL};
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MIME_TYPE_VP8};
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind,
};
use rtc::rtp_transceiver::{PayloadType, SSRC};
use tokio::sync::mpsc;
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::media_stream::track_local::{static_sample::TrackLocalStaticSample, TrackLocal};
use webrtc::peer_connection::{
    register_default_interceptors, MediaEngine, PeerConnection, PeerConnectionBuilder,
    PeerConnectionEventHandler, RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceGatheringState,
    RTCIceServer, RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription,
    Registry,
};
use webrtc::runtime::{default_runtime, Runtime};

use crate::input_channel::InputIngestor;
use crate::platform::scale::scale_rgba;
use crate::platform::{CaptureBackend, EncodeBackend, EncodedChunk, Frame};
use crate::runtime::AgentCounters;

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

/// 会话媒体参数对应的视频轨道编码与负载类型。
fn video_codec(session: &SessionConfig) -> (RTCRtpCodec, PayloadType) {
    let (mime, payload_type) = match session.codec {
        VideoCodec::H264 => (MIME_TYPE_H264, 102u8),
        VideoCodec::Vp8 => (MIME_TYPE_VP8, 96u8),
    };
    let codec = RTCRtpCodec {
        mime_type: mime.to_string(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: String::new(),
        rtcp_feedback: vec![],
    };
    (codec, payload_type)
}

/// 喂送轨道所用的采集/编码后端，打包传入后台任务以收敛参数数量。
struct FeedBackends {
    capture: Box<dyn CaptureBackend>,
    encoder: Box<dyn EncodeBackend>,
    counters: Arc<AgentCounters>,
}

/// 单条 WebRTC 会话：持有 PeerConnection 与本地视频轨道，对外暴露协商与候选收发方法。
pub(crate) struct WebrtcSession {
    pc: Arc<dyn PeerConnection>,
    _video_track: Arc<TrackLocalStaticSample>,
    _input_channel: Arc<dyn DataChannel>,
    feed_stop: Arc<AtomicBool>,
}

impl WebrtcSession {
    /// 建立 PeerConnection 与本地视频轨道。
    ///
    /// `ice_tx` 用于把本地收集到的 ICE 候选串回传信令；`ice_servers` 为 STUN/TURN
    /// URL 列表；`session` 提供轨道编码与帧率；`capture`/`encoder` 是采集与编码
    /// 后端，后台任务按帧率循环「采集 → 编码 → 写轨道」。
    pub async fn new(
        ingestor: Arc<Mutex<InputIngestor>>,
        ice_tx: mpsc::Sender<String>,
        ice_servers: Vec<String>,
        session: &SessionConfig,
        capture: Box<dyn CaptureBackend>,
        encoder: Box<dyn EncodeBackend>,
        counters: Arc<AgentCounters>,
    ) -> Result<Self, WebrtcError> {
        let runtime =
            default_runtime().ok_or_else(|| WebrtcError::Init("无可用异步运行时".to_string()))?;

        let mut media = MediaEngine::default();
        media.register_default_codecs()?;
        let registry = register_default_interceptors(Registry::new(), &mut media)?;

        let handler = Arc::new(PulsarHandler {
            runtime: runtime.clone(),
            ice_tx,
            ingestor: ingestor.clone(),
        });

        let ice_servers: Vec<RTCIceServer> = ice_servers
            .into_iter()
            .map(|url| RTCIceServer {
                urls: vec![url],
                username: String::new(),
                credential: String::new(),
            })
            .collect();
        let config = RTCConfigurationBuilder::new()
            .with_ice_servers(ice_servers)
            .build();

        let pc: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_configuration(config)
                .with_media_engine(media)
                .with_interceptor_registry(registry)
                .with_handler(handler)
                .with_runtime(runtime.clone())
                .with_udp_addrs(vec!["0.0.0.0:0".to_string()])
                .build()
                .await?,
        );

        let (video_track, ssrc, payload_type) = Self::attach_video_track(&pc, session).await?;
        let feed_stop = Arc::new(AtomicBool::new(false));

        // Agent 作为 Offerer：必须在发出 Offer 前建一条本地数据通道，SCTP m-line
        // 才会进入 SDP；否则对端建的通道无法协商，ondatachannel/on_data_channel 不触发。
        let input_channel = pc
            .create_data_channel(INPUT_DATACHANNEL_LABEL, None)
            .await?;
        Self::spawn_input_channel(
            &runtime,
            input_channel.clone(),
            ingestor.clone(),
            &feed_stop,
        );

        Self::spawn_pipeline_feed(
            &runtime,
            &video_track,
            &feed_stop,
            session,
            ssrc,
            payload_type,
            FeedBackends {
                capture,
                encoder,
                counters,
            },
        );

        Ok(Self {
            pc,
            _video_track: video_track,
            _input_channel: input_channel,
            feed_stop,
        })
    }

    /// 建一条本地视频轨道并挂到 PeerConnection。
    async fn attach_video_track(
        pc: &Arc<dyn PeerConnection>,
        session: &SessionConfig,
    ) -> Result<(Arc<TrackLocalStaticSample>, SSRC, PayloadType), WebrtcError> {
        let ssrc = rand::random::<u32>();
        let (codec, payload_type) = video_codec(session);

        let track = MediaStreamTrack::new(
            "pulsar-video".to_string(),
            "pulsar-video-track".to_string(),
            "pulsar-video".to_string(),
            RtpCodecKind::Video,
            vec![RTCRtpEncodingParameters {
                rtp_coding_parameters: RTCRtpCodingParameters {
                    ssrc: Some(ssrc),
                    ..Default::default()
                },
                codec,
                ..Default::default()
            }],
        );

        let video_track = Arc::new(TrackLocalStaticSample::new(Instant::now(), track)?);
        pc.add_track(Arc::clone(&video_track) as Arc<dyn TrackLocal>)
            .await?;
        tracing::info!(codec = session.codec.label(), ssrc, "本地视频轨道已挂载");
        Ok((video_track, ssrc, payload_type))
    }

    /// 采集 → 编码 → 写轨道的后台流水线（三段异步，各自独立任务）。
    ///
    /// 拆成三个阶段经有界 mpsc 串联：
    /// 1. 采集任务按帧率抓帧、下采样，送编码通道；
    /// 2. 编码任务取帧，把 CPU 密集的软编调用丢到 tokio 阻塞线程池（`spawn_blocking`），
    ///    编完送写轨道通道；
    /// 3. 写轨道任务取编码块写本地视频轨道。
    ///
    /// 编码是同步 CPU 密集调用，放在普通 tokio worker 上会占住调度线程；挪到阻塞线程池
    /// 后不反压采集与网络任务。通道容量取 1，满了就 `try_send` 丢弃当前帧、不阻塞上游——
    /// 实时桌面只保留最新帧，避免编码或网络抖动造成延迟堆积。采集/编码失败只记 warn
    /// 跳过本帧，不让平台占位错误打断会话。真实编码器接入后，这里产出合法
    /// H.264/VP8 码流，浏览器 `ontrack` 收到轨道后由 `<video>` 原生解码渲染。
    fn spawn_pipeline_feed(
        runtime: &Arc<dyn Runtime>,
        video_track: &Arc<TrackLocalStaticSample>,
        stop: &Arc<AtomicBool>,
        session: &SessionConfig,
        ssrc: SSRC,
        payload_type: PayloadType,
        backends: FeedBackends,
    ) {
        let FeedBackends {
            mut capture,
            encoder,
            counters,
        } = backends;
        let track = Arc::clone(video_track);
        let stop = Arc::clone(stop);
        let fps = session.fps.as_fps().max(1);
        let frame_duration = Duration::from_secs(1) / u32::from(fps);
        let target_w = session.width;
        let target_h = session.height;

        let (frame_tx, mut frame_rx) = mpsc::channel::<Frame>(1);
        let (chunk_tx, mut chunk_rx) = mpsc::channel::<EncodedChunk>(1);
        let counters_capture = counters.clone();
        let counters_encode = counters;
        // 编码器跨阻塞线程共享；编码调用在阻塞线程内持锁，守卫不跨线程移交。
        let encoder = Arc::new(Mutex::new(encoder));

        // 阶段一：采集 + 下采样。
        let capture_stop = stop.clone();
        runtime.spawn(Box::pin(async move {
            let mut tick = tokio::time::interval(frame_duration);
            loop {
                tick.tick().await;
                if capture_stop.load(Ordering::Relaxed) {
                    break;
                }
                let frame = match capture.capture_frame() {
                    Ok(frame) => frame,
                    Err(e) => {
                        tracing::warn!(%e, "采集失败，跳过本帧");
                        continue;
                    }
                };
                counters_capture.record_capture();
                // 采集按原生分辨率抓帧，先缩到会话协商分辨率再交给编码器，
                // 避免软编在低配机上按整屏像素量编码。
                let frame = scale_rgba(&frame, target_w, target_h);
                // 编码通道满说明编码器跟不上，丢弃本帧保最新，不阻塞采集节拍。
                if frame_tx.try_send(frame).is_err() {
                    tracing::debug!("编码通道已满，丢弃一帧");
                }
            }
        }));

        // 阶段二：编码（软编在 tokio 阻塞线程池执行，不占普通 worker）。
        let encode_stop = stop.clone();
        let encoder_handle = encoder.clone();
        runtime.spawn(Box::pin(async move {
            while !encode_stop.load(Ordering::Relaxed) {
                let Some(frame) = frame_rx.recv().await else {
                    break;
                };
                let enc = encoder_handle.clone();
                let join = tokio::task::spawn_blocking(move || {
                    let mut guard = enc.lock().map_err(|e| PulsarError::Io(e.to_string()))?;
                    guard.encode(&frame)
                })
                .await;
                let chunk = match join {
                    Ok(Ok(chunk)) => chunk,
                    Ok(Err(e)) => {
                        tracing::warn!(%e, "编码失败，跳过本帧");
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!(%e, "编码阻塞任务被取消，跳过本帧");
                        continue;
                    }
                };
                counters_encode.record_encode();
                // 写轨道通道满说明网络发送跟不上，丢弃本帧保最新。
                if chunk_tx.try_send(chunk).is_err() {
                    tracing::debug!("写轨道通道已满，丢弃一帧");
                }
            }
        }));

        // 阶段三：写本地视频轨道。
        let writer_stop = stop.clone();
        runtime.spawn(Box::pin(async move {
            let mut packet_ts: u32 = 0;
            while !writer_stop.load(Ordering::Relaxed) {
                let Some(chunk) = chunk_rx.recv().await else {
                    break;
                };
                let sample = Sample {
                    data: Bytes::from(chunk.bytes),
                    timestamp: Instant::now(),
                    duration: frame_duration,
                    packet_timestamp: packet_ts,
                    prev_dropped_packets: 0,
                    prev_padding_packets: 0,
                };
                if track
                    .write_sample(ssrc, payload_type, &sample, &[])
                    .await
                    .is_err()
                {
                    break;
                }
                packet_ts = packet_ts.wrapping_add(1);
            }
        }));
    }

    /// 轮询本地输入通道：把远端回传的键鼠报文回灌注入器，OnOpen/OnClose 记录状态。
    fn spawn_input_channel(
        runtime: &Arc<dyn Runtime>,
        channel: Arc<dyn DataChannel>,
        ingestor: Arc<Mutex<InputIngestor>>,
        stop: &Arc<AtomicBool>,
    ) {
        let stop = Arc::clone(stop);
        runtime.spawn(Box::pin(async move {
            let label = channel.label().await.unwrap_or_default();
            tracing::info!(%label, "本地输入通道已建立");
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match channel.poll().await {
                    Some(DataChannelEvent::OnMessage(msg)) => {
                        if let Ok(mut ingestor) = ingestor.lock() {
                            ingestor.feed(&msg.data);
                        }
                    }
                    Some(DataChannelEvent::OnOpen) => {
                        tracing::info!(%label, "输入通道 OnOpen");
                    }
                    Some(DataChannelEvent::OnClose) | None => break,
                    _ => {}
                }
            }
            tracing::info!(%label, "输入通道已关闭");
        }));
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

    /// 关闭 PeerConnection，停止占位喂送并释放媒体与通道资源。
    pub async fn close(&self) {
        self.feed_stop.store(true, Ordering::Relaxed);
        let _ = self.pc.close().await;
    }
}
