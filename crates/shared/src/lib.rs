//! Pulsar 共享协议类型。
//!
//! 被控端（Agent）、控制端（Viewer）、信令（Broker）共用本 crate，
//! 所有跨端消息与能力协商都在这里定义，避免各端各写一套。

use serde::{Deserialize, Serialize};

/// 视频编码格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// H.264，优先硬件编码，浏览器兼容性最好。
    H264,
    /// VP8，软件兜底兼容。
    Vp8,
}

/// 可选帧率档位。默认 60fps；90fps 需屏幕、编码、解码同时满足。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    Fps30,
    Fps60,
    Fps90,
}

impl Default for FrameRate {
    fn default() -> Self {
        Self::Fps60
    }
}

impl FrameRate {
    pub fn as_fps(self) -> u8 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Fps90 => 90,
        }
    }

    /// 90fps 是否在当前能力集内；不满足时由上层回落 60。
    pub fn is_high_refresh(self) -> bool {
        matches!(self, Self::Fps90)
    }
}

/// 会话媒体参数，握手时双方协商。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub codec: VideoCodec,
    /// 码率上限 kbps，低配场景由自适应策略下调。
    pub max_bitrate_kbps: u32,
}

/// 设备身份指纹（公钥指纹，十六进制），用于 TOFU 信任比对。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityFingerprint(pub String);

impl IdentityFingerprint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 配对码：一次性、短 TTL、高熵，带外人工确认。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCode(pub String);

impl PairingCode {
    /// 展示用掩码，避免日志/截图完整泄露。
    pub fn masked(&self) -> String {
        let s = &self.0;
        if s.len() <= 4 {
            "****".to_string()
        } else {
            format!("{}****{}", &s[..2], &s[s.len() - 2..])
        }
    }
}

/// 回传的输入事件，由 Agent 注入本机。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMove { x: u32, y: u32 },
    MouseDown { button: MouseButton, x: u32, y: u32 },
    MouseUp { button: MouseButton, x: u32, y: u32 },
    MouseWheel { delta_y: i32 },
    KeyDown { key_code: u32 },
    KeyUp { key_code: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// 信令层消息（Broker 只路由，不解密媒体流）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalingMessage {
    /// Viewer 凭配对码请求接入 Agent。
    PairingRequest {
        code: PairingCode,
        viewer_fingerprint: IdentityFingerprint,
    },
    /// Agent 本地确认后允许接入。
    PairingApproved {
        agent_fingerprint: IdentityFingerprint,
        session: SessionConfig,
    },
    /// Agent 拒绝接入。
    PairingRejected {
        reason: String,
    },
    /// SDP / ICE 候选交换。
    SessionDescription { sdp: String },
    IceCandidate { candidate: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_frame_rate_is_60() {
        assert_eq!(FrameRate::default().as_fps(), 60);
    }

    #[test]
    fn frame_rate_values() {
        assert_eq!(FrameRate::Fps30.as_fps(), 30);
        assert_eq!(FrameRate::Fps60.as_fps(), 60);
        assert_eq!(FrameRate::Fps90.as_fps(), 90);
        assert!(FrameRate::Fps90.is_high_refresh());
        assert!(!FrameRate::Fps60.is_high_refresh());
    }

    #[test]
    fn pairing_code_masks_middle() {
        let code = PairingCode("ABCD1234WXYZ".to_string());
        assert_eq!(code.masked(), "AB****YZ");
    }
}
