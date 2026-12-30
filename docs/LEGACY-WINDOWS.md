# 老旧 Windows 兼容性核查记录

> 目标：在不牺牲现代平台体验的前提下，评估 Agent 能否继续跑在仍在服役的
> Windows 7 / 8 / 8.1（含 64 位与可能的 32 位老机器）上。本文件记录工具链约束、
> 本地可完成的静态盘点、CI 编译核查方式，以及尚未验证的运行期风险。

## 一、工具链约束（先于任何代码决策）

- Rust 1.78 起，默认 `x86_64-pc-windows-msvc` / `i686-pc-windows-msvc` 基线为
  **Windows 10**；Win7/8/8.1 被移到独立的低等级目标
  `x86_64-win7-windows-msvc` / `i686-win7-windows-msvc`（及 `-gnu` 版）。
- 这些目标**不提供预编译 std**，`rustup target add` 会报
  no prebuilt artifacts available；编译必须在 **nightly** 工具链上用
  `-Z build-std` 从 `rust-src` 现场构建 std，且在装有 MSVC C++ 工具链与 Windows SDK
  的 Windows 主机上完成（交叉编译另需 MSVC 兼容链接器与 SDK 导入库）。
- 本仓库工作区 `rust-version = 1.80`，默认产物目标是 Win10+；要支持老系统属于
  单独的目标线，不能靠 `#[cfg]` 条件编译顺带实现。

## 二、本地静态盘点（aarch64 Linux 环境，未做目标编译）

### 密码/TLS 链路

| crate | 版本 | 角色 | 老系统关注点 |
|---|---|---|---|
| `ring` | 0.17.14 | DTLS 密码库，依赖树中**唯一**参与 C 编译的密码提供者 | 经 `winapi 0.3.9` 绑 Windows；C 源自 BoringSSL，目标只判架构不判 OS 版本；需在 win7 目标编译核查中确认其 C/汇编在 MSVC 下通过 |
| `rustls` | 0.23.49 | TLS 校验，纯 Rust | 密码提供者为 ring，**未引入 aws-lc-rs / openssl** |
| `rustls-webpki` | 0.103.17 | 证书链校验，纯 Rust | 同上 |
| `rustls-pki-types` | 1.16.0 | PKI 类型，纯 Rust | 无原生绑定 |

### 运行时 / 套接字 / 系统绑定

| crate | 版本 | 角色 | 老系统关注点 |
|---|---|---|---|
| `mio` | 1.2.6 | 异步事件轮询 | 经 `windows-sys` 调系统 API；需确认未引入 Win10+ 专有 API |
| `socket2` | 0.6.7 | 套接字封装 | 同上 |
| `windows-sys` | 0.52.0 / 0.61.2 | Windows API 绑定（头文件生成） | 两版本并存；实际调用的 API 面由 mio/socket2 特性决定，待目标编译核查 |
| `windows-link` | 0.2.1 / 0.101.0 | 延迟链接绑定 | 同上 |
| `winapi` | 0.3.9（+ i686/x86_64 gnu 导入库 0.4.0） | ring 侧旧版绑定 | 老版绑定，历史上对低版本 Windows 兼容面较宽 |
| `getrandom` | 0.2.17 / 0.4.4 | 随机数源 | 走系统 RNG，需在目标上确认无新 API 依赖 |
| `libc` / `cc` | 0.2.192 / 1.16.0 | 基础 C 库与构建脚本 | 无 OS 版本风险 |

### 业务源码现状

- `crates/agent/src/` 内**没有直接的 Windows FFI 调用**（无 extern system、
  无直接 `winapi`/`windows-sys` 引用）；采集、编码、输入注入都挂在
  `platform` trait 桩上，Windows 后端当前为占位实现。
- 我们自己的代码目前不构成 Win7 兼容障碍；风险集中在**依赖树**能否在 win7 目标编过、
  以及运行期 DTLS 握手是否成立。

## 三、CI 编译核查

`.github/workflows/ci.yml` 中 `check-agent-win7` job：

- 宿主：`windows-latest`（自带 MSVC 工具链与 SDK）；
- 工具链：`nightly` + `rust-src` 组件；
- 命令：`cargo +nightly check -Z build-std --target x86_64-win7-windows-msvc -p pulsar-agent`；
- 首轮为**观察期**，`continue-on-error: true` 放行；CI 转绿后去掉该行，把它升级为门禁。

说明：`cargo check` 不做链接，因此该 job 主要验证依赖树在 win7 目标上的**编译可行性**；
ring 的 C 编译、windows-sys 绑定生成都在该步骤内完成。

## 四、编译通过 ≠ 可运行：尚未验证项

1. **std 现场构建**：win7 目标 `build-std` 在 CI 上能否一次编过（首轮观察）；
2. **ring C/汇编**：在 win7 目标 MSVC 工具链下编译与链接行为；
3. **运行期握手**：DTLS-SRTP / WebRTC ICE 在真实老系统上能否完成协商（编译过不代表握手成）；
4. **真机/VM 回归**：Win7/8/8.1 实际启动、出网、接入 Broker；当前环境无老系统机器；
5. **32 位目标**：`i686-win7-windows-msvc` 暂未纳入核查；
6. **采集与编码兜底**：Win7 无 DXGI Desktop Duplication，需 GDI BitBlt 截屏兜底；
   H.264 MFT 可能不全，需软编兜底。这些后端实现属于后续切片，当前未开工。

## 五、后续步骤

1. 等 `check-agent-win7` 首轮结果：若 ring / 套接字链路编译失败，按报错降级
   （锁定兼容版本、评估 `-gnu` 目标、裁剪高版本绑定）；
2. 编译转绿后，补一台 Win7/8 虚拟机或老机器做真机冒烟（启动、握手、画面/注入链路）；
3. 真机验证通过后，再评估 32 位目标与 Win7 采集/编码后端的落地排序；
4. 未取得真机证据前，对外口径只说探索老旧 Windows 兼容，不宣称已支持。
