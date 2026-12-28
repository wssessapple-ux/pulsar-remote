// Pulsar Viewer 骨架：WebRTC 接入、画面渲染、键鼠回传。
// 第一版纯浏览器主控，无账号体系，配对码带外确认。

const ua = navigator.userAgent;
const isIos =
  /iphone|ipad|ipod/i.test(ua) ||
  (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
const isSafari = /^((?!chrome|edg|firefox|android).)*safari/i.test(ua);

const banner = document.getElementById('compat-banner');
if (isIos || isSafari) {
  banner.hidden = false;
  banner.textContent =
    'iOS/Safari 提示：编码 H.264 优先；VP8 在 Safari 可能无法解码，若画面黑屏请换桌面浏览器对照。';
}

// 编码协商优先级：H.264 优先，VP8 兜底。
const PREFERRED_CODECS = ['H264', 'VP8'];

const codeInput = document.getElementById('code');
const connectBtn = document.getElementById('connect-btn');
const disconnectBtn = document.getElementById('disconnect-btn');
const video = document.getElementById('remote-video');
const fingerprintEl = document.getElementById('fingerprint');
const pairingPanel = document.getElementById('pairing-panel');
const streamPanel = document.getElementById('stream-panel');
const statsEl = document.getElementById('stats');

let peerConnection = null;
let connected = false;

function setStatus(text) {
  statsEl.textContent = text;
}

function showStream() {
  streamPanel.hidden = false;
  pairingPanel.hidden = true;
}

function showPairing() {
  pairingPanel.hidden = false;
  streamPanel.hidden = true;
}

async function connect() {
  const code = codeInput.value.trim();
  if (!code) {
    setStatus('请输入配对码');
    return;
  }
  // TODO: 经 Broker 发送 PairingRequest，核对 Agent 指纹后建 WebRTC 会话。
  fingerprintEl.hidden = false;
  fingerprintEl.textContent = '指纹核对待接入信令';
  setStatus('等待接入…');
}

function disconnect() {
  if (peerConnection) {
    peerConnection.close();
    peerConnection = null;
  }
  connected = false;
  showPairing();
  setStatus('未连接');
}

connectBtn.addEventListener('click', connect);
disconnectBtn.addEventListener('click', disconnect);

// 后续：ontrack 接远端画面，键鼠事件回传走数据通道。
