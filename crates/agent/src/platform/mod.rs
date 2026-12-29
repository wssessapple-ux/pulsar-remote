//! 平台后端 trait 接口。
//!
//! 采集、编码、输入注入按 trait 隔离；Windows / Linux / macOS 各自提供实现，
//! Agent 编排层不直接调用平台 API。当前 V0 阶段除模拟源外均为占位实现。

use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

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
pub trait CaptureBackend {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError>;
}

/// 编码后端。
pub trait EncodeBackend {
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError>;
    /// 该后端优先使用的编码（H.264 优先）。
    fn preferred_codec(&self) -> VideoCodec;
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
}

impl InputBackend for UnsupportedPlatform {
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform("输入注入后端未实现".to_string()))
    }
}

pub mod linux;
pub mod macos;
pub mod win;

/// 按目标平台选择占位后端；真机后端在对应平台模块落地。
pub fn default_capture() -> Box<dyn CaptureBackend> {
    match std::env::consts::OS {
        "windows" => Box::new(win::WindowsCapture),
        "linux" => Box::new(linux::LinuxCapture),
        "macos" => Box::new(macos::MacosCapture),
        _ => Box::new(UnsupportedPlatform),
    }
}
