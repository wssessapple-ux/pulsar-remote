//! Pulsar 被控端 Agent 入口。
//!
//! 职责：屏幕采集、编码、输入注入、本地授权确认、WebRTC 会话。
//! 平台后端通过 trait 隔离，Windows / Linux / macOS 各自实现。

use pulsar_agent::{AgentConfig, Runtime};

fn main() {
    tracing::info!("pulsar-agent 启动");
    let config = AgentConfig::default();
    let mut runtime = Runtime::new();

    tracing::info!(
        "监听 {}，模拟源={}，编码={}，帧率={}fps",
        config.listen.label(),
        config.mock_source,
        config.session.codec.label(),
        config.session.fps.as_fps()
    );

    let _ = &mut runtime;
    // TODO: 接入 WebRTC 会话、信令通道与真机平台后端。
}
