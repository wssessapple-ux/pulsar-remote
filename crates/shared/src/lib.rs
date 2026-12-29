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

/// 构造 Broker WebSocket 接入地址。
///
/// `base` 形如 `ws://127.0.0.1:8080`；返回 `/ws/{agent|viewer}?code=...`。
/// 配对码使用 `PairingCode` 字母表（无保留字符），无需 URL 编码。
pub fn websocket_url(base: &str, role: Role, code: &str) -> String {
    let base = base.trim_end_matches('/');
    let role_path = match role {
        Role::Agent => "agent",
        Role::Viewer => "viewer",
    };
    format!("{base}/ws/{role_path}?code={code}")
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

/// 单条信令消息的体积上限（整帧 JSON），超出直接拒判，避免大包打爆信令通道。
pub const MAX_WIRE_BYTES: usize = 131_072;
const MAX_SDP_LEN: usize = 65_536;
const MAX_ICE_LEN: usize = 8_192;
const MAX_REASON_LEN: usize = 256;
const MAX_FINGERPRINT_LEN: usize = 256;

/// 信令错误类型，随 `Error` 报文对端回传。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalErrorCode {
    /// 配对码不存在或已过期。
    PairingNotFound,
    /// 被控端拒绝接入。
    PairingRejected,
    /// 能力协商失败。
    NegotiationFailed,
    /// 报文格式非法。
    ProtocolError,
    /// 会话已关闭。
    SessionClosed,
    /// 房间槽位已满（该角色已接入）。
    RoomFull,
}

/// 信令层消息（Broker 只路由，不解密媒体流）。
///
/// 序列化后带 `kind` 标签，便于浏览器与 Rust 端共用同一套报文形状。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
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
    /// Agent → Viewer 的 Offer（SDP 提议）。
    Offer { sdp: String },
    /// Viewer → Agent 的 Answer（SDP 应答）。
    Answer { sdp: String },
    /// ICE 候选交换（双向）。
    IceCandidate { candidate: String },
    /// 主动挂断/断开。
    Bye { reason: String },
    /// 信令错误通知。
    Error {
        code: SignalErrorCode,
        message: String,
    },
}

fn check_len(value: &str, max: usize, field: &str) -> Result<(), PulsarError> {
    if value.len() > max {
        return Err(PulsarError::Session(format!(
            "{field} 超长：{} > {max}",
            value.len()
        )));
    }
    Ok(())
}

impl SignalingMessage {
    /// 校验报文字段长度与合法性，超限返回会话错误。
    pub fn validate(&self) -> Result<(), PulsarError> {
        match self {
            Self::PairingRequest {
                viewer_fingerprint, ..
            } => check_len(
                viewer_fingerprint.as_str(),
                MAX_FINGERPRINT_LEN,
                "fingerprint",
            ),
            Self::PairingApproved {
                agent_fingerprint, ..
            } => check_len(
                agent_fingerprint.as_str(),
                MAX_FINGERPRINT_LEN,
                "fingerprint",
            ),
            Self::PairingRejected { reason } | Self::Bye { reason } => {
                check_len(reason, MAX_REASON_LEN, "reason")
            }
            Self::Offer { sdp } | Self::Answer { sdp } => check_len(sdp, MAX_SDP_LEN, "sdp"),
            Self::IceCandidate { candidate } => check_len(candidate, MAX_ICE_LEN, "ice candidate"),
            Self::Error { message, .. } => check_len(message, MAX_REASON_LEN, "error message"),
        }
    }

    /// 序列化为 JSON 字节（用于 WebSocket 文本帧）。
    pub fn to_json(&self) -> Result<Vec<u8>, PulsarError> {
        serde_json::to_vec(self).map_err(|e| PulsarError::Session(e.to_string()))
    }

    /// 从 JSON 字节反序列化。
    pub fn from_json(bytes: &[u8]) -> Result<Self, PulsarError> {
        if bytes.len() > MAX_WIRE_BYTES {
            return Err(PulsarError::Session(format!(
                "信令帧超长：{} > {MAX_WIRE_BYTES}",
                bytes.len()
            )));
        }
        serde_json::from_slice(bytes).map_err(|e| PulsarError::Session(e.to_string()))
    }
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

    #[test]
    fn signaling_message_roundtrips_json() {
        let messages = [
            SignalingMessage::PairingRequest {
                code: PairingCode::generate(),
                viewer_fingerprint: IdentityFingerprint::new("viewer-fp".to_string()),
            },
            SignalingMessage::PairingApproved {
                agent_fingerprint: IdentityFingerprint::new("agent-fp".to_string()),
                session: SessionConfig::default(),
            },
            SignalingMessage::PairingRejected {
                reason: "用户未确认".to_string(),
            },
            SignalingMessage::Offer {
                sdp: "v=0\r\no=- 1 1 IN IP4 127.0.0.1".to_string(),
            },
            SignalingMessage::Answer {
                sdp: "v=0\r\no=- 2 1 IN IP4 127.0.0.1".to_string(),
            },
            SignalingMessage::IceCandidate {
                candidate: "candidate:1 1 udp 2122260223 127.0.0.1 54000 typ host".to_string(),
            },
            SignalingMessage::Bye {
                reason: "挂断".to_string(),
            },
            SignalingMessage::Error {
                code: SignalErrorCode::RoomFull,
                message: "房间已占用".to_string(),
            },
        ];

        for msg in messages {
            msg.validate().unwrap();
            let bytes = msg.to_json().unwrap();
            assert!(bytes.len() <= MAX_WIRE_BYTES);
            let restored = SignalingMessage::from_json(&bytes).unwrap();
            assert_eq!(msg, restored);
        }
    }

    #[test]
    fn signaling_frame_rejects_oversized_sdp() {
        let msg = SignalingMessage::Offer {
            sdp: "x".repeat(MAX_SDP_LEN + 1),
        };
        assert!(msg.validate().is_err());
    }

    #[test]
    fn signaling_message_rejects_garbage_json() {
        assert!(SignalingMessage::from_json(b"not-json").is_err());
        assert!(SignalingMessage::from_json(&vec![b'x'; MAX_WIRE_BYTES + 1]).is_err());
    }

    #[test]
    fn signaling_json_carries_kind_tag() {
        let msg = SignalingMessage::Answer {
            sdp: "v=0".to_string(),
        };
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["kind"], "answer");
    }

    #[test]
    fn websocket_url_builds_role_endpoint() {
        assert_eq!(
            websocket_url("ws://127.0.0.1:8080/", Role::Agent, "ABCD1234WXYZ"),
            "ws://127.0.0.1:8080/ws/agent?code=ABCD1234WXYZ"
        );
        assert_eq!(
            websocket_url("ws://host:9000", Role::Viewer, "CODE"),
            "ws://host:9000/ws/viewer?code=CODE"
        );
    }
}
