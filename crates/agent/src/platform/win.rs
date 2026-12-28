//! Windows 被控后端占位（V0 未实现）。
//!
//! 真机采集（Graphics Capture / DXGI Duplication）、MF 硬件编码、SendInput 注入
//! 在后续里程碑落地；当前接口位先接好，编排层通过 trait 调用。

use super::{CaptureBackend, EncodeBackend, EncodedChunk, Frame, InputBackend};
use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

#[derive(Default)]
pub struct WindowsCapture;

impl CaptureBackend for WindowsCapture {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        Err(PulsarError::Platform("Windows 采集后端待实现".to_string()))
    }
}

#[derive(Default)]
pub struct WindowsEncode;

impl EncodeBackend for WindowsEncode {
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform("Windows 编码后端待实现".to_string()))
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }
}

#[derive(Default)]
pub struct WindowsInput;

impl InputBackend for WindowsInput {
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform(
            "Windows 输入注入后端待实现".to_string(),
        ))
    }
}
