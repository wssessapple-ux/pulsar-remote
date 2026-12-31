# 架构设计

## 1. 总览

```
┌──────────────┐   配对码/指纹    ┌──────────────┐   SDP/ICE    ┌──────────────┐
│  Viewer 浏览器 │ ─────────────▶ │    Broker     │ ───────────▶ │   Agent 桌面  │
│  (纯 Web)     │ ◀─────────────  │ (可选自建)     │ ◀─────────── │  (Rust)      │
└──────────────┘   指纹/会话参数  └──────────────┘  DTLS-SRTP  └──────┬───────┘
                                                                        │ 采集/编码/注入
                                                                        ▼
                                                                  本机屏幕/输入
```

### 1.1 端到端数据流解析图

三条面分开走：**信令面**（Broker 路由配对/SDP/ICE）、**媒体面**（Agent 采集编码后经 RTP/SRTP P2P 直连到浏览器原生解码）、**输入面**（键鼠事件走 DataChannel 回 Agent 注入）。

```mermaid
flowchart LR
  subgraph VP["Viewer 浏览器（viewer-web 纯静态）"]
    VKEY["键鼠采集 / 配对码输入"]
    VDEC["ontrack 接收远端轨道"]
    VDEC2["浏览器原生解码 H.264 / VP8"]
    VVID["&lt;video&gt; 渲染"]
  end

  subgraph BR["Broker（可选自建）"]
    HUB["配对码临时映射 + WebSocket 信令路由"]
    REL["媒体中继（兜底，仅转发密文）"]
  end

  subgraph AG["Agent（Rust 被控端）"]
    CAP["采集后端 CaptureBackend（X11 / DXGI / CGDisplay）"]
    ENC["编码后端 EncodeBackend（OpenH264 软编 H.264，Linux）"]
    TRK["本地视频轨道"]
    INJ["注入后端 InputBackend（uinput / Win / macOS）"]
  end

  VKEY -. "配对请求 / SDP / ICE" .-> HUB
  HUB -. "信令路由" .-> AG
  HUB -. "批准 / SDP / ICE" .-> VKEY

  CAP --> ENC --> TRK
  TRK == "RTP / DTLS-SRTP（P2P 直连）" ==> VDEC
  VDEC --> VDEC2 --> VVID

  VKEY == "键鼠事件 · DataChannel" ==> INJ

  TRK -. "对称 NAT 打不穿时" .-> REL
  REL -. "密文转发" .-> VDEC
```

- 媒体流优先走 WebRTC P2P，DTLS-SRTP 加密；打不穿才走 Broker 中继，中继只转发密文、不解码。
- Broker 是可选组件：纯局域网直连可以不起 Broker。
- 浏览器侧不内嵌可手动调用的 H.264 解码器：远端 RTP 轨道由 WebRTC 交给浏览器内置管线解码，页面只负责接轨、自动播放、读取协商编码与回显状态。

## 2. 模块边界

| crate | 职责 | 不负责 |
|---|---|---|
| `shared` | 跨端消息、能力协商、输入事件、身份指纹、错误类型 | 网络、采集、UI |
| `agent` | 会话编排、配置、运行时状态、本地授权、调用平台后端 | 直接写平台 API（走 trait） |
| `broker` | 配对码临时映射、信令路由、候选交换 | 解密媒体、存账号 |
| `viewer-web` | 浏览器解码渲染、键鼠回传、指纹核对、兼容提示 | 原生系统能力 |

### 平台后端 trait

```text
CaptureBackend  → 帧序列（Present 事件驱动）
EncodeBackend   → 帧 → 编码码流（H.264 优先，VP8 兜底）
InputBackend    → InputEvent → 本机注入
```

后端按平台隔离：
- **Linux**：X11 采集（`XGetImage`）与 uinput 注入已落地；非 mock 编码接 OpenH264 软编（H.264，单线程，码率/帧率取自会话配置），初始化失败回退占位编码器。
- **Windows / macOS**：采集、编码、注入后端仍为 trait 占位，待在对应平台编译调试后接入。

新增平台只补对应后端，不动 `agent` 编排层。

### 编码与浏览器解码兼容

- 协商优先级 **H.264 → VP8**；移动端/Safari 对 VP8 支持弱，优先 H.264。
- 浏览器接收端启动时探测 `RTCRtpReceiver.getCapabilities('video')`，能力集缺 H.264 时界面提示；会话建立后回读接收端实际协商编码 MIME 并展示。
- 远端视频已置静音以满足自动播放策略；`onplaying/onwaiting/onerror/onmute/onunmute/onended` 分别回显出帧、缓冲、解码错误与轨道生命周期。
- 前端检测到 iOS/Safari 时显示兼容提示；解码不通先记为浏览器兼容问题，换桌面浏览器对照，不归因到编码链路。

## 3. 配对与信任（TOFU）

1. Agent 生成长期身份密钥对，本地显示一次性配对码（12 位、高熵、60–120s TTL、用完即废）。
2. Viewer 输码接入，Broker 回传 Agent 指纹；两端显示指纹，人工在 Agent 本地确认。
3. 指纹比对一致才建会话；首次信任后记录 Viewer 指纹，二次连接自动比对，指纹变更重新询问。
4. Broker 侧不存配对码明文，只存码哈希 / 公钥指纹的临时映射。

## 4. 帧率与自适应

- 默认 60fps，可选 30/60/90；90fps 需屏幕、编码器、解码三者同时支持，否则回落 60。
- 采集按 Present 事件出帧，静止画面只传变化区域。
- 弱网/弱机：先降帧，再降码率；编码优先硬件，核显不足时降分辨率而非内置软编大库。

## 5. 体积控制

- release：`lto=fat`、`codegen-units=1`、`strip`、`panic=abort`。
- 不内嵌 WebView、不打包额外运行时；编码器只引入 OpenH264 软编（Cisco，BSD-2-Clause，源码随 cc/nasm 本地编译），不整体拉入 FFmpeg。
- CI 硬体积门禁：Agent 发布包超阈值直接失败，依赖体积表随产物留存。

## 6. 已知限制（MVP）

- UAC / 锁屏界面注入受限；
- 浏览器 H.264/VP8 解码互通虽已补齐接收链路与状态回显，实际画面仍待 Linux 虚机/真机出码流后回归；
- 对称 NAT 需 TURN 兜底，中继带宽由自托管方预留。
