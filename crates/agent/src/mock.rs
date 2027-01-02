//! 开发自测用模拟后端：不采真屏、不真编码、不真注入。
//!
//! 先把采集→编码→渲染→注入链路跑通，避免真机调试一开始就踩画面递归。

use crate::platform::{CaptureBackend, EncodeBackend, EncodedChunk, Frame, InputBackend};
use pulsar_shared::{InputEvent, PulsarError, VideoCodec};

/// 模拟采集源：输出固定尺寸的测试帧，帧号自增。
pub struct MockCapture {
    width: u32,
    height: u32,
    frame: u64,
}

impl Default for MockCapture {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            frame: 0,
        }
    }
}

impl CaptureBackend for MockCapture {
    fn capture_frame(&mut self) -> Result<Frame, PulsarError> {
        self.frame += 1;
        let pixels = (self.width * self.height * 4) as usize;
        Ok(Frame {
            width: self.width,
            height: self.height,
            data: vec![0u8; pixels],
        })
    }
}

/// 模拟编码后端：H.264 优先，输出占位码流。
pub struct MockEncode {
    codec: VideoCodec,
}

impl Default for MockEncode {
    fn default() -> Self {
        Self {
            codec: VideoCodec::H264,
        }
    }
}

impl EncodeBackend for MockEncode {
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        Ok(EncodedChunk {
            codec: self.codec,
            bytes: vec![0u8; (frame.width * frame.height) as usize],
            timestamp_ms: self.frame_timestamp(),
        })
    }

    fn preferred_codec(&self) -> VideoCodec {
        self.codec
    }

    fn backend_label(&self) -> &'static str {
        "mock 占位码流"
    }
}

impl MockEncode {
    fn frame_timestamp(&self) -> u64 {
        // 占位时间戳；真机后端替换为采集时钟。
        0
    }
}

/// 模拟输入注入：直接吞掉事件，供链路自测。
#[derive(Default)]
pub struct MockInput;

impl InputBackend for MockInput {
    fn inject(&mut self, _event: InputEvent) -> Result<(), PulsarError> {
        Ok(())
    }
}
