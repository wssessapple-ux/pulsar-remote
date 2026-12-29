//! 信令房间路由表：按配对码维护 Agent / Viewer 两个槽位，双向转发信令报文。
//!
//! 本层只做内存态路由，不保存账号、不接触媒体明文；房间短 TTL，断线即清理。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use pulsar_shared::{Role, SignalingMessage};
use tokio::sync::mpsc::UnboundedSender;

/// 对端出站消息通道：Broker 收到对端报文后通过它写给 WebSocket 连接。
pub type PeerTx = UnboundedSender<Vec<u8>>;

/// 单个配对房间：一对 Agent / Viewer 槽位。
#[derive(Debug)]
struct Room {
    agent: Option<PeerTx>,
    viewer: Option<PeerTx>,
    created_at: Instant,
    ttl: Duration,
}

impl Room {
    fn slot_mut(&mut self, role: Role) -> &mut Option<PeerTx> {
        match role {
            Role::Agent => &mut self.agent,
            Role::Viewer => &mut self.viewer,
        }
    }

    fn opposite(&self, role: Role) -> Option<&PeerTx> {
        match role {
            Role::Agent => self.viewer.as_ref(),
            Role::Viewer => self.agent.as_ref(),
        }
    }

    fn is_empty(&self) -> bool {
        self.agent.is_none() && self.viewer.is_none()
    }

    fn is_expired(&self, now: Instant) -> bool {
        now.duration_since(self.created_at) >= self.ttl
    }
}

/// 信令路由错误。
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    /// 配对码不存在或已过期。
    #[error("配对码不存在或已过期")]
    NotFound,
    /// 该角色槽位已被占用。
    #[error("该角色已在房间内（槽位占用）")]
    SlotOccupied,
    /// 对端已离开房间。
    #[error("对端已离开房间")]
    PeerGone,
    /// 报文校验失败。
    #[error("信令报文校验失败：{0}")]
    InvalidMessage(String),
}

/// 房间路由表（异步安全，多连接共享同一个实例）。
#[derive(Debug)]
pub struct SignalingHub {
    rooms: tokio::sync::Mutex<HashMap<String, Room>>,
    ttl: Duration,
}

impl Default for SignalingHub {
    fn default() -> Self {
        Self::new(Duration::from_secs(120))
    }
}

impl SignalingHub {
    pub fn new(ttl: Duration) -> Self {
        Self {
            rooms: tokio::sync::Mutex::new(HashMap::new()),
            ttl,
        }
    }

    /// 某角色接入房间，占用对应槽位。槽位已占用则拒绝。
    pub async fn register(&self, code: &str, role: Role, tx: PeerTx) -> Result<(), HubError> {
        let mut rooms = self.rooms.lock().await;
        self.purge_expired_locked(&mut rooms);

        let room = rooms.entry(code.to_string()).or_insert_with(|| Room {
            agent: None,
            viewer: None,
            created_at: Instant::now(),
            ttl: self.ttl,
        });

        let slot = room.slot_mut(role);
        if slot.is_some() {
            return Err(HubError::SlotOccupied);
        }
        *slot = Some(tx);
        Ok(())
    }

    /// 把报文从 `from` 角色转发给房间内的对端。
    pub async fn forward(
        &self,
        code: &str,
        from: Role,
        msg: &SignalingMessage,
    ) -> Result<(), HubError> {
        msg.validate()
            .map_err(|e| HubError::InvalidMessage(e.to_string()))?;

        let rooms = self.rooms.lock().await;
        let room = rooms.get(code).ok_or(HubError::NotFound)?;
        let peer = room.opposite(from).ok_or(HubError::PeerGone)?;

        let bytes = msg
            .to_json()
            .map_err(|e| HubError::InvalidMessage(e.to_string()))?;
        peer.send(bytes).map_err(|_| HubError::PeerGone)
    }

    /// 某角色离开房间；房间清空后移除。
    pub async fn leave(&self, code: &str, role: Role) {
        let mut rooms = self.rooms.lock().await;
        let Some(room) = rooms.get_mut(code) else {
            return;
        };
        *room.slot_mut(role) = None;
        if room.is_empty() {
            rooms.remove(code);
        }
    }

    /// 主动清理过期房间。
    pub async fn purge_expired(&self) {
        let mut rooms = self.rooms.lock().await;
        self.purge_expired_locked(&mut rooms);
    }

    fn purge_expired_locked(&self, rooms: &mut HashMap<String, Room>) {
        let now = Instant::now();
        rooms.retain(|_, room| !room.is_expired(now));
    }

    /// 当前房间数（观测/测试用）。
    pub async fn len(&self) -> usize {
        self.rooms.lock().await.len()
    }

    /// 是否没有任何房间。
    pub async fn is_empty(&self) -> bool {
        self.rooms.lock().await.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulsar_shared::{IdentityFingerprint, PairingCode};

    fn request() -> SignalingMessage {
        SignalingMessage::PairingRequest {
            code: PairingCode::generate(),
            viewer_fingerprint: IdentityFingerprint::new("fp".to_string()),
        }
    }

    #[tokio::test]
    async fn register_two_roles_and_forward() {
        let hub = SignalingHub::default();
        let code = "TESTCODE";
        let (agent_tx, mut agent_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (viewer_tx, mut viewer_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

        hub.register(code, Role::Agent, agent_tx).await.unwrap();
        hub.register(code, Role::Viewer, viewer_tx).await.unwrap();

        hub.forward(code, Role::Viewer, &request()).await.unwrap();
        let bytes = agent_rx.recv().await.unwrap();
        let msg = SignalingMessage::from_json(&bytes).unwrap();
        assert!(matches!(msg, SignalingMessage::PairingRequest { .. }));

        let offer = SignalingMessage::Offer {
            sdp: "v=0".to_string(),
        };
        hub.forward(code, Role::Agent, &offer).await.unwrap();
        let bytes = viewer_rx.recv().await.unwrap();
        let msg = SignalingMessage::from_json(&bytes).unwrap();
        assert!(matches!(msg, SignalingMessage::Offer { .. }));
    }

    #[tokio::test]
    async fn duplicate_slot_is_rejected() {
        let hub = SignalingHub::default();
        let code = "DUP";
        let (tx1, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (tx2, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        hub.register(code, Role::Agent, tx1).await.unwrap();
        assert!(hub.register(code, Role::Agent, tx2).await.is_err());
    }

    #[tokio::test]
    async fn leave_removes_empty_room() {
        let hub = SignalingHub::default();
        let code = "LEAVE";
        let (agent_tx, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (viewer_tx, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        hub.register(code, Role::Agent, agent_tx).await.unwrap();
        hub.register(code, Role::Viewer, viewer_tx).await.unwrap();
        hub.leave(code, Role::Agent).await;
        assert_eq!(hub.len().await, 1);
        hub.leave(code, Role::Viewer).await;
        assert_eq!(hub.len().await, 0);
    }

    #[tokio::test]
    async fn forward_to_absent_peer_fails() {
        let hub = SignalingHub::default();
        let code = "ONE";
        let (tx, _) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        hub.register(code, Role::Agent, tx).await.unwrap();
        assert!(hub.forward(code, Role::Agent, &request()).await.is_err());
    }
}
