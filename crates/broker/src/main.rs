//! Pulsar Broker（骨架）。
//!
//! 可选自建信令服务：维护配对码到 Agent 的临时映射，交换 SDP/ICE。
//! 不保存账号、不接触媒体明文；中继仅转发 DTLS-SRTP 密文。

use pulsar_shared::FrameRate;

fn main() {
    let _default_fps = FrameRate::default();
    tracing::info!("pulsar-broker 骨架已启动（信令映射与中继待实现）");
}
