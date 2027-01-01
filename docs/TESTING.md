# 真机回环冒烟测试（V0 构建）

> 面向单台 Windows 机器的同机回环自测。这版验证配对/信令链路与 WebRTC 轨道；Windows 非 mock 路径已接 GDI 采集 + SendInput 注入 + OpenH264 软编（H.264），Linux 为 X11 采集 + uinput + OpenH264，均待真机/虚机回归。

## 这版能测什么 / 不能测什么

**能测**
- Broker 启动与监听；
- Agent 接入 Broker、配对请求 → 批准链路；
- 浏览器主控页打开、配对码填写、两端指纹与会话协商参数显示；
- 信令错误、挂断（Bye）链路。

**不能测（尚未接入，属预期）**
- 远端真实画面：Windows GDI BitBlt 采集、Linux X11 采集已代码落地，两端非 mock 都接 OpenH264 软编 H.264；真机/虚机是否出浏览器可解画面待回归；macOS 采集/编码后端仍为占位；
- 键鼠真实注入：Linux uinput、Windows SendInput 后端已落地，真机注入效果待回归；macOS 注入后端占位；
- 局域网跨设备、NAT 穿透与中继兜底（STUN 已配默认值，TURN 中继未接入）。

> Windows 当前为 GDI BitBlt 单主屏幕采集；DXGI Desktop Duplication（低延迟/多屏/硬件加速）留待后续。UAC 提权桌面、锁屏界面 GDI 抓不到，属预期边界。

## 产物准备（CI Actions 下载）

- `pulsar-agent-windows`：Windows Agent 可执行文件；
- `pulsar-agent-linux`：Linux Agent 可执行文件，虚机直接跑、免装 Rust 工具链；
- `pulsar-broker-windows`：Windows Broker 可执行文件；
- `pulsar-broker-linux`：Linux Broker 可执行文件（CI 交叉对照）；
- 主控静态页（HTML/JS/CSS）已编译期嵌入 Broker，不需要单独下载前端文件。

## 本机 GUI（默认启动）

Agent 默认带本机图形界面（egui/eframe），不再需要敲命令行起被控端：

1. 直接运行 `pulsar-agent.exe`（Linux 下运行 `pulsar-agent`，需图形会话）。
2. 面板内：
   - **Broker 地址**：默认 `ws://127.0.0.1:8080`，回环自测一般不用改；
   - **进程内一键启动 Broker**：勾选后 Agent 自己在本进程拉起信令 Broker，**不用再单独跑 `pulsar-broker.exe`**；跨设备接入时可取消勾选、改用外部 Broker；
   - **模拟采集源（mock）**：默认开，不采真屏；接真实本机后端时取消勾选（等价 `PULSAR_MOCK=0`）。
3. 点「启动被控端」，面板显示状态、指纹、会话参数；配对码以大字显示，点「复制」填进浏览器主控页。
4. 「停止」手动结束当前会话；后台日志在面板底部滚动区。

> 命令行回归：传 `--headless` 走原无头模式，配置仍由环境变量（见下表）读取；GUI 图形后端不可用时也会自动回退无头模式。

## 同机回环步骤（Win10）

1. **起 Broker**

   直接运行 `pulsar-broker.exe`，默认监听 `127.0.0.1:8080`；日志会打印主控页地址 `http://127.0.0.1:8080/`。

   - 改监听地址：`set PULSAR_BROKER_BIND=0.0.0.0:8080`（只有局域网接入才需要放开）；
   - 日志级别：`set PULSAR_LOG=debug`（可选 `error/warn/info/debug/trace`）。

2. **起 Agent**

   ```bat
   set PULSAR_BROKER_URL=ws://127.0.0.1:8080
   set PULSAR_CODE=
   pulsar-agent.exe
   ```

   - `PULSAR_CODE` 留空则自动生成 12 位配对码；
   - 启动日志里 `code=` 字段是完整配对码（填进浏览器用），`masked=` 是掩码展示；
   - 日志级别同样用 `PULSAR_LOG` 控制。

