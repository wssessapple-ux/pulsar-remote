//! Agent 会话运行时状态与埋点计数。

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
