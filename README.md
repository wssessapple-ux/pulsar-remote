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
├── shared/      # 协议：配对码/指纹/输入事件/会话参数/错误类型
├── broker/      # 信令注册表（配对码临时映射）+ 可执行入口
├── agent/       # 被控端：编排/配置/运行时/模拟源/平台 trait
│   └── platform/ # win / linux / macos 后端占位接口
└── viewer-web/  # 纯静态浏览器主控
docs/            # 架构、路线图、验收清单
```

## 当前进度（V0）

- 协议层：配对码高熵生成、指纹核对、会话/编码协商、错误类型，含单测；
- Broker：配对码临时注册表、TTL 过期清理；
- Agent：采集/编码/输入后端 trait、监听地址两档、模拟采集源、急停与埋点；
- Viewer：H.264 优先协商、iOS/Safari 兼容提示；
- Linux/macOS 后端接口位已预留，真机采集/编码/注入待后续落地。

> WebRTC 会话、信令网络传输与真机平台后端为下一步接入项。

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
