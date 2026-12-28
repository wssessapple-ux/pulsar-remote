# Pulsar

> 免账号、可自建、低配友好的开源远程桌面：Rust 被控端 + 浏览器主控，默认 WebRTC 直连，默认 60fps（90fps 可选）。

## 定位

- **零账号零注册**：不绑手机号/邮箱，设备靠一次性配对码 + 指纹核对互信。
- **可自建**：信令/中继可完全部署在自己机器上，Broker 只转发密文，不接触画面明文。
- **低配友好**：优先硬件编码，静止画面只传变化区域，弱网先降帧再降码率。
- **轻量体积**：Agent 单二进制，release 体积目标个位数～二十 MB 内，CI 设硬体积门禁。

## 角色

| 角色 | 形态 | 职责 |
|---|---|---|
| Agent（被控端） | 轻量 Rust 桌面程序 | 屏幕采集、编码、输入注入、本地授权确认、WebRTC 会话 |
| Viewer（控制端） | 纯浏览器 | 解码渲染、键鼠回传、配对码输入、指纹核对 |
| Broker（可选） | 自建服务 | 配对码映射、SDP/ICE 交换、兜底中继（只转密文） |

## 仓库结构

```
crates/
├── shared/     # 共享协议：配对、指纹、输入事件、编码/会话参数
├── agent/      # 被控端 Agent（bin）
├── broker/     # 可选信令/中继（bin）
└── viewer-web/ # 纯静态浏览器主控
platforms/win/ # Windows 采集/编码/输入后端（trait 隔离，待实现）
docs/           # 架构、路线图
```

## 开发

```bash
cargo check
cargo test
cargo run -p pulsar-broker
cargo run -p pulsar-agent
```

> 本地低配机器只做 `check`/`test`；`release` 构建、体积门禁、依赖扫描全部在 CI 完成。

## 安全口径

- 强制 WebRTC DTLS-SRTP，协商失败拒连；
- 配对码一次性、短 TTL、高熵；TOFU 指纹核对，本地确认后才接入；
- 能力（剪贴板/文件/音频）按开关逐项授予，默认关闭；
- 详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 路线图

见 [docs/ROADMAP.md](docs/ROADMAP.md)：V0 局域网闭环 → V1 穿透/中继/基础传输 → V2 体验、安全深化、跨平台初步支持。

## 许可证

MIT。
