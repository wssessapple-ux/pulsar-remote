//! OpenH264 软编后端：把 RGBA 屏幕帧编码为 H.264 NAL 单元。
//!
//! - 输入 [`Frame`] 为 RGBA（stride 4，顺序 R/G/B/A）；先裁到偶数尺寸（I420 要求），
//!   经 `RgbaSliceU8` 转 I420，再交给 OpenH264 编码器。
//! - 仅产出 H.264；VP8 兜底编码尚未接入，`preferred_codec` 固定回报 H.264。
//! - 编码器在 `EncodeBackend::encode` 里按帧调用；分辨率变化时 OpenH264 内部自动重初始化。
//!
//! 低配取向：单线程编码、目标码率由会话配置传入。逐帧 YUV 转换与裁剪仍有分配，
//! 后续可走复用缓冲（见 TODO）。

use std::time::{SystemTime, UNIX_EPOCH};

use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, UsageType};
use openh264::formats::{RgbaSliceU8, YUVBuffer};
use openh264::OpenH264API;
use pulsar_shared::{PulsarError, VideoCodec};

use super::{EncodeBackend, EncodedChunk, Frame};

/// OpenH264 软编编码器；持有原生编码器句柄（crate 已实现 `Send`）。
pub struct OpenH264Encoder {
    encoder: Encoder,
}

impl OpenH264Encoder {
    /// 按目标码率（kbps）与帧率构造编码器。
    ///
    /// 用途类型选屏幕内容实时编码（`ScreenContentRealTime`）；单线程，避免低配机器
    /// 多线程编码带来的内存与调度开销。
    pub fn new(bitrate_kbps: u32, fps: u8) -> Result<Self, PulsarError> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate_kbps.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .usage_type(UsageType::ScreenContentRealTime)
            .num_threads(1);

        let api = OpenH264API::from_source();
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|e| PulsarError::Platform(format!("OpenH264 初始化失败：{e}")))?;

        Ok(Self { encoder })
    }
}

/// 把 RGBA 帧按偶数宽高裁出左上角区域，返回连续 RGBA 缓冲。
///
/// I420 色度子采样要求宽高为偶数；奇数尺寸先裁掉最右列/最下行，避免转换器断言。
fn crop_rgba(frame: &Frame, even_w: u32, even_h: u32) -> Vec<u8> {
    let src_stride = (frame.width as usize) * 4;
    let dst_stride = (even_w as usize) * 4;
    let mut out = vec![0u8; (even_w as usize) * (even_h as usize) * 4];
    for y in 0..even_h as usize {
        let src_row = &frame.data[y * src_stride..y * src_stride + dst_stride];
        out[y * dst_stride..(y + 1) * dst_stride].copy_from_slice(src_row);
    }
    out
}

impl EncodeBackend for OpenH264Encoder {
    fn encode(&mut self, frame: &Frame) -> Result<EncodedChunk, PulsarError> {
        let even_w = frame.width & !1;
        let even_h = frame.height & !1;
        if even_w == 0 || even_h == 0 {
            return Err(PulsarError::Platform("帧尺寸为 0，无法编码".to_string()));
        }
        let expected = (frame.width as usize) * (frame.height as usize) * 4;
        if frame.data.len() < expected {
            return Err(PulsarError::Platform(format!(
                "帧数据长度不足：{} < {expected}",
                frame.data.len()
            )));
        }

        let rgba = crop_rgba(frame, even_w, even_h);
        let rgb = RgbaSliceU8::new(&rgba, (even_w as usize, even_h as usize));
        let yuv = YUVBuffer::from_rgb_source(rgb);

        let stream = self
            .encoder
            .encode(&yuv)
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
}
