<div align="center">

<img src="ShibaFlip.png" width="128" alt="ShibaFlip 图标">

# ShibaFlip

**在多台电脑之间一键切换屏幕、键盘和鼠标。**<br>
免费、开源、局域网端到端加密 —— **没有硬件也能单独使用。**

[![Build](https://github.com/Wonvy/ShibaFlip/actions/workflows/build.yml/badge.svg)](https://github.com/Wonvy/ShibaFlip/actions/workflows/build.yml)
[![Latest Release](https://img.shields.io/github/v/release/Wonvy/ShibaFlip?color=1a1a1a)](https://github.com/Wonvy/ShibaFlip/releases/latest)
[![License: MIT](https://img.shields.io/github/license/Wonvy/ShibaFlip?color=2563eb)](LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-64748b)

[English](README.md) · **简体中文** · [User Guide (EN)](GUIDE.md) · [新手指南 (中文)](新手指南.md)

</div>

> [!NOTE]
> **版本说明（v0.8.0）：** 请在所有配对电脑上安装**同一版本**。全面支持 **Windows**、**macOS** 与 **Linux（x86_64 X11/Xorg 及无界面 `--host` 后台被控模式）**，内置局域网默认直连、一键 `rdp://` 卡片与在线探测、悬浮条滚轮切换与贴边自动隐藏、系统托盘与开机自启、Windows + macOS 压缩音频同步、断线自动重连、光标形态同步与自定义全局快捷键。

---

## 软件截图

<div align="center">

| 主切换窗口 | 局域网自动发现与 6 位数字配对 |
| :---: | :---: |
| <img src="docs/images/main-window.png" alt="ShibaFlip 主窗口" width="100%"> | <img src="docs/images/pairing-guide.png" alt="ShibaFlip 六位数字配对引导" width="100%"> |
| *带实时屏幕预览的电脑卡片（支持拖拽排序），一键切换目标电脑并实时显示在线状态。* | *两台电脑打开软件后自动发现，点一下设备输入对方屏幕上的 6 位数字即可完成配对，无需手抄长配对码。* |

<br>

| 极简三标签设置面板 | 悬浮条、悬停预览与快捷菜单 |
| :---: | :---: |
| <img src="docs/images/settings-window.png" alt="ShibaFlip 设置窗口" width="100%"> | <img src="docs/images/floating-bar.png" alt="ShibaFlip 悬浮条、悬停预览与快捷菜单" width="100%"> |
| *极简三段导航（**电脑** · **连接** · **通用**）：集中管理电脑/RDP/显示器、配对与公网中继、自定义快捷键、自动隐藏与开机自启。* | *字母悬停中心放大、悬停滚轮切换、8 FPS 实时预览、可选贴边自动隐藏与跨屏拖拽传文件（左）；右键菜单快速调节全屏、声音与多屏（右）。* |

</div>

---

## 核心功能

- **极简 6 位数字局域网配对（SPAKE2）**
  - 两台电脑同时打开软件，进入新手引导（或点击主窗口 **连接电脑**），软件会自动发现同一局域网下的其他设备。
  - 点击列表中的目标电脑，输入对方屏幕上的 **6 位数字** 即可自动完成连接：底层通过 **SPAKE2** 协议安全验证并自动交换高强度长配对码、自动分配不冲突的电脑代号并同步名称。
  - 若局域网限制广播，也支持手动输入 IP 地址配对；设置页同时支持一键复制/粘贴长配对码。
- **端到端加密的局域网优先 + 跨公网远程桌面**
  - **局域网默认本地快速直连**：同一局域网下始终走本地 TCP 0 延迟直连，最高 **60 FPS**，绝不绕路中继。
  - **跨公网远程访问（类 RustDesk 云中继 + `cloudflared` 隧道）**：
    - **Cloudflare Workers 零知识中继（[`relay/`](relay/)）**：三步免费部署到自己的 Cloudflare 账号，在配对电脑的设置页填入同一个中继地址，即可跨公网实时看到设备在线并一键穿透 NAT 远程连接。
    - **内置 `cloudflared` 临时隧道 & 独立远程地址**：可在设置页一键拉起 `cloudflared` 临时隧道（`https://xxx.trycloudflare.com`），或在电脑列表里直接填写固定隧道域名 / Tailscale / DDNS 地址（`https://...`、`wss://...` 或 `host:port`），控制端**无需安装 `cloudflared`** 即可原生直连。
  - 全程采用 **Noise 协议**（`Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s`）端到端加密，每次连接生成临时 Curve25519 密钥保障前向保密，中继与隧道服务器均无法看到任何画面、声音、剪贴板或键鼠明文。
  - 高性能原生截屏（Windows 使用 **DXGI 桌面复制** 并自动回退 GDI；macOS 13+ 使用 **ScreenCaptureKit**），配合 64 px 增量条带差异检测、多核 SIMD JPEG 压缩与静止高清补帧，最高 **60 FPS**，可选分辨率上限（`自动` / `2160` / `1440` / `1080` / `720`）。
  - 聚焦时完整接管键盘（包含 `Alt+Tab`、`Win` / `Command` 等系统按键），支持**远程光标形态同步**、网络抖动**静默自动重连**、远程窗口**顶部极简悬停控制条**（实时帧率、全屏/窗口、声音、切屏、断开）、**防无限嵌套保护**与 `Ctrl+Alt+←/→` 秒切多屏。
  - **一键 `rdp://` 远程桌面卡片**：在任意电脑的远程地址填入 `rdp://[用户名@]主机[:端口]` 即可复用系统凭据免弹窗直连，后台自动做轻量 TCP 在线探测（离线自动标红并被滚轮跳过），支持再次点击一键最小化隐藏。
- **实时压缩音频同步（Windows + macOS）、剪贴板与跨屏拖拽传文件**
  - 同时支持 **Windows（WASAPI）** 与 **macOS（ScreenCaptureKit + CoreAudio）** 系统声音实时转发，内置 **4:1 IMA-ADPCM 实时压缩**（带宽从 192 KB/s 降至约 48 KB/s，自动静音抑制，一键开关声音）。
  - 双向共享**文本、图片截图与文件/文件夹**（单次最高 256 MB，走低优先级加密队列不阻塞键鼠与 60 FPS 画面，并带右下角**实时传输进度条与取消按钮**）。
  - **跨屏拖拽文件**：拖着文件悬停到悬浮条目标电脑字母上会自动切换至对方画面，拖动期间对方光标实时跟随，移到目标文件夹、桌面或聊天窗松手即自动传输并粘贴。
- **无损 DDC/CI 显示器接口切换**
  - 直接通过显示器内置 DDC/CI 控制通道切换 DisplayPort / HDMI / USB-C 输入源，视频线直连显示器，**4K、高刷、HDR、VRR 画质零损耗**。
  - 支持多显示器同步切换，电脑卡片与显示器列均可按实际桌面摆放顺序自由拖拽排序。
- **极简多机同步悬浮条与系统托盘**
  - 始终置顶且不抢焦点的无边框圆角悬浮条（`A | B | C ...`），支持**悬停中心放大**、**悬停滚轮切换**（自动跳过红色离线节点）、可选**贴边自动隐藏**与被控自动隐身（`ContentProtected`）。
  - 原生 **Windows 系统托盘图标与右键菜单**、跨平台一键**开机自启动**（Windows 注册表 / macOS LaunchAgent / Linux XDG）以及**自定义全局快捷键组合**（`Ctrl+Alt` / `Ctrl+Shift` / `Alt+Shift` / `Win+Alt`）。
- **原生跨平台与完整桌面体验**
  - 原生 Rust 编写，提供 **Windows 单文件版** 与 **macOS 通用版**（同时支持 Apple 芯片与 Intel 芯片，macOS 13+）。
  - 内置 **中文 / English** 双语（支持导出 JSON 翻译后导入自定义语言包）、**浅色 / 深色 / 跟随系统** 外观、平滑动效与 **应用内在线更新**。
- **可选的开源硬件切换盒与无线遥控器**
  - **无需硬件即可单独使用软件**。如需物理 USB 键鼠随显示器一起切换，可制作基于 **树莓派 Pico W** 的模块化切换盒（单块接 3 台，磁吸拼接两块最多接 6 台 `A`–`F`）以及基于 **Seeed XIAO ESP32-C3** 的 6 键磁吸蓝牙遥控器。

---

## 平台支持

| 功能 | Windows（Rust 新版） | macOS（Rust 新版，13+） | Linux（Rust 新版，X11/Xorg） |
| :--- | :---: | :---: | :---: |
| 查看并操作其他电脑 | ✓ | ✓ | ✓ *（完整桌面客户端）* |
| 被其他电脑查看和操作 | ✓ | ✓ *（需授权录屏与辅助功能）* | ✓ *（X11/Xorg + `--host` 后台常驻）* |
| 切换显示器接口（DDC/CI） | 未实测 | 未实测 *（Apple 芯片需 `m1ddc`）* | 旧版 Python *（需 `ddcutil`）* |
| 6 位配对、独立窗口模式与公网中继 | ✓ | ✓ | ✓ |
| 联动可选硬件盒子 | 未实测 | 未实测 | 未实测 |

---

## 快速开始

### 1. 下载与安装

前往 [**GitHub Releases**](https://github.com/Wonvy/ShibaFlip/releases/latest) 下载最新版，并在**每台电脑上安装同一版本**：

- **Windows**：直接下载 [**`shibaflip.exe`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip.exe) 双击运行即可，无需安装运行库（已静态链接 C 运行库）。因无数字签名可能提示“未知发布者”；防火墙弹窗时请勾选允许**专用网络**。
- **macOS（macOS 13+，Apple 芯片 / Intel 通用）**：直接下载 [**`ShibaFlip-mac.zip`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/ShibaFlip-mac.zip)，解压后将 **ShibaFlip** 拖入**应用程序**文件夹。
  - 首次打开若被系统拦截：前往 **系统设置 → 隐私与安全性**，点击 **仍要打开**。
  - 询问能否查找本地网络设备时请选择**允许**，否则无法自动发现其他电脑。
  - 如需被其他电脑远程操作，请在隐私设置中打开**屏幕录制**和**辅助功能**权限后重新打开软件。
- **Linux（x86_64，X11/Xorg —— 特别适合 Proxmox / NAS 里的 Debian、Ubuntu 虚拟机）**：下载 [**`shibaflip-linux-x86_64`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip-linux-x86_64) 并赋予执行权限（`chmod +x shibaflip-linux-x86_64`），登录时选 **GNOME on Xorg** / X11 会话，可直接打开界面或一行命令纯后台常驻被控：
  ```bash
  DISPLAY=:0 ./shibaflip-linux-x86_64 --host --code "<你的配对码>" --side C --name Debian
  ```
  从 Windows / Mac 连入 Linux 主机时**默认以清爽窗口模式打开**（随时可按 `Ctrl+Alt+Enter` 或在设置/卡片右键菜单切换全屏）。

### 2. 三十秒连接两台电脑

1. 在两台电脑上都打开 **ShibaFlip**，跟随新手引导进入第二步（或点击主窗口的 **连接电脑**）。
2. 两台电脑会自动发现彼此，在任意一台上点击列表中找到的另一台电脑。
3. 输入对方屏幕上显示的 **6 位数字**，即刻完成配对并自动同步名称与密钥！

> [!WARNING]
> **请只与自己的电脑配对。** 配对后的电脑在开启远程开关的情况下可以互相查看和操作，你可以随时在**设置**中关闭被远程权限。

---

## 快捷键与命令行

| 快捷键 / 命令 | 说明 |
| :--- | :--- |
| `Ctrl + Alt + 1` … `9` | 切换到电脑 `A` … `I`（macOS 为 `Control + Option + 1` … `9`） |
| `Ctrl + Alt + 0` | 显示或隐藏悬浮条（macOS 为 `Control + Option + 0`） |
| `Ctrl + Alt + Enter` | 查看远程画面时切换全屏 / 窗口模式 |
| `Ctrl + Alt + ←` / `→` | 切换对方多屏画面（若对方为单屏而本机多屏，则将远程窗口移到本机另一块屏幕） |
| `shibaflip --switch B` | 通过命令行直接切换到电脑 `B`（适合脚本或系统自定义快捷键） |

---

## 安全与隐私设计

- **纯局域网、无云端**：设备发现、配对与远程流均在本地局域网直连完成（UDP `47653` 负责发现与联动，TCP `47655` 负责加密远程流，配对期间使用 `47656`），无任何外部服务器。
- **SPAKE2 防窃听配对**：6 位数字通过 **SPAKE2（Ed25519）** 协议核对，监听网络也无法离线爆破数字，且连续输错 10 次即自动锁定。
- **广播签名防重放**：局域网 UDP 广播均经 **HMAC-SHA256** 签名，结合一次性 Nonce 与 ±2 分钟时间窗口防重放。
- **前向保密远程加密**：所有画面与键鼠操作均采用 **Noise `NNpsk0`（X25519 + ChaCha20-Poly1305 + BLAKE2s）** 端到端加密。
- **实时操作提醒**：只要有配对设备正在操作本机，悬浮条底部就会持续亮起红色提示线。

> **当前限制：** 暂无法看到或操作锁屏界面与管理员 UAC 弹窗；文件剪贴板共享目前已在 Windows 版实现（声音同步已同时支持 Windows 与 macOS）。

---

## 可选开源硬件（V0.2 设计稿）

仓库同时提供完整的开源硬件设计文件，可供 DIY 制作物理 USB 键鼠切换盒与无线遥控器：

- **模块化切换盒（`hardware/` & `firmware/`）**：基于 **树莓派 Pico W** 的四层 KiCad 电路板。单块接 3 台电脑（USB-C）并共享 2 个 USB-A 键鼠口；两块相同模块磁吸拼接后最多可接 6 台（`A`–`F`）。
- **6 键无线遥控器（`firmware/remote/`）**：基于 **Seeed XIAO ESP32-C3**，低功耗蓝牙直连并支持深睡唤醒，可磁吸在键盘前沿。
- **3D 打印外壳（`case/`）**：提供现成 STL 文件与网页交互式 3D 预览 [`case/output/外壳预览.html`](case/output/外壳预览.html)。

<div align="center">

| 模块电路板 — 正面 | 模块电路板 — 背面 |
| :---: | :---: |
| <img src="hardware/output/模块-电路板-正面.png" alt="ShibaFlip 模块电路板正面" width="100%"> | <img src="hardware/output/模块-电路板-背面.png" alt="ShibaFlip 模块电路板背面" width="100%"> |

</div>

详细的打样叠层（`JLC04161H-7628`）、BOM 物料清单、SMT 贴片方向检查、磁铁极性与打印参数，请参阅 [新手指南](新手指南.md)。

---

## 从源码编译与测试

### 编译 Rust 版（Windows / macOS）

需要 **Rust 1.96 或更新版本**（推荐使用最新 stable）：

```powershell
# Windows (PowerShell)
cd app
$env:RUSTFLAGS = "-C target-feature=+crt-static"   # 静态链接运行库，与官方发布版一致
cargo build --release --locked
# 产物位置：app/target/release/shibaflip.exe
```

```bash
# macOS（构建 Apple Silicon + Intel 通用版 ShibaFlip-mac.zip）
bash app/mac/bundle.sh
```

`app/build.rs` 会自动将根目录的 [`ShibaFlip.ico`](ShibaFlip.ico) 编入 Windows 可执行文件与窗口图标；macOS 打包使用 [`app/mac/icon.icns`](app/mac/icon.icns)。

### 运行测试与单机体验

```powershell
# 运行 Rust 测试
cd app
cargo test --release --locked

# 在单台电脑上模拟“电脑 B”体验局域网远程画面
cargo run --release --example pretend <你的配对码>

# 运行旧版 Python 软件与固件测试（仓库根目录）
python -m unittest discover tests
```

---

## 目录结构

| 目录 | 内容说明 |
| :--- | :--- |
| [`app/`](app/) | 新版原生客户端（Rust，Windows & macOS），含配对引导、在线更新、多语言与 Mac 打包脚本 |
| [`relay/`](relay/) | 可选的自托管 Cloudflare Workers + Durable Objects 零知识云中继（跨公网远程穿透） |
| [`software/`](software/) | 旧版 Python 跨平台客户端（保留给 Linux） |
| [`firmware/`](firmware/) | 树莓派 Pico W 切换盒与 XIAO ESP32-C3 遥控器固件（MicroPython） |
| [`hardware/`](hardware/) | KiCad 原理图、四层 PCB、Gerber 打样文件、BOM 与贴片坐标 |
| [`case/`](case/) | 3D 打印外壳脚本、STL 模型与交互式 WebGL 预览 |
| [`tests/`](tests/) | 旧版 Python 软件与固件单元测试 |
| [`docs/images/`](docs/images/) | 文档使用的软件截图资源 |

---

## 许可证

本项目基于 [MIT 许可证](LICENSE) 开源。
