//! 平台后端 trait 接口。
//!
//! 采集、编码、输入注入按 trait 隔离；Windows / Linux / macOS 各自提供实现，
//! Agent 编排层不直接调用平台 API。Windows / Linux 采集/注入已落地，macOS 仍为占位。
//!
//! 编码器选型：`EncodeBackend` 是编码后端抽象，具体实现可挂软编（开源 H.264/VP8）
//! 或硬件编（NVENC / VA-API / VideoToolbox / Media Foundation）。选型策略在
//! [`select_codec`] 与各平台后端的 `preferred_codec` 上落地；当前 Windows 已接
//! Media Foundation H.264 硬编（枚举不到再回落本机软件 MFT），Linux/macOS 暂用
//! OpenH264 软编兜底，其他平台硬编留待后续里程碑。

use pulsar_shared::{InputEvent, PulsarError, SessionConfig, VideoCodec};

use crate::config::EncoderKind;
use crate::mock::{MockCapture, MockEncode, MockInput};

/// 一帧原始画面。
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// 一帧编码结果。
#[derive(Clone, Debug)]
pub struct EncodedChunk {
    pub codec: VideoCodec,
    pub bytes: Vec<u8>,
    pub timestamp_ms: u64,
}

/// 屏幕采集后端。
///
/// `Send`：采集器被喂送后台任务跨线程持有（`Box<dyn>` 移入异步任务）。
pub trait CaptureBackend: Send {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError>;
}

/// 编码后端。
///
/// `Send`：编码器被喂送后台任务跨线程持有。实现可挂软编或硬件编；
/// `preferred_codec` 回报该后端实际支持/优先的编码，供上层与会话协商编码对齐。
pub trait EncodeBackend: Send {
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError>;
    /// 该后端优先使用的编码（H.264 优先）。
    fn preferred_codec(&self) -> VideoCodec;
    /// 后端可读名称，供日志/面板区分硬编、软编与占位后端。
    fn backend_label(&self) -> &'static str;
}

/// 编码选型：在后端受支持的编码集合里按协商优先级挑一个。
///
/// 优先沿用请求编码；不可用时按 [`VideoCodec::preferred_order`]（H.264 → VP8）兜底；
/// 集合为空或都不支持时回落到 H.264。
pub fn select_codec(requested: VideoCodec, supported: &[VideoCodec]) -> VideoCodec {
    if supported.contains(&requested) {
        return requested;
    }
    VideoCodec::preferred_order()
        .into_iter()
        .find(|c| supported.contains(c))
        .unwrap_or(VideoCodec::H264)
}

/// 输入注入后端。
///
/// `Send + Sync`：注入器会被 WebRTC 事件任务跨线程共享（经 `Mutex` 串行化）。
pub trait InputBackend: Send + Sync {
    fn inject(&mut self, event: InputEvent) -> Result<(), PulsarError>;
}

/// 未实现平台的占位后端，所有方法返回平台错误。
pub struct UnsupportedPlatform;

impl CaptureBackend for UnsupportedPlatform {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        Err(PulsarError::Platform("采集后端未实现".to_string()))
    }
}

impl EncodeBackend for UnsupportedPlatform {
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform("编码后端未实现".to_string()))
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    fn backend_label(&self) -> &'static str {
        "未实现编码器"
    }
}

impl InputBackend for UnsupportedPlatform {
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform("输入注入后端未实现".to_string()))
    }
}

pub mod linux;
pub mod macos;
pub mod openh264;
pub mod scale;
pub mod win;

// Linux 采集器持有 Xlib 裸指针句柄（在 Mutex 保护下串行访问），不自动实现 Send；
// 它只在喂送后台任务单线持有，跨线程移交安全，这里显式收口（不实现 Sync）。
#[cfg(target_os = "linux")]
unsafe impl Send for linux::LinuxCapture {}

