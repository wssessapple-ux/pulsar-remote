//! RGBA 帧缩放。

use super::Frame;

/// 最近邻采样把 RGBA 帧缩放到 `target_w × target_h`。
///
/// 采集后端按屏幕原生分辨率抓帧，这里先缩到会话协商分辨率再交给编码器，
/// 避免软编在低配机上按整屏像素量编码。最近邻不做插值，换取零额外缓冲与
/// 可预测的成本；文字/锐利度由后续画质里程碑再上双线性。
///
/// 目标宽高需为偶数（OpenH264 I420 要求）；与源尺寸一致时直接返回副本。
pub fn scale_rgba(src: &Frame, target_w: u32, target_h: u32) -> Frame {
    let target_w = target_w.max(2);
    let target_h = target_h.max(2);
    if src.width == target_w && src.height == target_h {
        return Frame {
            width: target_w,
            height: target_h,
            data: src.data.clone(),
        };
    }

    let sw = src.width as usize;
    let sh = src.height as usize;
    let tw = target_w as usize;
    let th = target_h as usize;
    let mut out = vec![0u8; tw * th * 4];

    for y in 0..th {
        // 源行号钳制，避免目标/源比例下越界。
        let sy = (y * sh / th).min(sh - 1);
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw - 1);
            let src_off = (sy * sw + sx) * 4;
            let dst_off = (y * tw + x) * 4;
            out[dst_off..dst_off + 4].copy_from_slice(&src.data[src_off..src_off + 4]);
        }
    }

    Frame {
        width: target_w,
        height: target_h,
        data: out,
    }
}
