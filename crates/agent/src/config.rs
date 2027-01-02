//! Agent 运行配置。

use pulsar_shared::SessionConfig;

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
        }
    }
}
