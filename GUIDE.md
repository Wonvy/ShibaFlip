# ShibaFlip User & Hardware Guide

**English** · [简体中文](新手指南.md) · [Back to README](README.md)

Switch screens, audio, clipboard, files, keyboard, and mouse across multiple computers with one click. **No hardware is required** to use ShibaFlip's software features; optional open-source hardware files are also included below if you want physical USB switching.

---

## Step 1: Install & Try the Software (Free)

Download the latest version from [**GitHub Releases**](https://github.com/Wonvy/ShibaFlip/releases/latest) and install the **same version** on every computer:

- **Windows**: Download [`shibaflip.exe`](https://github.com/Wonvy/ShibaFlip/releases/latest/download/shibaflip.exe) and double-click to run (standalone binary, zero runtime installation required).
  - Windows SmartScreen may show *"Unknown publisher"* because the binary is unsigned.
  - When Windows Firewall prompts, allow **Private networks** (otherwise computers cannot find each other on the LAN).
- **macOS (13+, Apple Silicon & Intel)**: Download [`ShibaFlip-mac.zip`](https://github.com/Wonvy/ShibaFlip/releases/latest/download/ShibaFlip-mac.zip), unzip, and drag **ShibaFlip** into **Applications**.
  - On first launch (unsigned app): open **System Settings → Privacy & Security** and click **Open Anyway**.
  - Allow **Local Network** access when macOS prompts.

---

## Step 2: Pair Two Computers (6-Digit LAN Discovery)

Ensure both computers are connected to the same local network (same router).

<div align="center">
<img src="docs/images/pairing-guide.png" alt="ShibaFlip 6-Digit Pairing Wizard" width="520">
</div>

1. Launch **ShibaFlip** on both computers. The built-in pairing wizard opens on first launch (you can reopen it anytime via **Connect a computer** in the main window).
2. Enter a friendly name for each computer, confirm whether remote access is enabled, and click **Next**. Keep both computers on the 6-digit number page.
3. On either computer, click the other computer once it appears in the list.
4. Type the **6-digit number** shown on the other computer's screen. Both machines automatically exchange encrypted keys (SPAKE2), assign non-conflicting IDs (`A`, `B`, `C`, …), and sync names.
5. Click **Try it** to immediately view and control the paired computer.

### Troubleshooting Discovery & Connection

If the other computer does not appear or shows as offline:

- Make sure both computers are on the same LAN (Guest Wi-Fi networks often isolate clients).
- Check that Windows Firewall allows `shibaflip.exe` on **Private networks** and your Ethernet/Wi-Fi profile is set to **Private**.
- On macOS, check **System Settings → Privacy & Security → Local Network** and enable ShibaFlip.
- Ensure system clocks on both computers are accurate (within ±2 minutes).
- If your router blocks UDP broadcasts, click **Enter an address** on the pairing screen and enter the other computer's LAN IP directly.
- Need detailed diagnostics? Open **Settings** and click **Log** to inspect `~/.shibaflip.log` (pairing codes are never written to the log).

> [!WARNING]
> **Only pair with your own computers.** Paired computers with remote access enabled can view and control each other. You can disable incoming remote access at any time in **Settings**.

---

## Step 3: Everyday Controls, Audio, Clipboard & Multi-Monitor

<div align="center">
<img src="docs/images/floating-bar.png" alt="ShibaFlip Floating Bar, Hover Preview, and Quick Menu" width="760">
</div>

### Floating Bar

- **Hover**: Moving your pointer over any badge (`A`, `B`, `C`, …) smoothly enlarges it from the center and opens a live **8 FPS** mini-preview.
- **Click**: Click another PC's badge to switch monitor input (if DDC/CI is configured) or enter remote desktop control; click your own PC's badge to return.
- **Drag**: Drag the bar anywhere on screen—its relative coordinates sync automatically across all paired computers, even across different resolutions and DPI scales.
- **Right-Click Menu**: Toggle **Full screen**, toggle **Sound**, pick a resolution cap (`Auto`, `2160`, `1440`, `1080`, `720`), switch displays, open **Main window**, **Connect a computer**, **Settings**, **Hide**, or **Quit**.
- **Active Control Indicator**: A red line appears along the bottom edge of the floating bar whenever another paired computer is actively controlling your machine.
- **Drag to Reorder**: Drag computer cards in the Main Window (or monitor columns in Settings) to match your desk layout.

### Audio Sync, Clipboard & Cross-Screen Drag-and-Drop (Windows)

- **Real-Time Audio**: System audio from the controlled PC streams automatically via Windows WASAPI loopback (48 kHz stereo PCM with silence suppression). Toggle **Sound** in the floating bar right-click menu to mute/unmute anytime.
- **Bidirectional Clipboard & Files**:
  - Copy text or screenshots (`Ctrl+C` / `Win+Shift+S`) on either computer and press `Ctrl+V` directly on the other.
  - Copy files or entire folders (up to **256 MB**, 2,000 items) in File Explorer on one PC and press `Ctrl+V` directly on the other—files stream over a low-priority encrypted queue without stuttering video, audio, or mouse input, and a toast notifies you as soon as they are ready to paste.
- **Cross-Screen Drag-and-Drop via Floating Bar**:
  - Drag one or more files from File Explorer or your desktop and hover over another PC's badge (`B`, `C`, …) on the floating bar—after ~0.3 s, ShibaFlip automatically switches to that PC's screen.
  - Keep holding the mouse button and move onto any open folder, desktop area, or chat window on the remote PC (the remote cursor tracks your pointer in real time), then release to transfer and paste the files directly at the drop spot.
  - Dropping files directly onto a floating bar badge immediately sends them to that PC's clipboard so you can paste anywhere.

### Multi-Monitor & Single-Monitor Switching

- Viewing a **multi-monitor PC** from a single-screen computer: press **`Ctrl + Alt + ← / →`** or click **Next display (1/2)** in the right-click menu to switch between the remote PC's monitors instantly.
- Viewing a **single-screen PC** from a dual-monitor computer: press **`Ctrl + Alt + ← / →`** or click **Move to next display** to move the remote desktop window to your other local monitor.
- **Anti-Nesting Protection**: Remote view windows are excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), and if two paired PCs attempt to control each other simultaneously, the reverse window automatically closes to prevent infinite hall-of-mirrors recursion.

### Keyboard Shortcuts & CLI

| Shortcut / Command | Action |
| :--- | :--- |
| `Ctrl + Alt + 1` … `9` | Switch to computer 1–9 in floating bar order (`Control + Option` on macOS) |
| `Ctrl + Alt + 0` | Show or hide the floating bar |
| `Ctrl + Alt + Enter` | Toggle fullscreen in remote view |
| `Ctrl + Alt + ←` / `→` | Switch remote display (or move single-screen remote view to next local monitor) |
| `shibaflip --switch B` | Switch directly to computer `B` from terminal or custom OS hotkey |

### macOS Remote Control Permissions

To let other computers control your Mac, enable **Screen Recording** and **Accessibility** for ShibaFlip in **System Settings → Privacy & Security**, then restart ShibaFlip (permissions may need to be re-enabled after app updates). When controlling a Mac from a Windows keyboard, **Win = Command** and **Alt = Option** (copy is `Win + C`).

---

## Step 4: Cross-Internet Remote Access (LAN-First)

ShibaFlip **always connects directly over LAN** whenever two computers are on the same router (zero latency, 60 FPS). When you leave home or work across different networks, ShibaFlip automatically falls back to either of two zero-knowledge encrypted remote modes:

1. **Cloudflare Workers Relay (RustDesk-style, automatic remote online status)**:
   - Deploy your own free relay in 3 commands from [`relay/`](relay/README.md):
     ```bash
     cd relay && npm install && npx wrangler login && npm run deploy
     ```
   - Paste your Worker URL (`https://shibaflip-relay.<subdomain>.workers.dev`) into **Settings → Relay server** on all paired computers and click **Test** → **Save**.
   - Away from your LAN, paired PCs show a blue **Remote** badge in the Main Window and connect in one click.
2. **Built-in `cloudflared` Tunnel or Direct Address (no relay server required)**:
   - On the host PC, enable **Auto-start cloudflared quick tunnel** (or click **Start tunnel**) in **Settings** to get an instant `https://xxx.trycloudflare.com` URL (or point your own permanent Cloudflare Named Tunnel to `http://127.0.0.1:47655`).
   - Paste that URL (or a Tailscale / DDNS `host:port`) into the target computer's **Remote address** box on the viewing PC—**no `cloudflared` is required on the viewing PC**.
   - Every stream remains end-to-end encrypted with Noise `NNpsk0` using your pairing code.

---

## Step 5: Lossless DDC/CI Monitor Input Switching

<div align="center">
<img src="docs/images/settings-window.png" alt="ShibaFlip Settings Window" width="600">
</div>

1. Turn on **DDC/CI** in your monitor's on-screen menu and connect your computers directly to the monitor's DisplayPort / HDMI / USB-C ports.
2. On Apple Silicon Macs, install [`m1ddc`](https://github.com/waydabber/m1ddc) via Homebrew (`brew install m1ddc`). On Linux (legacy Python app), install `ddcutil`, `python3-tk`, and `x11-xserver-utils`.
3. Open **Settings**, click **Rescan monitors**, and assign each computer to its corresponding monitor input.
4. Clicking a PC with mapped monitor inputs switches your monitor directly with zero video quality loss; to open a remote desktop view instead, hover the badge and click its mini-preview.

---

## Optional Open-Source Hardware (V0.2 Design)

> **Design Preview:** The hardware schematics, 4-layer PCB, and 3D-printable enclosure are V0.2 design files and have not yet been physically mass-tested. Always prototype a small batch first and double-check part footprints and SMT orientations before ordering.

- **Modular KVM Box (`hardware/` & `firmware/`)**: Based on a **Raspberry Pi Pico W**. One module connects 3 PCs (USB-C) and shares 2 USB-A keyboard/mouse ports; magnetically snap two identical modules together with a 2×4 double-ended pin header for up to 6 PCs (`A`–`F`).
- **Wireless 6-Key BLE Remote (`firmware/remote/`)**: Powered by a **Seeed XIAO ESP32-C3** with 6 direct keys (`A`–`F`), deep sleep wakeup on keys `A`–`D`, and magnetic keyboard-edge mounting.
- **PCB Fabrication (`hardware/output/`)**: 4-layer 1.6 mm PCB using **JLC04161H-7628** stackup (required for USB differential impedance). Includes Gerbers (`模块-打样文件.zip`), BOM, and SMT placement CSVs.
- **3D-Printable Enclosure (`case/output/`)**: PLA/PETG at 0.2 mm layer height (use white or light filament so indicator LEDs shine cleanly through the 0.8 mm wall). Open [`case/output/外壳预览.html`](case/output/外壳预览.html) in a browser for an interactive 3D exploded preview.

For full hardware assembly instructions, magnet polarity, LiPo battery safety (minimum 500 mAh with protection circuit for the remote), and KiCad/STL regeneration commands, see the detailed Chinese hardware guide in [新手指南.md](新手指南.md#第-2-步试主控和遥控器零件约几十元).
