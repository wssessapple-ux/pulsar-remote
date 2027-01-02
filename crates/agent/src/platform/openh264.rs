//! OpenH264 软编后端：把 RGBA 屏幕帧编码为 H.264 NAL 单元。
//!
//! - 输入 [`Frame`] 为 RGBA（stride 4，顺序 R/G/B/A）；裁到偶数尺寸（I420 要求），
//!   经 `RgbaSliceU8` 转 I420，再交给 OpenH264 编码器。
//! - 仅产出 H.264；VP8 兜底编码尚未接入，`preferred_codec` 固定回报 H264。
//! - 低配取向：单线程、低复杂度、码率控制；RGBA/I420 缓冲跨帧复用，避免每帧重复分配。
//! - 首帧强制 IDR，并按帧率设 GOP 周期关键帧，保证浏览器尽早拿到带 SPS/PPS 的可解码帧。

use std::time::{SystemTime, UNIX_EPOCH};

use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode,
    UsageType,
};
use openh264::formats::{RgbaSliceU8, YUVBuffer};
use openh264::OpenH264API;
use pulsar_shared::{PulsarError, VideoCodec};

use super::{EncodeBackend, EncodedChunk, Frame};

/// OpenH264 软编编码器；持有原生编码器句柄（crate 已实现 `Send`）与可复用缓冲。
pub struct OpenH264Encoder {
    encoder: Encoder,
    yuv: Option<YUVBuffer>,
    yuv_dims: (usize, usize),
    rgba: Vec<u8>,
    /// 下一帧是否需要强制出 IDR（首帧置位）。
    needs_keyframe: bool,
}

impl OpenH264Encoder {
    /// 按目标码率（kbps）、帧率与编码线程数构造编码器。
    ///
    /// 用途类型选屏幕内容实时编码（`ScreenContentRealTime`）；低复杂度、码率模式。
    /// 线程数钳制在 1..=8，低配默认 1，多核可由上层上调。GOP 取一个帧率周期，
    /// 即每秒一个关键帧。
    pub fn new(bitrate_kbps: u32, fps: u8, threads: u32) -> Result<Self, PulsarError> {
        let gop = fps.max(1) as u32;
        let threads = threads.clamp(1, 8) as u16;
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate_kbps.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .usage_type(UsageType::ScreenContentRealTime)
            .complexity(Complexity::Low)
            .rate_control_mode(RateControlMode::Bitrate)
            .intra_frame_period(IntraFramePeriod::from_num_frames(gop))
            .num_threads(threads);

        let api = OpenH264API::from_source();
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|e| PulsarError::Platform(format!("OpenH264 初始化失败：{e}")))?;

        Ok(Self {
            encoder,
            yuv: None,
            yuv_dims: (0, 0),
            rgba: Vec::new(),
            needs_keyframe: true,
        })
    }
}

impl EncodeBackend for OpenH264Encoder {
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        let even_w = frame.width & !1;
        let even_h = frame.height & !1;
        if even_w == 0 || even_h == 0 {
            return Err(PulsarError::Platform("帧尺寸为 0，无法编码".to_string()));
        }

        let w = even_w as usize;
        let h = even_h as usize;
        let src_stride = frame.width as usize * 4;
        let dst_stride = w * 4;
        if frame.data.len() < h * src_stride {
            return Err(PulsarError::Platform(format!(
                "帧数据长度不足：{} < {}",
                frame.data.len(),
                h * src_stride
            )));
        }

        // 复用 RGBA 缓冲，把源帧按目标行宽拷贝进来（源/目标一致时为行内拷贝）。
        self.rgba.resize(w * h * 4, 0);
        for y in 0..h {
            self.rgba[y * dst_stride..(y + 1) * dst_stride]
                .copy_from_slice(&frame.data[y * src_stride..y * src_stride + dst_stride]);
        }

        // 尺寸变化时重建 I420 缓冲；否则复用同一块内存。
        if self.yuv_dims != (w, h) {
            self.yuv = Some(YUVBuffer::new(w, h));
            self.yuv_dims = (w, h);
        }
        let yuv = self.yuv.as_mut().expect("I420 缓冲已初始化");
        yuv.read_rgba8(RgbaSliceU8::new(&self.rgba, (w, h)));

        // 首帧强制 IDR，让解码器尽早拿到 SPS/PPS 和可解码的关键帧。
        if self.needs_keyframe {
            self.encoder.force_intra_frame();
            self.needs_keyframe = false;
        }

        let stream = self
            .encoder
            .encode(yuv)
            .map_err(|e| PulsarError::Platform(format!("OpenH264 编码失败：{e}")))?;

        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| PulsarError::Io(e.to_string()))?
            .as_millis() as u64;

        Ok(EncodedChunk {
            codec: VideoCodec::H264,
            bytes: stream.to_vec(),
            timestamp_ms,
        })
    }

    fn preferred_codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    fn backend_label(&self) -> &'static str {
        "OpenH264 软编"
    }
}
