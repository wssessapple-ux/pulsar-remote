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

/// Agent 启动配置。
#[derive(Clone, Debug)]
pub struct AgentConfig {
    /// 监听地址档位。
    pub listen: ListenAddr,
    /// 是否使用模拟采集源（开发自测，不采真屏）。
    pub mock_source: bool,
    /// 是否建立 WebRTC PeerConnection；纯信令回环测试可关闭。
    pub webrtc: bool,
    /// 会话媒体参数。
    pub session: SessionConfig,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            listen: ListenAddr::Loopback,
            mock_source: true,
            webrtc: true,
            session: SessionConfig::default(),
        }
    }
}
