// Pulsar 浏览器主控：信令对接 + WebRTC 渲染 + 键鼠事件回传。
// 信令报文形状与 Rust 端 pulsar_shared::SignalingMessage 一一对应；
// 键鼠事件经 DataChannel 回传，报文形状对齐 pulsar_shared::InputEvent。

'use strict';

const $ = (id) => document.getElementById(id);

// 由当前页面地址推导默认 Broker 地址：经 broker 嵌入页打开时直连同源；
// 直接以 file:// 打开静态页时回环到本机默认端口。
function defaultBrokerUrl() {
  if (location.host) {
    const scheme = location.protocol === 'https:' ? 'wss://' : 'ws://';
    return scheme + location.host;
  }
  return 'ws://127.0.0.1:8080';
}
$('broker-url').value = defaultBrokerUrl();

// 默认 STUN 服务器，与 Agent 侧 DEFAULT_STUN_URLS 对齐；跨设备打洞兜底，
// 自建 TURN 中继后续接入。回环自测不依赖 STUN，host 候选即可连通。
const DEFAULT_ICE_SERVERS = [
  { urls: 'stun:stun.l.google.com:19302' },
  { urls: 'stun:stun1.l.google.com:19302' },
];

let ws = null;
let pc = null;
let remoteStream = null;
let inputChannel = null;

// 已挂载的键鼠监听，断开时摘除避免泄漏。
const inputListeners = [];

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

// 探测浏览器原生 WebRTC 解码能力：WebRTC 不暴露可手动调用的 H.264/VP8 解码器，
// 解码由浏览器内置管线完成；这里只读取接收端能力集，判断 H.264 / VP8 是否可解。
function probeDecoderCapabilities() {
  if (typeof RTCRtpReceiver === 'undefined' || typeof RTCRtpReceiver.getCapabilities !== 'function') {
    return { h264: null, vp8: null, list: [] };
  }
  const caps = RTCRtpReceiver.getCapabilities('video');
  const list = (caps && caps.codecs ? caps.codecs : []).map((c) => c.mimeType);
  const has = (mime) => list.some((m) => m.toLowerCase() === mime);
  return { h264: has('video/H264'), vp8: has('video/VP8'), list };
}

// 读取当前会话接收端实际协商出的编码 MIME（如 video/H264），用于在界面上展示解码格式。
function describeNegotiatedCodec() {
  if (!pc || !pc.getReceivers) return;
  const receiver = pc.getReceivers()[0];
  if (!receiver) return;
  const codecs = (receiver.getParameters().codecs) || [];
  const mime = codecs.map((c) => c.mimeType).find(Boolean);
  if (mime) {
    $('codec').textContent = `协商编码：${mime}`;
  }
}

