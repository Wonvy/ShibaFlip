# ShibaFlip Relay (Cloudflare Workers + Durable Objects)

**English** · [简体中文](#简体中文说明)

A lightweight, **zero-knowledge** WebSocket rendezvous & relay server for ShibaFlip cross-internet remote access—similar to RustDesk's `hbbs`/`hbbr`, running natively on **Cloudflare Workers + Durable Objects** with WebSocket Hibernation.

- **End-to-End Encrypted**: The relay never receives your pairing code (`roomId` is an HMAC-SHA256 hash) and only forwards opaque **Noise `NNpsk0` (X25519 + ChaCha20-Poly1305)** encrypted frames.
- **LAN-First in ShibaFlip**: Computers on the same local network always connect directly over LAN TCP (0 ms overhead). The relay is only used when your computers are on different networks.
- **Near-Zero Idle Cost**: Uses Durable Object WebSocket Hibernation + auto `ping`/`pong` responses, so idle machines stay online across the internet without waking the Worker.

## Deploy in 3 Commands

Requires Node.js 18+ and a free Cloudflare account:

```bash
cd relay
npm install
npx wrangler login
npm run deploy
```

Wrangler will output your relay URL, e.g.:

```text
https://shibaflip-relay.<your-subdomain>.workers.dev
```

Paste that URL into **ShibaFlip → Settings → Relay server** on all of your paired computers (both `https://...` and `wss://...` work).

## Optional: Lock Your Relay with a Private Access Token

To prevent anyone else from using your Worker URL, set a secret token:

```bash
npx wrangler secret put RELAY_TOKEN
```

Then include `?token=<your-secret>` at the end of the Relay URL you paste into ShibaFlip Settings:

```text
https://shibaflip-relay.<your-subdomain>.workers.dev?token=<your-secret>
```

---

## 简体中文说明

基于 **Cloudflare Workers + Durable Objects** 的轻量级**零知识**中继与信令服务，让 ShibaFlip 像 RustDesk 一样跨公网自动发现设备在线并穿透 NAT 远程控制。

- **全程端到端加密**：中继只接收由配对码单向 HMAC 派生的房间号，永远不知道你的配对码，也只透传 **Noise `NNpsk0`** 加密后的密文帧，无法解密任何画面、声音、剪贴板或按键。
- **局域网默认本地直连**：同一局域网下的电脑始终走本地直连（零中继延迟）；只有跨网络时才自动切换至中继。
- **极低开销**：使用 Durable Objects WebSocket 休眠 + 自动 `ping`/`pong`，闲置保持在线几乎不消耗额度。

### 三步一键部署

需要 Node.js 18+ 和一个免费 Cloudflare 账号：

```bash
cd relay
npm install
npx wrangler login
npm run deploy
```

部署完成后会得到类似 `https://shibaflip-relay.<你的子域>.workers.dev` 的地址，把它填入每台电脑的 **ShibaFlip → 设置 → 中继服务器** 即可跨公网互通。

### 可选：为中继设置私有访问令牌

如果不想让别人蹭用你的中继地址，可以加一道访问口令：

```bash
npx wrangler secret put RELAY_TOKEN
```

然后在 ShibaFlip 设置的“中继服务器”地址末尾加上 `?token=<你的口令>` 即可。
