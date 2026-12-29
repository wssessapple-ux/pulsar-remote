// Pulsar 浏览器主控：信令对接 + WebRTC 渲染。
// 信令报文形状与 Rust 端 pulsar_shared::SignalingMessage 一一对应。

'use strict';

const $ = (id) => document.getElementById(id);

let ws = null;
let pc = null;
let remoteStream = null;

function status(text) {
  $('status').textContent = text;
}

function websocketUrl(base, role, code) {
  const safe = String(base).replace(/\/+$/, '');
  return `${safe}/ws/${role}?code=${encodeURIComponent(code)}`;
}

function isIos() {
  return /iPad|iPhone|iPod/.test(navigator.userAgent);
}

if (isIos()) {
  $('ios-note').hidden = false;
}

function sendMessage(msg) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(msg));
  }
}

function showSession(session) {
  if (!session) return;
  const codec = session.codec || '?';
  const fps = session.fps || '?';
  const res = `${session.width}x${session.height}`;
  $('session').textContent = `协商：${res} · ${fps} · ${codec}`;
}

async function ensurePeerConnection() {
  if (pc) return;
  // 回环自测不需要 STUN；跨设备公网接入在 V1 补 STUN/TURN 配置。
  pc = new RTCPeerConnection({ iceServers: [] });

  pc.onicecandidate = (event) => {
    if (event.candidate) {
      sendMessage({ kind: 'ice_candidate', candidate: event.candidate.candidate });
    }
  };

  pc.ontrack = (event) => {
    remoteStream = event.streams[0];
    $('remote').srcObject = remoteStream;
    status('已收到远端画面');
  };

  pc.onconnectionstatechange = () => {
    if (pc) status(`WebRTC 状态：${pc.connectionState}`);
  };
}

async function handleMessage(msg) {
  switch (msg.kind) {
    case 'pairing_approved':
      $('fingerprint').textContent = `Agent 指纹：${msg.agent_fingerprint}`;
      showSession(msg.session);
      status('已批准接入，等待媒体协商');
      await ensurePeerConnection();
      break;

    case 'pairing_rejected':
      status(`接入被拒绝：${msg.reason}`);
      break;

    case 'offer':
      await ensurePeerConnection();
      await pc.setRemoteDescription({ type: 'offer', sdp: msg.sdp });
      const answer = await pc.createAnswer();
      await pc.setLocalDescription(answer);
      sendMessage({ kind: 'answer', sdp: answer.sdp });
      break;

    case 'answer':
      await pc.setRemoteDescription({ type: 'answer', sdp: msg.sdp });
      break;

    case 'ice_candidate':
      await pc.addIceCandidate({ candidate: msg.candidate }).catch(() => {});
      break;

    case 'bye':
      status(`已挂断：${msg.reason}`);
      disconnect();
      break;

    case 'error':
      status(`信令错误：${msg.message}`);
      break;

    default:
      // 未知报文先忽略，避免前端阻塞会话。
      break;
  }
}

async function connect() {
  const base = $('broker-url').value.trim();
  const code = $('code').value.trim();
  if (!base || !code) {
    status('请填写 Broker 地址与配对码');
    return;
  }

  disconnect();
  status('连接中…');

  try {
    ws = new WebSocket(websocketUrl(base, 'viewer', code));
  } catch (err) {
    status(`地址无效：${err.message}`);
    return;
  }

  ws.onopen = () => {
    sendMessage({
      kind: 'pairing_request',
      code,
      viewer_fingerprint: 'viewer-local',
    });
  };

  ws.onmessage = (event) => {
    let msg;
    try {
      msg = JSON.parse(event.data);
    } catch {
      return;
    }
    handleMessage(msg).catch((err) => status(`会话处理异常：${err.message}`));
  };

  ws.onclose = () => status('已断开');

  ws.onerror = () => status('信令连接错误');
}

function disconnect() {
  if (ws) {
    sendMessage({ kind: 'bye', reason: 'viewer 主动断开' });
    ws.onclose = null;
    ws.close();
    ws = null;
  }
  if (pc) {
    pc.close();
    pc = null;
  }
  if (remoteStream) {
    remoteStream.getTracks().forEach((t) => t.stop());
    remoteStream = null;
  }
  $('remote').srcObject = null;
  status('未连接');
}

// 本地占位预览：棋盘格 + 时间戳，验证浏览器渲染链路。
function startLocalPreview() {
  const canvas = $('mock');
  const ctx = canvas.getContext('2d');
  const local = $('local');

  function drawFrame() {
    const w = canvas.width;
    const h = canvas.height;
    const cell = 40;
    for (let y = 0; y < h / cell; y += 1) {
      for (let x = 0; x < w / cell; x += 1) {
        ctx.fillStyle = (x + y) % 2 === 0 ? '#26303c' : '#1b222b';
        ctx.fillRect(x * cell, y * cell, cell, cell);
      }
    }
    ctx.fillStyle = '#e6e8eb';
    ctx.font = '16px system-ui';
    ctx.fillText(new Date().toLocaleTimeString(), 16, 36);
  }

  drawFrame();
  const stream = canvas.captureStream(30);
  local.srcObject = stream;
  setInterval(drawFrame, 1000);
}

$('connect').addEventListener('click', connect);
$('disconnect').addEventListener('click', disconnect);

startLocalPreview();
