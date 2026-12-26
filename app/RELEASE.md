**修复与体验优化**

- **Mac 悬浮条可见性修复**：Mac 端悬浮条层级提升至 `NSPopUpMenuWindowLevel (101)`，全屏远程 Windows 时自动置顶显示，并自动避开 MacBook 刘海和顶部菜单栏区域；设置页内直接提示缺失的“屏幕录制 / 辅助功能”权限并支持一键跳转系统设置。
- **极简悬浮条外观**：移除悬浮条上的红色提示线，并取消 Windows 11 透明无边框窗口的 1px 顶部细线。
- **主窗口缩略图右键菜单 & 删除/断开修复**：主窗口每张电脑卡片新增右键菜单（连接、断开连接、设置、删除、断开配对）；修复设置页 `－` 按钮在 2 台电脑时无法删除的问题，每行新增独立 `×` 删除按钮，且删除后的电脑不会被局域网心跳自动加回。
- **包含 v0.6.0 全部公网远程能力**：局域网默认 0 延迟直连，跨公网支持 Cloudflare Workers 零知识中继（[`relay/`](https://github.com/Wonvy/ShibaFlip/tree/main/relay)）与内置 `cloudflared` 一键临时隧道/自定义地址直连。

<!-- English -->

**Fixes & UX Improvements**

- **macOS Floating Bar Visibility**: Raised macOS floating bar to `NSPopUpMenuWindowLevel (101)` so it stays visible above fullscreen remote desktop views, automatically insets below the macOS menu bar / MacBook notch, and shows a direct Screen Recording / Accessibility permission prompt with an **Open System Settings** button inside Settings.
- **Minimalist Floating Bar**: Removed the red indicator bar and disabled Windows 11's 1px DWM top hairline on borderless transparent windows.
- **Main Window Card Context Menu & Delete/Disconnect Fixes**: Right-click any computer card to **Connect**, **Disconnect**, open **Settings**, **Remove**, or **Unpair**; fixed Settings `−` button so computers can be deleted down to 1 (plus per-row `×` delete buttons and an **Unpair** button), and prevented LAN/relay heartbeats from resurrecting deleted cards.
- **Includes everything from v0.6.0**: LAN-first automatic fast switching, self-hostable Cloudflare Workers zero-knowledge relay ([`relay/`](https://github.com/Wonvy/ShibaFlip/tree/main/relay)), built-in `cloudflared` quick tunnel, and per-PC remote addresses.
