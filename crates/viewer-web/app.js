// Pulsar Viewer 骨架：WebRTC 接入、画面渲染、键鼠回传。
// 第一版纯浏览器主控，无账号体系，配对码带外确认。

const codeInput = document.getElementById('code');
const connectBtn = document.getElementById('connect-btn');
const disconnectBtn = document.getElementById('disconnect-btn');
const video = document.getElementById('remote-video');
const fingerprintEl = document.getElementById('fingerprint');
const pairingPanel = document.getElementById('pairing-panel');
const streamPanel = document.getElementById('stream-panel');
const statsEl = document.getElementById('stats');

let peerConnection = null;

connectBtn.addEventListener('click', async () => {
  const code = codeInput.value.trim();
  if (!code) return;
  // TODO: 经 Broker 发送 PairingRequest，拿到 Agent 指纹后在此核对展示。
  fingerprintEl.hidden = false;
  fingerprintEl.textContent = '指纹核对待接入信令';
});

disconnectBtn.addEventListener('click', () => {
  if (peerConnection) {
    peerConnection.close();
    peerConnection = null;
  }
  streamPanel.hidden = true;
  pairingPanel.hidden = false;
  statsEl.textContent = '未连接';
});

// 键鼠事件回传在拿到 MediaStream 与会话后接入。
