//! Pulsar 共享协议类型。
//!
//! 被控端（Agent）、控制端（Viewer）、信令（Broker）共用本 crate，
//! 所有跨端消息与能力协商都在这里定义，避免各端各写一套。

use serde::{Deserialize, Serialize};
use thiserror::Error;

// ---------------------------------------------------------------------------
// 角色与会话
// ---------------------------------------------------------------------------

/// 端点角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// 被控端：采集、编码、回注输入。
    Agent,
    /// 控制端：浏览器主控，解码渲染、回传输入。
    Viewer,
}

/// 视频编码格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// H.264，浏览器兼容性最好，移动端/Safari 首选。
    H264,
    /// VP8，软件兜底兼容。
    Vp8,
}

impl VideoCodec {
    /// 协商优先级：H.264 优先，VP8 兜底。
    pub fn preferred_order() -> [Self; 2] {
        [Self::H264, Self::Vp8]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H264",
            Self::Vp8 => "VP8",
        }
    }
}

/// 可选帧率档位。默认 60fps；90fps 需屏幕、编码、解码同时满足。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FrameRate {
    Fps30,
    #[default]
    Fps60,
    Fps90,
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

    /// 在请求档位与能力集之间协商：不支持高刷则回落到 60。
    pub fn negotiate(requested: Self, supports_high_refresh: bool) -> Self {
        if requested.is_high_refresh() && !supports_high_refresh {
            Self::Fps60
        } else {
            requested
        }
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

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: FrameRate::default(),
            codec: VideoCodec::H264,
            max_bitrate_kbps: 2_000,
        }
    }
}

// ---------------------------------------------------------------------------
// 身份与配对
// ---------------------------------------------------------------------------

/// 设备身份指纹（公钥指纹，十六进制），用于 TOFU 信任比对。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityFingerprint(pub String);

impl IdentityFingerprint {
    pub fn new(hex: String) -> Self {
        Self(hex)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 大小写不敏感比对指纹。
    pub fn matches(&self, other: &str) -> bool {
        self.0.eq_ignore_ascii_case(other)
    }
}

/// 配对码：一次性、短 TTL、高熵，带外人工确认。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCode(pub String);

/// 剔除易混淆字符：0/O、1/I。
const PAIRING_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const PAIRING_LEN: usize = 12;

impl PairingCode {
    /// 生成随机高熵配对码。
    pub fn generate() -> Self {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        let code: String = (0..PAIRING_LEN)
            .map(|_| {
                let idx = rng.gen_range(0..PAIRING_ALPHABET.len());
                PAIRING_ALPHABET[idx] as char
            })
            .collect();
        Self(code)
    }

    /// 与用户输入大小写不敏感比对。
    pub fn verify(&self, input: &str) -> bool {
        self.0.eq_ignore_ascii_case(input.trim())
    }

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

// ---------------------------------------------------------------------------
// 输入事件
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// 信令消息
// ---------------------------------------------------------------------------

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
    PairingRejected { reason: String },
    /// SDP 协商。
    SessionDescription { sdp: String },
    /// ICE 候选交换。
    IceCandidate { candidate: String },
    /// 主动挂断/断开。
    Bye,
}

// ---------------------------------------------------------------------------
// 错误类型
// ---------------------------------------------------------------------------

/// 跨端与平台通用错误。
#[derive(Debug, Error)]
pub enum PulsarError {
    #[error("配对码已过期或不存在")]
    PairingNotFound,

    #[error("接入被被控端拒绝：{0}")]
    Rejected(String),

    #[error("编码能力协商失败")]
    NegotiationFailed,

    #[error("配置无效：{0}")]
    InvalidConfig(String),

    #[error("会话错误：{0}")]
    Session(String),

    #[error("平台后端不可用：{0}")]
    Platform(String),

    #[error("输入或采集失败：{0}")]
    Io(String),
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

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
    fn high_refresh_falls_back_when_unsupported() {
        assert_eq!(
            FrameRate::negotiate(FrameRate::Fps90, false),
            FrameRate::Fps60
        );
        assert_eq!(
            FrameRate::negotiate(FrameRate::Fps90, true),
            FrameRate::Fps90
        );
    }

    #[test]
    fn codec_prefers_h264() {
        assert_eq!(VideoCodec::preferred_order()[0], VideoCodec::H264);
        assert_eq!(VideoCodec::H264.label(), "H264");
    }

    #[test]
    fn pairing_code_generated_is_valid() {
        let code = PairingCode::generate();
        assert_eq!(code.0.len(), PAIRING_LEN);
        assert!(code.0.bytes().all(|b| PAIRING_ALPHABET.contains(&b)));
        assert!(code.verify(&code.0.to_lowercase()));
    }

    #[test]
    fn pairing_code_masks_middle() {
        let code = PairingCode("ABCD1234WXYZ".to_string());
        assert_eq!(code.masked(), "AB****YZ");
    }

    #[test]
    fn fingerprint_matches_case_insensitive() {
        let fp = IdentityFingerprint::new("ABcd12".to_string());
        assert!(fp.matches("abcd12"));
        assert!(!fp.matches("zzzzzz"));
    }

    #[test]
    fn default_session_is_h264_60fps() {
        let session = SessionConfig::default();
        assert_eq!(session.codec, VideoCodec::H264);
        assert_eq!(session.fps.as_fps(), 60);
    }
}
