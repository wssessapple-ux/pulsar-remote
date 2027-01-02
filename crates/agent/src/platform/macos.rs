//! macOS 被控后端占位（V2 原型）。
//!
//! 计划采集 CGDisplayStream、编码 VideoToolbox、注入 CGEvent；
//! 辅助功能/录屏授权需单独申请。当前仅接好 trait 接口。

use super::{CaptureBackend, EncodeBackend, EncodedChunk, Frame, InputBackend};
use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

#[derive(Default)]
pub struct MacosCapture;

impl CaptureBackend for MacosCapture {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        Err(PulsarError::Platform("macOS 采集后端待实现".to_string()))
    }
}

#[derive(Default)]
pub struct MacosEncode;

impl EncodeBackend for MacosEncode {
    fn encode(&mut self, _frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Err(PulsarError::Platform("macOS 编码后端待实现".to_string()))
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    fn backend_label(&self) -> &'static str {
        "macOS 占位编码器"
    }
}

#[derive(Default)]
pub struct MacosInput;

impl InputBackend for MacosInput {
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Err(PulsarError::Platform(
            "macOS 输入注入后端待实现".to_string(),
        ))
    }
}
