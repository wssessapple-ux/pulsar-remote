//! Pulsar 被控端 Agent（骨架）。
//!
//! 职责：屏幕采集、编码、输入注入、本地授权确认、WebRTC 会话。
//! 平台后端（采集/编码/输入）放在 `platforms/win`，通过 trait 隔离，
//! 后续补 Linux/macOS 只新增后端实现。

use pulsar_shared::FrameRate;

fn main() {
    let _default_fps = FrameRate::default();
    tracing::info!("pulsar-agent 骨架已启动（采集/编码/输入注入待平台后端实现）");
}
