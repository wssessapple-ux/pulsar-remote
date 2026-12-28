//! Pulsar Broker 可执行入口。

use pulsar_broker::PairingRegistry;

fn main() {
    tracing::info!("pulsar-broker 启动（信令网络传输待接入）");
    // 注册表在后续接入 WebSocket/信令通道后由会话持有。
    let _registry = PairingRegistry::default();
    tracing::info!("配对码 TTL 默认 120s，过期自动清理；Broker 不接触媒体明文");
}
