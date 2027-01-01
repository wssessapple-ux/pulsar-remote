# Pulsar

> 免账号、可自建、低配友好的远程桌面（Source-Available，非 OSI 开源）：Rust 被控端 + 浏览器主控，默认 WebRTC 直连，默认 60fps（90fps 可选）。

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
│   └── platform/ # win / linux / macos 后端（win/linux 采集/注入已落地，macos 占位）
└── viewer-web/  # 纯静态浏览器主控
docs/            # 架构、路线图、验收清单
```

## 当前进度（V1 起步，V0 真机回归待验）

- 协议层：配对码高熵生成、指纹核对、会话/编码协商、信令报文（配对/Offer/Answer/ICE/Bye/Error）与长度校验，含单测；
- Broker：配对码临时注册表、TTL 过期清理；WebSocket 信令房间双槽位双向转发，含回环集成测试；主控静态页编译期嵌入，浏览器直接打开 Broker 地址即可接入；
- Agent：Broker 信令客户端、配对会话编排（收到请求回批准）、采集/编码/输入后端 trait、监听地址两档、模拟采集源、急停与埋点；本机 egui/eframe 图形面板（状态/指纹/会话参数/配对码复制/尾部日志，可进程内一键拉起 Broker、启停会话），`--headless` 保留原命令行模式；DataChannel 键鼠事件接收链路（解析/校验/注入计数，含单测）；WebRTC PeerConnection 封装、「采集 → 编码 → 写轨道」后台链路与 STUN 配置；编码选型按 H.264 优先 / VP8 兜底；Linux 采集（X11 `XGetImage`）与注入（uinput 虚拟键鼠）、Windows 采集（GDI `BitBlt` 单主屏幕）与注入（SendInput 合成键鼠）后端已落地，两端非 mock 编码都接 OpenH264 软编（H.264，单线程、目标码率/帧率取自会话配置）；
- Viewer：浏览器页面骨架（Broker 接入、配对流程、RTCPeerConnection、ICE 交换、本地占位预览）、`ontrack` 远端轨道原生解码链路、解码能力探测、协商编码回显、轨道生命周期与缓冲/错误状态反馈、输入通道 DataChannel 回传键鼠事件、H.264 优先协商、默认 STUN 对齐、iOS/Safari 兼容提示；
- Windows 采集（GDI BitBlt 单主屏幕）/注入（SendInput）、Linux 采集（X11）/注入（uinput）已代码落地，两端非 mock 都接 OpenH264 软编 H.264；真实画面与键鼠待真机/虚机回归，macOS 后端仍为 trait 占位。

> 待接入：macOS 采集/编码/注入后端（CGDisplayStream / VideoToolbox / CGEvent）；Windows 采集后续升级 DXGI Desktop Duplication（低延迟/多屏/硬件加速）；mock 采集源仍喂占位码流，非 mock 路径走 OpenH264 产出合法 H.264；浏览器接收链路已就绪，待合法码流进入后出真实画面。

## 开发

```bash
# 信令/编译/测试（低配机器只跑 check/test，release 构建与体积门禁在 CI）
cargo check
cargo test

# 起 Broker（默认 127.0.0.1:8080，可用 PULSAR_BROKER_BIND 覆盖）
cargo run -p pulsar-broker

# 主控页：浏览器打开 http://127.0.0.1:8080/（静态页已嵌入 Broker，无需另起静态服务）

# 起 Agent（默认弹本机 GUI；环境变量：PULSAR_BROKER_URL、PULSAR_CODE、PULSAR_LOG、PULSAR_STUN、PULSAR_MOCK）
cargo run -p pulsar-agent
# 无头命令行模式（无界面环境/脚本化）：
PULSAR_BROKER_URL=ws://127.0.0.1:8080 PULSAR_CODE=XXXX cargo run -p pulsar-agent -- --headless
# 接真实本机后端（Linux 需 X11 会话 + 可写 /dev/uinput）：PULSAR_MOCK=0
```

> 真机回环冒烟步骤与回报清单见 [docs/TESTING.md](docs/TESTING.md)。
> 本地低配机器只做 `check`/`test`；`release` 构建、体积门禁、依赖扫描全部在 CI 完成。

## 安全口径

- 强制 WebRTC DTLS-SRTP，协商失败拒连；
- 配对码一次性、短 TTL、高熵；TOFU 指纹核对，本地确认后才接入；
- 能力（剪贴板/文件/音频）按开关逐项授予，默认关闭；
- 详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 路线图

见 [docs/ROADMAP.md](docs/ROADMAP.md)：V0 局域网闭环 → V1 穿透/中继/基础传输 → V2 体验、安全深化、跨平台初步支持。

## 贡献

提交 PR 前先读 [CONTRIBUTING.md](CONTRIBUTING.md)：贡献内容按 MITNC-1.1 同等条款授权；Excluded Party 不得贡献；职务发明需确认雇主授权。

## 许可证

**MITNC-1.1（MIT + No Capture License）**，完整条款见 [LICENSE](LICENSE)。

- 对除「Excluded Party」之外的所有人，沿用 MIT 式宽松权利：可免费使用、复制、修改、合并、发布、分发、再许可，**也可以商用售卖**。
- 被排除方：满足第 2(a) 节条件（对公众模型做不对称研究限制、或对前沿能力做 VIP 式准入封锁）的 AI 实验室及其受控集团、相关人员与运行中的爬虫/模型/产品/训练评测管线，被明确剥夺一切权利，不得抓取、训练、后训练、蒸馏、评测、生成合成数据或衍生使用。
- 再分发必须随附本许可证全文、版权声明与 SPDX 标识（`LicenseRef-MITNC-1.1`）；衍生作品与派生数据集/权重继续受本许可证约束。
- 独立非被排除的使用者，仍可把本作品拿去自己选用的第三方 AI 服务做会话级推理，条款不限制工具选择。

> MITNC 属于 **source-available（源码公开）**，不是 OSI 认可的开源许可证（OSD §5 禁止针对特定个人/组织的限制）；GitHub 会将其显示为 Other / 自定义许可。上游 MIT、Apache-2.0、BSD 等第三方依赖的原有声明不受本许可证影响。
