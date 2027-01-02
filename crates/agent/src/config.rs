//! Agent 运行配置。

use pulsar_shared::SessionConfig;

/// 编码器选择策略。
///
/// 硬件编码器（Windows Media Foundation 等）在初始化失败时按策略决定是否回落软编；
/// 软编始终保留为永久兜底，避免无硬编后端的机器无法出帧。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EncoderKind {
    /// 优先尝试硬件编码，不可用自动回落 OpenH264 软编。
    #[default]
    Auto,
    /// 强制硬件编码，初始化失败即不回落软编（用于确认硬编是否真的可用）。
    Hardware,
    /// 强制 OpenH264 软编，不尝试硬编。
    Soft,
}

impl EncoderKind {
    /// 面板/日志展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动（优先硬编，回落软编）",
            Self::Hardware => "强制硬编",
            Self::Soft => "强制软编",
        }
    }
}

impl std::str::FromStr for EncoderKind {
    type Err = ();

    /// 从环境变量/配置串解析；未知值回落 [`EncoderKind::Auto`]。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let kind = match s.trim().to_ascii_lowercase().as_str() {
            "hardware" | "hard" | "hw" => Self::Hardware,
            "soft" | "sw" => Self::Soft,
            _ => Self::Auto,
        };
        Ok(kind)
    }
}

/// 监听地址档位：回环（单机自测）或局域网（跨设备接入）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenAddr {
    /// 仅本机回环，`127.0.0.1`。
    Loopback,
    /// 监听所有网卡，供局域网/虚机/手机接入，`0.0.0.0`。
    Lan,
}

impl ListenAddr {
    /// 绑定用地址。
    pub fn bind(self) -> &'static str {
        match self {
            Self::Loopback => "127.0.0.1",
            Self::Lan => "0.0.0.0",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Loopback => "loopback (127.0.0.1)",
            Self::Lan => "lan (0.0.0.0)",
        }
    }
}

/// 默认 STUN 服务器列表；跨设备打洞兜底，自建 TURN 中继后续在配置/环境变量接入。
pub const DEFAULT_STUN_URLS: &[&str] = &[
    "stun:stun.l.google.com:19302",
    "stun:stun1.l.google.com:19302",
];

/// Agent 启动配置。
#[derive(Clone, Debug)]
pub struct AgentConfig {
    /// 监听地址档位。
    pub listen: ListenAddr,
    /// 是否使用模拟采集源（开发自测，不采真屏）。
    pub mock_source: bool,
    /// 是否建立 WebRTC PeerConnection；纯信令回环测试可关闭。
    pub webrtc: bool,
    /// ICE 服务器（STUN/TURN）URL 列表；空列表表示仅 host 候选。
    pub ice_servers: Vec<String>,
    /// 会话媒体参数。
    pub session: SessionConfig,
    /// 编码器线程数（OpenH264 软编）；1 为低配取向，多核可上调。
    pub encoder_threads: u32,
    /// 编码器选择策略（硬编优先 / 强制硬编 / 强制软编）。
    pub encoder_kind: EncoderKind,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            listen: ListenAddr::Loopback,
            mock_source: true,
            webrtc: true,
            ice_servers: DEFAULT_STUN_URLS.iter().map(|s| s.to_string()).collect(),
            session: SessionConfig::default(),
            encoder_threads: 1,
            encoder_kind: EncoderKind::default(),
        }
    }
}
