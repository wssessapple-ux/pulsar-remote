//! Pulsar Broker 可执行入口。

use std::net::SocketAddr;
use std::sync::Arc;

use pulsar_broker::server;
use pulsar_broker::SignalingHub;
use tracing::Level;

/// 初始化控制台日志；级别由 `PULSAR_LOG` 控制（error/warn/info/debug/trace），默认 info。
fn init_logging() {
    let level = match std::env::var("PULSAR_LOG").unwrap_or_default().as_str() {
        "error" => Level::ERROR,
        "warn" => Level::WARN,
        "debug" => Level::DEBUG,
        "trace" => Level::TRACE,
        _ => Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .init();
}

#[tokio::main]
async fn main() {
    init_logging();

    let addr = std::env::var("PULSAR_BROKER_BIND").unwrap_or_else(|_| "127.0.0.1:8080".to_string());
    let addr: SocketAddr = addr
        .parse()
        .expect("PULSAR_BROKER_BIND 不是合法的 socket 地址");

    let hub = Arc::new(SignalingHub::default());
    tracing::info!(%addr, "pulsar-broker 信令服务启动；配对码 TTL 默认 120s，Broker 不接触媒体明文");
    tracing::info!("浏览器主控页：http://{addr}/");

    server::serve(addr, hub).await.expect("broker 服务异常退出");
}
