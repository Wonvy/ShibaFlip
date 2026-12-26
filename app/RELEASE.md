**新功能**

- **原生支持 `rdp://` 远程桌面一键直连（无需配对码、免系统弹窗）**：
  - 在设置页任意电脑的「远程地址」中填入 `rdp://localhost:3393` 或 `rdp://用户名@主机:端口`（例如 `rdp://wavae@localhost:3393`），无需在目标机器安装 ShibaFlip，主窗口自动显示紫色 **`RDP`** 卡片；点击卡片或悬浮条即可自动复用 Windows 凭据管理器中已保存的密码，跳过“远程桌面连接”弹窗直接进入桌面，并遵循该电脑的窗口/全屏设置。
- **全新原生 Linux 支持（x86_64，X11/Xorg）**：
  - 支持直接把 NAS / Proxmox VE 里的 Debian、Ubuntu 等 Linux 虚拟机加入 ShibaFlip（`XShm` 共享内存高速截屏 + `XTest` 键鼠注入 + `XRandR` 多屏识别，零依赖单文件 [`shibaflip-linux-x86_64`](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip-linux-x86_64)）。
  - 新增 **无界面后台被控模式（`--host`）**：一行命令即可在 Linux 虚拟机后台常驻并自动加入局域网或 Cloudflare 中继，无需打开 Linux 端界面：`DISPLAY=:0 ./shibaflip-linux-x86_64 --host --code "你的配对码" --side C --name Debian`（直接运行 `./shibaflip-linux-x86_64` 也可打开完整桌面客户端）。
- **按电脑独立设置「窗口模式」**：
  - 针对分辨率较低的 Linux/NAS 虚拟机，连入 Linux 主机时**默认以清爽可缩放窗口打开**（不再强制撑满超宽屏），随时可按 `Ctrl+Alt+Enter` 或右键悬浮条切换全屏。
  - 在**主窗口卡片右键菜单**与**设置页电脑列表**中，均可为每台电脑独立勾选/取消「窗口模式」。
- **极简悬浮条 & Mac 修复（延续 v0.6.1~v0.6.3）**：
  - 彻底移除悬浮条背后多余外框与 Windows 11 标题栏红块残留，保留紧凑圆角胶囊与格内中心放大悬停动效。
  - 修复 Mac 全屏远程 Windows 时悬浮条不可见的问题（层级提升至 101 并自动避开顶部菜单栏与刘海）。
  - 主窗口缩略图卡片支持右键菜单（连接、断开连接、窗口模式、设置、删除、断开配对），设置页支持删除至仅剩本机。

<!-- English -->

**New**

- **One-Click `rdp://` Remote Desktop Cards (No Pairing Code Needed)**:
  - Enter `rdp://localhost:3393` or `rdp://user@host:port` in any computer's **Remote address** field—no ShibaFlip installation required on the target machine. Displays a purple **RDP** card in the Main Window and launches directly (reusing Windows Credential Manager saved credentials with no setup popup), honoring per-PC Windowed/Fullscreen mode.
- **Native Linux Support (x86_64, X11/Xorg)**:
  - Add Linux desktops and Proxmox/NAS VMs (Debian, Ubuntu, etc.) straight into your ShibaFlip switcher using `XShm` shared-memory capture, `XTest` input injection, and `XRandR` display detection—distributed as a standalone binary (`shibaflip-linux-x86_64`).
  - **Headless Background Host Mode (`--host`)**: Pair and run silently in the background on a Linux VM with one command—`DISPLAY=:0 ./shibaflip-linux-x86_64 --host --code "<PAIR_CODE>" --side C --name Debian`—or run without flags for the full Linux GUI client.
- **Per-Computer Windowed Mode**:
  - Remote connections to Linux hosts **automatically open in a clean, resizable window** instead of stretching across ultrawide monitors (toggle fullscreen anytime with `Ctrl+Alt+Enter`).
  - Toggle **Windowed mode** independently for any computer via the **Main Window card right-click menu** or the **Win** checkbox in **Settings**.
- **Minimalist Floating Bar, macOS Fixes & Card Management**:
  - Removed the floating bar's outer transparent frame and Windows 11 caption/close-button artifact for a crisp, compact rounded pill with smooth center-expanding hover feedback.
  - Raised the macOS floating bar above fullscreen spaces (`level = 101`) with automatic menu-bar/notch inset avoidance.
  - Added card right-click menus (**Connect**, **Disconnect**, **Windowed mode**, **Settings**, **Remove**, **Unpair**) and fixed per-PC deletion in Settings.
