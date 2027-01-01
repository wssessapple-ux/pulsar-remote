//! DataChannel 输入报文接收：解析、校验、注入后端并计数。
//!
//! 真实 PeerConnection 接入后，DataChannel 的消息轮询循环把每条报文交给
//! [`InputIngestor::feed`]；注入后端与平台无关，由 trait 隔离。

use crate::platform::InputBackend;
use crate::runtime::AgentCounters;
use pulsar_shared::InputEvent;
use std::sync::{Arc, Mutex};

/// 接收并处理远端回传的键鼠事件。
pub struct InputIngestor {
    backend: Mutex<Box<dyn InputBackend>>,
    /// 可选共享计数；注入成功时同步累加，供 GUI 刷新面板。
    counters: Option<Arc<AgentCounters>>,
    /// 已成功解析并校验通过的事件数。
    pub received: u64,
    /// 解析/校验/注入失败的事件数。
    pub rejected: u64,
}

impl InputIngestor {
    pub fn new(backend: Box<dyn InputBackend>) -> Self {
        Self {
            backend: Mutex::new(backend),
            counters: None,
            received: 0,
            rejected: 0,
        }
    }

    /// 挂上共享计数句柄；注入成功事件同步累加到计数器。
    pub fn attach_counters(&mut self, counters: Arc<AgentCounters>) {
        self.counters = Some(counters);
    }

    /// 处理一条 DataChannel 报文（文本 JSON）。
    ///
    /// 非法报文只计入 `rejected` 并记录调试日志，不中断会话；注入后端失败
    /// 同样视为 rejected，等待真机后端替换后再区分错误类型。
    pub fn feed(&mut self, data: &[u8]) {
        let event = match InputEvent::from_json(data) {
            Ok(event) => event,
            Err(e) => {
                self.rejected += 1;
                tracing::debug!(%e, "输入报文解析失败");
                return;
            }
        };

        let result = match self.backend.lock() {
            Ok(mut backend) => backend.inject(event),
            Err(e) => Err(pulsar_shared::PulsarError::Io(e.to_string())),
        };

        match result {
            Ok(()) => {
                self.received += 1;
                if let Some(counters) = &self.counters {
                    counters.record_input();
                }
            }
            Err(e) => {
                self.rejected += 1;
                tracing::warn!(%e, "输入事件注入失败");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockInput;
    use pulsar_shared::MouseButton;

    fn ingestor() -> InputIngestor {
        InputIngestor::new(Box::new(MockInput))
    }

    #[test]
    fn feed_valid_event_counts_received() {
        let mut ingestor = ingestor();
        let bytes = InputEvent::MouseMove { x: 128, y: 64 }.to_json().unwrap();
        ingestor.feed(&bytes);
        assert_eq!(ingestor.received, 1);
        assert_eq!(ingestor.rejected, 0);
    }

    #[test]
    fn feed_each_variant_roundtrips() {
        let mut ingestor = ingestor();
        let events = [
            InputEvent::MouseDown {
                button: MouseButton::Left,
                x: 10,
                y: 20,
            },
            InputEvent::MouseUp {
                button: MouseButton::Middle,
                x: 10,
                y: 20,
            },
            InputEvent::MouseWheel { delta_y: -4 },
            InputEvent::KeyDown { key_code: 65 },
            InputEvent::KeyUp { key_code: 65 },
        ];
        for event in events {
            ingestor.feed(&event.to_json().unwrap());
        }
        assert_eq!(ingestor.received, 5);
        assert_eq!(ingestor.rejected, 0);
    }

    #[test]
    fn feed_garbage_counts_rejected() {
        let mut ingestor = ingestor();
        ingestor.feed(b"not-json");
        ingestor.feed(&vec![b'x'; 16_385]);
        assert_eq!(ingestor.received, 0);
        assert_eq!(ingestor.rejected, 2);
    }
}