3. **打开主控页**

   浏览器访问 `http://127.0.0.1:8080/`（Broker 嵌入页），Broker 地址会按当前页面自动填同源；填入配对码，点「连接」。

4. **预期现象**

   - Agent 日志：收到 Viewer 配对请求，回批准报文；
   - 主控页：显示 Agent 指纹 `agent-local`、会话参数（1280×720 · 60fps · H264），状态先显示「已批准接入；媒体通道待接入，远端画面暂不可用」；轨道到达后状态切换为「已收到远端画面」；
   - 远端画面区若是本地占位预览（棋盘格 + 时间戳）或黑帧，**属预期**：当前 mock 后端喂占位码流、不是合法帧，不是画面采集故障。

## Linux 虚拟机冒烟（采集/注入后端）

Linux 后端（X11 截屏 + uinput 注入）已在代码层接通，可用 Linux 虚机单独验证：

- **会话**：必须是 X11 会话（Wayland 下 X 抓取拿不到桌面，后端会直接报错）；桌面环境需有 `libX11.so.6`。
- **权限**：uinput 需要可写 `/dev/uinput`，用 root 运行，或把用户加入 `input` 组。
- **起 Agent（优先用 CI 产物，免装 Rust）**：下载 `pulsar-agent-linux` 后赋执行权限再跑；默认 `PULSAR_MOCK=1` 走模拟源，`PULSAR_MOCK=0` 接入本机真实采集/注入后端。
  ```bash
  chmod +x pulsar-agent
  PULSAR_BROKER_URL=ws://<broker>:8080 PULSAR_MOCK=0 ./pulsar-agent
  ```
  备选：虚机里装了 Rust 工具链时，也可 `PULSAR_BROKER_URL=ws://<broker>:8080 PULSAR_MOCK=0 cargo run -p pulsar-agent`。
- **本版边界**：`PULSAR_MOCK=0` 时 X11 采集帧经 OpenH264 软编（H.264）写轨道，Chrome/Edge 理论上可解码；软编码流是否出真实画面仍待虚机真机确认。这一步同时验证 Agent 能在 X11 下打开显示、uinput 设备创建成功、键鼠事件不报错；注入效果可在虚机桌面观察光标移动/按键响应。

## 环境变量速查

| 变量 | 作用 | 默认 |
|---|---|---|
| `PULSAR_BROKER_BIND` | Broker 监听地址（含端口） | `127.0.0.1:8080` |
| `PULSAR_BROKER_URL` | Agent 连接 Broker 的 ws 地址 | `ws://127.0.0.1:8080` |
| `PULSAR_CODE` | 配对码；留空自动生成 | 自动 12 位 |
| `PULSAR_LOG` | 日志级别 `error/warn/info/debug/trace` | `info` |
| `PULSAR_STUN` | STUN/TURN URL 列表，逗号分隔；留空表示仅 host 候选 | 两条 Google 公开 STUN |
| `PULSAR_MOCK` | `0/false` 关闭模拟源、接真实本机后端；其他值保持 mock | `1` |

## 测完回报清单

回传以下内容便于定位：

- Broker / Agent 控制台完整日志（配对码可只留掩码）；
- 主控页状态行、指纹、会话参数截图；
- 浏览器 Console 报错（F12 → Console）；
- 卡在哪一步、现象（连不上 / 配对被拒 / 页面打不开 / 静态资源 404 等）。

## 已知边界

- 指纹是临时桩 `agent-local` / `viewer-local`，TOFU 长期身份密钥与指纹生成在安全切片落地；
- 真实媒体链路：Windows GDI 采集 / SendInput 注入、Linux X11 采集 / uinput 注入与两端 OpenH264 软编已在代码层接通，真机/虚机出真实画面与注入效果待回归；macOS 后端仍占位；mock 源仍喂占位码流，看不到真实画面属预期，不归因到采集链路；
- iOS/Safari 这版只观察连接流程；解码互通要等媒体通道接入后再验，不通先记浏览器兼容问题，换桌面浏览器对照。
