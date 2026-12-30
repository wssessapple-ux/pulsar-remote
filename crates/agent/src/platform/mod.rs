//! 平台后端 trait 接口。
//!
//! 采集、编码、输入注入按 trait 隔离；Windows / Linux / macOS 各自提供实现，
//! Agent 编排层不直接调用平台 API。Linux 采集/注入已落地，Windows/macOS 仍为占位。

use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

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

/// 采集后端选择：`mock_source` 为真时用模拟源，否则按目标平台选真实后端。
pub fn default_capture(mock_source: bool) -> Box<dyn CaptureBackend> {
    if mock_source {
        Box::new(MockCapture::default())
    } else {
        match std::env::consts::OS {
            "windows" => Box::new(win::WindowsCapture),
            "linux" => Box::new(linux::LinuxCapture::default()),
            "macos" => Box::new(macos::MacosCapture),
            _ => Box::new(UnsupportedPlatform),
        }
    }
}

/// 编码后端选择：`mock_source` 为真时用模拟码流，否则按目标平台选真实后端。
pub fn default_encode(mock_source: bool) -> Box<dyn EncodeBackend> {
    if mock_source {
        Box::new(MockEncode::default())
    } else {
        match std::env::consts::OS {
            "windows" => Box::new(win::WindowsEncode),
            "linux" => Box::new(linux::LinuxEncode {}),
            "macos" => Box::new(macos::MacosEncode),
            _ => Box::new(UnsupportedPlatform),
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
