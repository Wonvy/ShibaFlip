**新功能**

- **公网远程访问（局域网默认优先本地直连）**：
  - **类 RustDesk 云中继（Cloudflare Workers）**：仓库新增 [`relay/`](https://github.com/Wonvy/ShibaFlip/tree/main/relay) 零知识中继服务（基于 Cloudflare Workers + Durable Objects WebSocket 休眠，三步免费部署）。在每台电脑设置页填入同一中继地址即可跨公网实时看到在线状态并穿透 NAT 远程操控；同局域网下仍默认走 0 延迟本地直连。
  - **内置 `cloudflared` 隧道 & 自定义远程地址**：主机 47655 端口同时兼容直连 TCP 与 HTTP WebSocket 升级（`/ws`），设置页内置一键拉起 `cloudflared` 临时隧道（`https://xxx.trycloudflare.com`）与每台电脑独立的远程地址栏，控制端**无需安装 `cloudflared`** 即可通过 TLS WebSocket + Noise 端到端加密直连，也支持 Tailscale / DDNS / 公网端口直连。
  - **清晰区分局域网与公网状态**：主窗口卡片绿色圆点 + `局域网` 标签表示本地直连（带 3 FPS 实时预览），蓝色圆点 + `公网远程` 标签表示跨网在线（点击即连，不空耗公网流量）。
- **延续 v0.5.0 全部核心能力**：跨屏拖拽传文件、Windows WASAPI 实时声音同步、双向剪贴板/文件复制粘贴、多屏鼠标精准映射与防无限嵌套保护。

<!-- English -->

**New**

- **Cross-Internet Remote Access (LAN-First by Default)**:
  - **RustDesk-Style Cloud Relay (Cloudflare Workers)**: Includes a self-hostable zero-knowledge relay in [`relay/`](https://github.com/Wonvy/ShibaFlip/tree/main/relay) powered by Cloudflare Workers + Durable Objects WebSocket Hibernation (3-command free deploy). Paste the same Relay URL in Settings on your paired PCs to see remote online status and traverse NAT automatically—while devices on the same LAN always prefer direct 0 ms local connections.
  - **Built-In `cloudflared` Quick Tunnel & Per-PC Direct Endpoints**: Host port `47655` seamlessly accepts both raw Noise TCP and HTTP WebSocket upgrades (`/ws`). Start a `cloudflared` quick tunnel (`https://xxx.trycloudflare.com`) directly from Settings or paste any `https://` / `wss://` / `host:port` (Tailscale, DDNS, Cloudflare Named Tunnel)—**no `cloudflared` needed on the viewing computer**, and all traffic stays end-to-end encrypted with Noise `NNpsk0`.
  - **LAN vs. Remote Indicators**: Main window cards show a green dot + `LAN` badge with live 3 FPS thumbnails on local networks, and a blue dot + `Remote` badge for internet-reachable PCs (connect on click with zero idle bandwidth usage).
- **Includes everything from v0.5.0**: Cross-screen drag-and-drop file transfer, real-time WASAPI audio sync, bidirectional clipboard/file copy-paste, accurate multi-monitor cursor mapping, and anti-nesting protection.