const decoderCaps = probeDecoderCapabilities();
if (decoderCaps.h264 === false) {
  $('decoder').textContent = '本浏览器能力集未见 H.264；若对端只发 H.264，将无法解码（可换 Chrome/Edge/Safari 对照）。';
} else if (decoderCaps.h264 === true) {
  $('decoder').textContent = `浏览器解码能力：${decoderCaps.list.join(' · ')}`;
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

function remoteRect() {
  return $('remote').getBoundingClientRect();
}

function mapButton(button) {
  switch (button) {
    case 0:
      return 'left';
    case 2:
      return 'right';
    case 1:
      return 'middle';
    default:
      return 'left';
  }
}

function sendInput(event) {
  if (inputChannel && inputChannel.readyState === 'open') {
    inputChannel.send(JSON.stringify(event));
  }
}

function attachInputListeners() {
  const video = $('remote');

  const onMouseMove = (e) => {
    const rect = remoteRect();
    const x = Math.max(0, Math.round(e.clientX - rect.left));
    const y = Math.max(0, Math.round(e.clientY - rect.top));
    sendInput({ kind: 'mouse_move', x, y });
  };

  const onMouseDown = (e) => {
    const rect = remoteRect();
    const x = Math.max(0, Math.round(e.clientX - rect.left));
    const y = Math.max(0, Math.round(e.clientY - rect.top));
    sendInput({ kind: 'mouse_down', button: mapButton(e.button), x, y });
  };

  const onMouseUp = (e) => {
    const rect = remoteRect();
    const x = Math.max(0, Math.round(e.clientX - rect.left));
    const y = Math.max(0, Math.round(e.clientY - rect.top));
    sendInput({ kind: 'mouse_up', button: mapButton(e.button), x, y });
  };

  const onWheel = (e) => {
    sendInput({ kind: 'mouse_wheel', delta_y: Math.round(e.deltaY) });
  };

  const onKeyDown = (e) => {
    sendInput({ kind: 'key_down', key_code: e.keyCode });
  };

  const onKeyUp = (e) => {
    sendInput({ kind: 'key_up', key_code: e.keyCode });
  };

  const bind = (target, type, handler, options) => {
    target.addEventListener(type, handler, options);
    inputListeners.push(() => target.removeEventListener(type, handler, options));
  };

  bind(document, 'mousemove', onMouseMove);
  bind(video, 'mousedown', onMouseDown);
  bind(document, 'mouseup', onMouseUp);
  bind(video, 'wheel', onWheel, { passive: true });
  bind(document, 'keydown', onKeyDown);
  bind(document, 'keyup', onKeyUp);
}

function detachInputListeners() {
  inputListeners.forEach((off) => off());
  inputListeners.length = 0;
}

function wireInputChannel(channel) {
  inputChannel = channel;
  channel.onopen = () => {
    attachInputListeners();
    status('输入通道已打开，键鼠事件正在回传');
  };
  channel.onclose = () => {
    detachInputListeners();
    if (inputChannel === channel) inputChannel = null;
  };
  channel.onmessage = () => {
    // 暂未使用 Agent → Viewer 的下行数据事件。
  };
}

async function ensurePeerConnection() {
  if (pc) return;
  // 默认 STUN 打洞兜底；回环自测 host 候选即可连通，TURN 中继后续接入。
  pc = new RTCPeerConnection({ iceServers: DEFAULT_ICE_SERVERS });

  pc.onicecandidate = (event) => {
    if (event.candidate) {
      sendMessage({ kind: 'ice_candidate', candidate: event.candidate.candidate });
    }
  };

  pc.ontrack = (event) => {
    const track = event.track;
    remoteStream = event.streams[0] || new MediaStream([track]);
    const video = $('remote');
    video.srcObject = remoteStream;

    // 轨道生命周期：暂停/恢复/结束都回显到状态行，避免黑屏时无法判断是没出帧还是轨道断了。
    track.onmute = () => status('远端轨道暂停（muted，暂未出帧）');
    track.onunmute = () => status('远端轨道恢复出帧');
    track.onended = () => status('远端轨道结束');

    // 播放/解码反馈：缓冲、开始播放、出错分别回显；解码失败优先看浏览器 Console。
    video.onwaiting = () => status('远端画面缓冲中…');
    video.onplaying = () => {
      status('远端画面播放中');
      describeNegotiatedCodec();
    };
    video.onerror = () => status(`解码/播放出错：${video.error ? video.error.message : '未知错误'}`);

    // 自动播放策略：本链路无音频轨，远端视频已置 muted；play() 被拒（受限策略）只提示手动点画面。
    video.play().catch((err) => status(`自动播放被限制：${err.message}，可点击画面后手动播放`));

    status(`已收到远端画面（${track.kind} · ${track.readyState}）`);
    describeNegotiatedCodec();
  };

  // 通道由 Agent（Offerer）在 Offer 前创建，这里经 ondatachannel 接收。
  pc.ondatachannel = (event) => {
    wireInputChannel(event.channel);
  };

  pc.onconnectionstatechange = () => {
    if (pc) status(`WebRTC 状态：${pc.connectionState}`);
    if (pc && pc.connectionState === 'connected') describeNegotiatedCodec();
  };
}

async function handleMessage(msg) {
  switch (msg.kind) {
    case 'pairing_approved':
      $('fingerprint').textContent = `Agent 指纹：${msg.agent_fingerprint}`;
      showSession(msg.session);
      status('已批准接入；媒体通道待接入，远端画面暂不可用');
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
  detachInputListeners();
  if (inputChannel) {
    inputChannel.onclose = null;
    inputChannel.close();
    inputChannel = null;
  }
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
  $('codec').textContent = '';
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