/// 采集后端选择：`mock_source` 为真时用模拟源，否则按目标平台选真实后端。
pub fn default_capture(mock_source: bool) -> Box<dyn CaptureBackend> {
    if mock_source {
        Box::new(MockCapture::default())
    } else {
        match std::env::consts::OS {
            "windows" => Box::new(win::WindowsCapture::default()),
            "linux" => Box::new(linux::LinuxCapture::default()),
            "macos" => Box::new(macos::MacosCapture),
            _ => Box::new(UnsupportedPlatform),
        }
    }
}

/// 编码后端选择：`mock_source` 为真时用模拟码流，否则按 [`EncoderKind`] 策略选真实后端。
///
/// 硬编优先时先尝试平台硬件编码器；不可用按策略决定是否回落 OpenH264 软编，
/// 软编初始化再失败回退占位编码器，不让会话在启动时崩。
pub fn default_encode(
    mock_source: bool,
    session: &SessionConfig,
    encoder_threads: u32,
    kind: EncoderKind,
) -> Box<dyn EncodeBackend> {
    if mock_source {
        return Box::new(MockEncode::default());
    }

    match kind {
        EncoderKind::Soft => soft_encoder(session, encoder_threads),
        EncoderKind::Hardware => match hardware_encoder(session) {
            Ok(hw) => hw,
            Err(e) => {
                tracing::warn!(%e, "硬件编码器不可用，强制策略下不回落软编");
                Box::new(UnsupportedPlatform)
            }
        },
        EncoderKind::Auto => match hardware_encoder(session) {
            Ok(hw) => hw,
            Err(e) => {
                tracing::debug!(%e, "硬件编码器不可用，回落 OpenH264 软编");
                soft_encoder(session, encoder_threads)
            }
        },
    }
}

/// 尝试构造平台硬件编码器；当前仅 Windows Media Foundation 预留了占位类型，
/// 其余平台与未接入后端一律返回错误，由上层策略决定是否回落软编。
fn hardware_encoder(session: &SessionConfig) -> Result<Box<dyn EncodeBackend>, PulsarError> {
    match std::env::consts::OS {
        "windows" => win::MfH264Encoder::new(session)
            .map(|encoder| Box::new(encoder) as Box<dyn EncodeBackend>),
        other => Err(PulsarError::Platform(format!("{other} 暂无硬件编码器后端"))),
    }
}

/// OpenH264 软编后端构造；初始化失败回退占位编码器。
fn soft_encoder(session: &SessionConfig, encoder_threads: u32) -> Box<dyn EncodeBackend> {
    match openh264::OpenH264Encoder::new(
        session.max_bitrate_kbps,
        session.fps.as_fps(),
        encoder_threads,
    ) {
        Ok(encoder) => Box::new(encoder),
        Err(e) => {
            tracing::warn!(%e, "OpenH264 初始化失败，回退占位编码器");
            Box::new(UnsupportedPlatform)
        }
    }
}

/// 输入注入后端选择：`mock_source` 为真时吞掉事件，否则按目标平台选真实后端。
pub fn default_input(mock_source: bool) -> Box<dyn InputBackend> {
    if mock_source {
        Box::new(MockInput)
    } else {
        match std::env::consts::OS {
            "windows" => Box::new(win::WindowsInput),
            "linux" => Box::new(linux::LinuxInput::default()),
            "macos" => Box::new(macos::MacosInput),
            _ => Box::new(UnsupportedPlatform),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::select_codec;
    use pulsar_shared::VideoCodec;

    #[test]
    fn keeps_requested_when_supported() {
        let supported = [VideoCodec::H264, VideoCodec::Vp8];
        assert_eq!(select_codec(VideoCodec::Vp8, &supported), VideoCodec::Vp8);
    }

    #[test]
    fn falls_back_to_h264_when_requested_missing() {
        let supported = [VideoCodec::Vp8];
        assert_eq!(select_codec(VideoCodec::H264, &supported), VideoCodec::Vp8);
    }

    #[test]
    fn h264_priority_on_empty_supported() {
        assert_eq!(select_codec(VideoCodec::Vp8, &[]), VideoCodec::H264);
    }
}
