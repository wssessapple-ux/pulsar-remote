//! Agent 会话运行时状态与埋点计数。

use std::sync::atomic::{AtomicU64, Ordering};

/// 会话状态机。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// 空闲，等待配对。
    Idle,
    /// 已发起配对，等待本地确认。
    WaitingPairing,
    /// 会话已建立。
    Connected,
    /// 接入被拒绝。
    Rejected,
}

/// 运行时状态：状态机 + 计数器 + 急停标志。
#[derive(Clone, Debug)]
pub struct Runtime {
    pub state: SessionState,
    pub stopped: bool,
    pub frames_captured: u64,
    pub frames_encoded: u64,
    pub events_injected: u64,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            state: SessionState::Idle,
            stopped: false,
            frames_captured: 0,
            frames_encoded: 0,
            events_injected: 0,
        }
    }

    /// 急停：断开并回到空闲，释放采集/注入钩子。
    pub fn emergency_stop(&mut self) {
        self.stopped = true;
        self.state = SessionState::Idle;
    }

    pub fn mark_waiting(&mut self) {
        self.state = SessionState::WaitingPairing;
    }

    pub fn mark_connected(&mut self) {
        self.state = SessionState::Connected;
    }

    pub fn mark_rejected(&mut self) {
        self.state = SessionState::Rejected;
    }

    pub fn record_capture(&mut self) {
        self.frames_captured += 1;
    }

    pub fn record_encode(&mut self) {
        self.frames_encoded += 1;
    }

    pub fn record_input(&mut self) {
        self.events_injected += 1;
    }
}

/// 喂帧/注入路径上跨线程累积的计数，供后台任务原子累加、GUI 线程快照读取。
///
/// 与 [`Runtime`] 的区别：这里要被采集→编码后台任务和输入通道任务共享，
/// 因此用原子计数器包成 `Arc`；GUI 刷新时取快照写入面板。
#[derive(Default, Debug)]
pub struct AgentCounters {
    captured: AtomicU64,
    encoded: AtomicU64,
    injected: AtomicU64,
}

impl AgentCounters {
    /// 记录一帧采集成功。
    pub fn record_capture(&self) {
        self.captured.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一帧编码成功。
    pub fn record_encode(&self) {
        self.encoded.fetch_add(1, Ordering::Relaxed);
    }

    /// 记录一条输入成功注入。
    pub fn record_input(&self) {
        self.injected.fetch_add(1, Ordering::Relaxed);
    }

    /// 取 `(采集, 编码, 注入)` 计数快照。
    pub fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.captured.load(Ordering::Relaxed),
            self.encoded.load(Ordering::Relaxed),
            self.injected.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_stop_resets_state() {
        let mut runtime = Runtime::new();
        runtime.mark_connected();
        runtime.record_capture();
        runtime.emergency_stop();
        assert_eq!(runtime.state, SessionState::Idle);
        assert!(runtime.stopped);
        assert_eq!(runtime.frames_captured, 1);
    }

    #[test]
    fn counters_accumulate() {
        let mut runtime = Runtime::new();
        runtime.record_capture();
        runtime.record_encode();
        runtime.record_input();
        assert_eq!(runtime.frames_captured, 1);
        assert_eq!(runtime.frames_encoded, 1);
        assert_eq!(runtime.events_injected, 1);
    }
}
