//! Pulsar Broker 可执行入口。

use std::net::SocketAddr;
use std::sync::Arc;

use pulsar_broker::server;
use pulsar_broker::SignalingHub;

#[tokio::main]
async fn main() {
    let addr = std::env::var("PULSAR_BROKER_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let addr: SocketAddr = addr
        .parse()
        .expect("PULSAR_BROKER_BIND 不是合法的 socket 地址");

    let hub = Arc::new(SignalingHub::default());
    tracing::info!(%addr, "pulsar-broker 信令服务启动；配对码 TTL 默认 120s，Broker 不接触媒体明文");

    server::serve(addr, hub)
        .await
        .expect("broker 服务异常退出");
}
