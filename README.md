<div align="center">

<img src="ShibaFlip.png" width="128" alt="ShibaFlip Logo">

# ShibaFlip

**Switch screens, keyboards, and mice across multiple computers in a single click.**<br>
Free, open-source, end-to-end encrypted — **works with or without hardware.**

[![Build](https://github.com/Wonvy/ShibaFlip/actions/workflows/build.yml/badge.svg)](https://github.com/Wonvy/ShibaFlip/actions/workflows/build.yml)
[![Latest Release](https://img.shields.io/github/v/release/Wonvy/ShibaFlip?color=1a1a1a)](https://github.com/Wonvy/ShibaFlip/releases/latest)
[![License: MIT](https://img.shields.io/github/license/Wonvy/ShibaFlip?color=2563eb)](LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-64748b)

**English** · [简体中文](README.zh-CN.md) · [User Guide (EN)](GUIDE.md) · [新手指南 (中文)](新手指南.md)

</div>

> [!NOTE]
> **Active Development (v0.8.0):** Install the **same version** on all paired computers. Supports **Windows**, **macOS**, and **Linux (x86_64 X11/Xorg + headless `--host` mode)** with LAN-first switching, one-click `rdp://` cards with live TCP health checks, hover scroll-wheel bar switching, edge auto-hide, system tray & autostart, IMA-ADPCM audio sync (Windows + macOS), auto-reconnect, cursor shape sync, and customizable global shortcuts.

---

## Screenshots

<div align="center">

| Main Switcher Window | 6-Digit LAN Discovery & Pairing |
| :---: | :---: |
| <img src="docs/images/main-window.png" alt="ShibaFlip Main Window" width="100%"> | <img src="docs/images/pairing-guide.png" alt="ShibaFlip 6-Digit LAN Pairing Wizard" width="100%"> |
| *Drag-to-reorder computer cards with live screen previews, one-click switching, and real-time online indicators.* | *Automatic LAN discovery: click a nearby computer and enter its 6-digit number—no long codes to copy.* |

<br>

| Minimalist 3-Tab Settings | Floating Bar, Live Preview & Quick Menu |
| :---: | :---: |
| <img src="docs/images/settings-window.png" alt="ShibaFlip Settings Window" width="100%"> | <img src="docs/images/floating-bar.png" alt="ShibaFlip Floating Bar, Hover Preview, and Context Menu" width="100%"> |
| *Clean segmented Settings (**Computers** · **Connection** · **General**) for DDC/CI inputs, `rdp://` hosts, Relay/tunnel, shortcuts, auto-hide, and launch-at-startup.* | *Center-zoom hover badges, scroll-wheel switching, 8 FPS preview, optional edge auto-hide, and drag-to-switch file drop (left), plus right-click quick controls (right).* |

</div>

---

## Key Features

- **Zero-Friction 6-Digit LAN Pairing (SPAKE2)**
  - Open ShibaFlip on both computers—nearby machines appear automatically in the built-in pairing wizard.
  - Click a discovered computer and type the **6-digit number** shown on its screen. Underneath, ShibaFlip runs **SPAKE2** password-authenticated key exchange to automatically exchange a high-entropy pairing key, assign non-conflicting computer IDs, and sync names.
  - Supports manual IP entry when UDP discovery is blocked by network rules, plus copy/paste for the full pairing code in Settings.
- **End-to-End Encrypted LAN-First & Cross-Internet Remote Desktop**
  - **LAN-First by Default**: Computers on the same network always connect directly over local LAN TCP with zero relay overhead and 60 FPS responsiveness.
  - **Cross-Internet Remote Access (RustDesk-Style Relay + `cloudflared` Tunnel)**:
    - **Cloudflare Workers Relay ([`relay/`](relay/))**: Deploy your own free zero-knowledge relay in 3 commands (`npm run deploy`). Paste the Relay URL into Settings on your paired PCs to see remote online status and connect across any NAT/firewall over TLS port 443.
    - **Built-In `cloudflared` Quick Tunnel & Direct Endpoints**: Start a `cloudflared` quick tunnel (`https://xxx.trycloudflare.com`) directly in Settings, or paste a Cloudflare Named Tunnel / Tailscale / DDNS address (`https://...`, `wss://...`, or `host:port`)—**no `cloudflared` needed on the viewing PC**.
  - Secured everywhere with the **Noise Protocol** (`Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s`) with ephemeral Curve25519 keys for forward secrecy—neither relays nor tunnels ever see plaintext screen, audio, clipboard, or input data.
  - High-speed native capture (**DXGI Desktop Duplication** with GDI fallback on Windows; **ScreenCaptureKit** on macOS 13+), 64 px horizontal delta band diffing, multi-core SIMD JPEG compression, progressive clarity refinement, up to **60 FPS**, and selectable resolution caps (`Auto`, `2160p`, `1440p`, `1080p`, `720p`).
  - Full keyboard capture when focused (including `Alt+Tab` and `Win`/`Command` keys), **remote cursor shape sync**, **silent auto-reconnect** on transient network drops, a **top-hover floating control pill** (FPS, fullscreen/windowed, audio, display switch, disconnect), **anti-nesting protection** (`WDA_EXCLUDEFROMCAPTURE` + mutual-loop auto-close), and instant multi-monitor switching (`Ctrl+Alt+←/→`).
  - **One-Click `rdp://` Remote Desktop Cards**: Paste `rdp://[user@]host[:port]` into any PC's remote address to launch native RDP (reusing Windows Credential Manager credentials without popups), with automatic live TCP online/offline probing and click-to-minimize hiding.
- **Compressed Audio Sync (Windows + macOS), Clipboard & Cross-Screen Drag-and-Drop**
  - Real-time system audio forwarding on **Windows (WASAPI)** and **macOS (ScreenCaptureKit + CoreAudio)** with **4:1 IMA-ADPCM compression** (~48 KB/s instead of 192 KB/s, silence suppression, and one-click mute toggle).
  - Seamless bidirectional clipboard sharing for **text, images/screenshots, and files or folders** (up to 256 MB, streamed over a low-priority encrypted queue with a live **progress bar & Cancel button**).
  - **Cross-screen drag-and-drop via the floating bar**: drag files over any PC badge on the floating bar to automatically switch to its screen, aim at a destination folder, desktop, or chat window while the remote cursor tracks live underneath, and release to copy and paste right where you drop.
- **Lossless DDC/CI Monitor Input Switching**
  - Commands monitors directly over DDC/CI to switch DisplayPort, HDMI, and USB-C inputs—no video passthrough box required, so **4K, high refresh rates, HDR, and VRR are completely untouched**.
  - Drag monitor columns and computer cards to match your physical desk layout.
- **Ultra-Compact Synchronized Floating Bar & System Tray**
  - Always-on-top, non-activating pill (`A | B | C ...`) with **center-zoom hover**, **hover scroll-wheel switching** (auto-skipping offline red nodes), optional **edge auto-hide**, and automatic `ContentProtected` hiding from remote captures.
  - Native **Windows system tray icon & menu** plus one-click **Launch at startup** (Windows Registry, macOS LaunchAgent, Linux XDG autostart) and **customizable global shortcut chords** (`Ctrl+Alt`, `Ctrl+Shift`, `Alt+Shift`, `Win+Alt` / `⌘⌥`).
- **Polished Cross-Platform Experience**
  - Native **Windows** and **macOS Universal** (Apple Silicon + Intel, macOS 13+) Rust binaries.
  - Built-in **English & Chinese** UI with JSON export/import for community translations, **Light / Dark / System** themes, smooth animations, and **in-app online updates** with release notes.
- **Optional Open-Source Hardware KVM Box & BLE Remote**
  - **No hardware required** to use ShibaFlip. For physical USB keyboard/mouse switching, build the open-source **Raspberry Pi Pico W** KVM module (3 PCs per module; magnetically snap two together for 6 PCs `A`–`F`) and the **Seeed XIAO ESP32-C3** 6-key magnetic Bluetooth remote.

---

## Platform Support

| Capability | Windows (Rust App) | macOS (Rust App, 13+) | Linux (Rust App, X11/Xorg) |
| :--- | :---: | :---: | :---: |
| View & control remote PCs | ✓ | ✓ | ✓ *(GUI)* |
| Be viewed & controlled remotely | ✓ | ✓ *(requires permissions)* | ✓ *(X11/Xorg + `--host` daemon)* |
| DDC/CI monitor input switching | Untested | Untested *(Apple Silicon via `m1ddc`)* | Legacy Python *(via `ddcutil`)* |
| 6-digit pairing, themes, windowed mode & relay | ✓ | ✓ | ✓ |
| Optional ShibaFlip hardware box | Untested | Untested | Untested |

---

## Quick Start

### 1. Download & Install

Download from [**GitHub Releases**](https://github.com/Wonvy/ShibaFlip/releases/latest) and install the **same version** on every computer:

- **Windows**: Download [**`shibaflip.exe`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip.exe) and double-click to run—single standalone binary with statically linked CRT, zero dependencies. Because it is unsigned, Windows may warn about an *"Unknown publisher"*; when Windows Firewall prompts, allow **Private networks**.
- **macOS (13+, Apple Silicon & Intel)**: Download [**`ShibaFlip-mac.zip`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/ShibaFlip-mac.zip), unzip, and drag **ShibaFlip** into **Applications**.
  - On first launch (unsigned app): open **System Settings → Privacy & Security** and click **Open Anyway**.
  - Allow **Local Network** access when prompted so computers can discover each other.
  - To let other computers control your Mac, enable **Screen Recording** and **Accessibility** for ShibaFlip, then reopen the app.
- **Linux (x86_64, X11/Xorg — ideal for Proxmox / NAS VMs)**: Download [**`shibaflip-linux-x86_64`**](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip-linux-x86_64), make it executable (`chmod +x shibaflip-linux-x86_64`), and either launch the full GUI or run headless in the background with your pairing code (log into **GNOME on Xorg** / X11 session):
  ```bash
  DISPLAY=:0 ./shibaflip-linux-x86_64 --host --code "<YOUR_PAIR_CODE>" --side C --name Debian
  ```
  Remote connections to Linux machines automatically open in **Windowed mode** (toggle fullscreen anytime with `Ctrl+Alt+Enter` or per-PC in Settings / card right-click menu).

### 2. Pair Two Computers (30 Seconds)

1. Open **ShibaFlip** on both computers and follow the built-in **Guide** to step 2 (or click **Connect a computer** in the main window).
2. On either computer, click the other machine as soon as it appears in the list.
3. Type the **6-digit number** displayed on the other computer's screen—done! Both machines automatically exchange encrypted keys and sync names.

> [!WARNING]
> **Only pair with your own computers.** Paired machines can view and control each other whenever remote access is enabled. You can toggle remote access off at any time in **Settings**.

---

## Shortcuts & CLI

| Shortcut / Command | Action |
| :--- | :--- |
| `Ctrl + Alt + 1` … `9` | Switch to computer `A` … `I` (`Control + Option + 1` … `9` on macOS) |
| `Ctrl + Alt + 0` | Show or hide the floating bar (`Control + Option + 0` on macOS) |
| `Ctrl + Alt + Enter` | Toggle fullscreen while viewing a remote desktop |
| `Ctrl + Alt + ←` / `→` | Switch remote display (or move single-screen remote view to your next local monitor) |
| `shibaflip --switch B` | Switch directly to computer `B` from a terminal or custom OS hotkey |

---

## Security & Privacy

- **Local-Only, Zero Cloud**: All discovery, pairing, and remote streaming stay strictly on your LAN (UDP `47653` for discovery/sync, TCP `47655` for encrypted remote streams, TCP/UDP `47656` during active pairing).
- **SPAKE2 Pairing Protection**: The 6-digit pairing code is verified with **SPAKE2 (Ed25519)**—eavesdroppers cannot derive the digits offline, and pairing locks out after 10 wrong attempts.
- **Authenticated Discovery**: Every LAN broadcast is signed with **HMAC-SHA256** + per-message nonces + a ±2-minute clock window.
- **Forward-Secret Streaming**: All video frames and input events are encrypted with **Noise `NNpsk0` (X25519 + ChaCha20-Poly1305 + BLAKE2s)**.
- **Transparent Activity Indicator**: A red line appears along the bottom of the floating bar whenever another paired computer is actively controlling your machine.

> **Current Limitations:** Viewing lock screens or administrator/UAC prompts is not yet supported; file clipboard sharing is currently implemented on Windows (audio sync works on both Windows and macOS).

---

## Optional Open-Source Hardware (V0.2 Design)

ShibaFlip includes full open-source hardware designs for a modular USB keyboard/mouse switch and a wireless keyboard-edge remote:

- **Modular KVM Box (`hardware/` & `firmware/`)**: 4-layer KiCad PCB driven by a **Raspberry Pi Pico W**. Connects 3 PCs via USB-C and shares 2 USB-A peripheral ports; magnetically join two identical modules for 6 PCs (`A`–`F`).
- **Wireless 6-Key Remote (`firmware/remote/`)**: Powered by a **Seeed XIAO ESP32-C3** with BLE and deep sleep, magnetically attaching to the front edge of your keyboard.
- **3D-Printable Enclosure (`case/`)**: Ready-to-print STL files plus an interactive WebGL preview at [`case/output/外壳预览.html`](case/output/外壳预览.html).

<div align="center">

| Module PCB — Front | Module PCB — Back |
| :---: | :---: |
| <img src="hardware/output/模块-电路板-正面.png" alt="ShibaFlip PCB Front" width="100%"> | <img src="hardware/output/模块-电路板-背面.png" alt="ShibaFlip PCB Back" width="100%"> |

</div>

See [GUIDE.md](GUIDE.md) (English) or [新手指南.md](新手指南.md) (Chinese) for step-by-step setup, troubleshooting, and hardware fabrication specs (JLC04161H-7628 4-layer stackup, BOM, SMT notes, magnet polarity, and 3D printing instructions).

---

## Building from Source

### Rust App (Windows & macOS)

Requires **Rust 1.96+** (latest stable recommended):

```powershell
# Windows (PowerShell)
cd app
$env:RUSTFLAGS = "-C target-feature=+crt-static"   # static CRT, matches official releases
cargo build --release --locked
# Output: app/target/release/shibaflip.exe
```

```bash
# macOS (builds universal Intel + Apple Silicon ShibaFlip-mac.zip)
bash app/mac/bundle.sh
```

`app/build.rs` automatically embeds [`ShibaFlip.ico`](ShibaFlip.ico) into the Windows executable and extracts the runtime window icon; macOS packaging uses [`app/mac/icon.icns`](app/mac/icon.icns).

### Running Tests & Local Single-PC Remote Demo

```powershell
# Rust tests
cd app
cargo test --release --locked

# Simulate a second PC ("B") on the same machine to preview remote streaming
cargo run --release --example pretend <your-pairing-code>

# Legacy Python & MicroPython firmware tests (from repo root)
python -m unittest discover tests
```

---

## Repository Structure

| Path | Description |
| :--- | :--- |
| [`app/`](app/) | Native Rust desktop app (Windows & macOS), pairing, updates, i18n, and macOS bundler |
| [`relay/`](relay/) | Optional self-hosted Cloudflare Workers + Durable Objects zero-knowledge relay for cross-internet access |
| [`software/`](software/) | Legacy Python desktop app (kept for Linux) |
| [`firmware/`](firmware/) | MicroPython firmware for the Raspberry Pi Pico W box and XIAO ESP32-C3 remote |
| [`hardware/`](hardware/) | KiCad schematics, 4-layer PCB layout, Gerbers, BOM, and SMT placement files |
| [`case/`](case/) | Parametric 3D-printable enclosure scripts, STL models, and interactive WebGL preview |
| [`tests/`](tests/) | Unit tests for the legacy Python app and MicroPython firmware |
| [`docs/images/`](docs/images/) | UI screenshots used in documentation |

---

## License

Released under the [MIT License](LICENSE).
