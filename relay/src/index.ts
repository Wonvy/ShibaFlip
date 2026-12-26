import { DurableObject } from "cloudflare:workers";

interface PeerAttachment {
  id: string;
  side: string;
  name: string;
  remote: boolean;
}

interface PipeAttachment {
  role: "a" | "b";
}

interface RelayEnv extends Env {
  RELAY_TOKEN?: string;
}

const VALID_ID = /^[a-f0-9]{16,64}$/i;
const VALID_SIDE = /^[A-Z]{1,4}$/;
const MAX_PENDING_FRAMES = 16;
const MAX_PENDING_BYTES = 512 * 1024;
const PIPE_ORPHAN_MS = 60_000;

async function sha256Bytes(text: string): Promise<Uint8Array> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return new Uint8Array(digest);
}

async function constantTimeEqual(a: string, b: string): Promise<boolean> {
  const [ha, hb] = await Promise.all([sha256Bytes(a), sha256Bytes(b)]);
  let diff = 0;
  for (let i = 0; i < ha.length; i++) {
    diff |= ha[i] ^ hb[i];
  }
  return diff === 0;
}

async function authorized(request: Request, url: URL, env: RelayEnv): Promise<boolean> {
  const expected = env.RELAY_TOKEN?.trim();
  if (!expected) return true;
  const auth = request.headers.get("Authorization");
  const bearer = auth?.startsWith("Bearer ") ? auth.slice(7).trim() : "";
  const query = url.searchParams.get("token")?.trim() ?? "";
  const provided = bearer || query;
  if (!provided) return false;
  return constantTimeEqual(provided, expected);
}

/**
 * Presence & signaling room per pairing group (keyed by HMAC-derived roomId).
 * Uses WebSocket Hibernation + auto ping/pong so idle PCs stay online at near-zero cost.
 */
export class RelayRoom extends DurableObject<RelayEnv> {
  constructor(ctx: DurableObjectState, env: RelayEnv) {
    super(ctx, env);
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  async fetch(request: Request): Promise<Response> {
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket upgrade", { status: 426 });
    }
    const url = new URL(request.url);
    const side = (url.searchParams.get("side") ?? "").toUpperCase();
    if (!VALID_SIDE.test(side)) {
      return new Response("Invalid side", { status: 400 });
    }
    const name = (url.searchParams.get("name") ?? "").slice(0, 64);
    const remote = url.searchParams.get("remote") === "1";

    // Close any stale socket for the exact same side so reconnects stay clean.
    for (const old of this.ctx.getWebSockets(side)) {
      try {
        old.close(1000, "replaced");
      } catch {
        // Ignore already-closed sockets
      }
    }

    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    const attachment: PeerAttachment = {
      id: crypto.randomUUID(),
      side,
      name,
      remote,
    };
    this.ctx.acceptWebSocket(server, [side]);
    server.serializeAttachment(attachment);

    console.log(JSON.stringify({ event: "peer_join", side, remote }));
    this.broadcastPeers();
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    if (typeof message !== "string") return;
    if (message === "ping") {
      ws.send("pong");
      return;
    }
    let data: Record<string, unknown>;
    try {
      data = JSON.parse(message) as Record<string, unknown>;
    } catch {
      return;
    }
    const sender = ws.deserializeAttachment() as PeerAttachment | null;
    if (!sender) return;

    switch (data.cmd) {
      case "update": {
        const next: PeerAttachment = {
          ...sender,
          name: typeof data.name === "string" ? data.name.slice(0, 64) : sender.name,
          remote: typeof data.remote === "boolean" ? data.remote : sender.remote,
        };
        ws.serializeAttachment(next);
        this.broadcastPeers();
        break;
      }
      case "dial": {
        const target = typeof data.to === "string" ? data.to.toUpperCase() : "";
        const token = typeof data.token === "string" ? data.token : "";
        if (!VALID_SIDE.test(target) || !VALID_ID.test(token)) return;
        const notice = JSON.stringify({ cmd: "incoming", from: sender.side, token });
        let delivered = 0;
        for (const peer of this.ctx.getWebSockets(target)) {
          try {
            peer.send(notice);
            delivered++;
          } catch {
            // Skip dead sockets
          }
        }
        if (delivered === 0) {
          ws.send(JSON.stringify({ cmd: "offline", side: target, token }));
        }
        break;
      }
      case "place": {
        const place = data.place;
        if (!Array.isArray(place) || place.length !== 3) return;
        const payload = JSON.stringify({ cmd: "place", from: sender.side, place });
        this.broadcastOthers(ws, payload);
        break;
      }
      case "flip": {
        const target = typeof data.target === "string" ? data.target.toUpperCase() : "";
        if (!VALID_SIDE.test(target)) return;
        const payload = JSON.stringify({ cmd: "flip", from: sender.side, target });
        this.broadcastOthers(ws, payload);
        break;
      }
    }
  }

  async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try {
      ws.close(code, "closed");
    } catch {
      // Already closed
    }
    this.broadcastPeers();
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    try {
      ws.close(1011, "error");
    } catch {
      // Already closed
    }
    this.broadcastPeers();
  }

  private broadcastOthers(sender: WebSocket, payload: string): void {
    for (const peer of this.ctx.getWebSockets()) {
      if (peer === sender) continue;
      try {
        peer.send(payload);
      } catch {
        // Ignore disconnected peer
      }
    }
  }

  private broadcastPeers(): void {
    const sockets = this.ctx.getWebSockets();
    const list: Array<{ side: string; name: string; remote: boolean }> = [];
    const seen = new Set<string>();
    for (const sock of sockets) {
      const meta = sock.deserializeAttachment() as PeerAttachment | null;
      if (!meta || seen.has(meta.side)) continue;
      seen.add(meta.side);
      list.push({ side: meta.side, name: meta.name, remote: meta.remote });
    }
    const payload = JSON.stringify({ cmd: "peers", peers: list });
    for (const sock of sockets) {
      try {
        sock.send(payload);
      } catch {
        // Ignore dead socket
      }
    }
  }
}

/**
 * Dedicated 2-peer binary tunnel for a single Noise-encrypted remote session.
 * The relay only forwards opaque ciphertext frames and never sees plaintext video/input.
 */
export class RelayPipe extends DurableObject<RelayEnv> {
  private pending: Array<ArrayBuffer | string> = [];
  private pendingBytes = 0;

  async fetch(request: Request): Promise<Response> {
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket upgrade", { status: 426 });
    }
    const existing = this.ctx.getWebSockets();
    if (existing.length >= 2) {
      return new Response("Pipe already full", { status: 409 });
    }

    const role: "a" | "b" = existing.length === 0 ? "a" : "b";
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    this.ctx.acceptWebSocket(server, [role]);
    const attachment: PipeAttachment = { role };
    server.serializeAttachment(attachment);

    if (role === "a") {
      await this.ctx.storage.setAlarm(Date.now() + PIPE_ORPHAN_MS);
    } else {
      await this.ctx.storage.deleteAlarm();
      // Flush any early handshake frames sent before peer B connected.
      for (const frame of this.pending) {
        try {
          server.send(frame);
        } catch {
          break;
        }
      }
      this.pending = [];
      this.pendingBytes = 0;
    }

    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    const sockets = this.ctx.getWebSockets();
    const peer = sockets.find((s) => s !== ws);
    if (peer) {
      try {
        peer.send(message);
      } catch {
        this.closeAll(1011, "peer send failed");
      }
      return;
    }
    // Second peer has not joined yet; buffer early handshake frames within strict bounds.
    const size = typeof message === "string" ? message.length : message.byteLength;
    if (this.pending.length < MAX_PENDING_FRAMES && this.pendingBytes + size <= MAX_PENDING_BYTES) {
      this.pending.push(message);
      this.pendingBytes += size;
    }
  }

  async webSocketClose(): Promise<void> {
    this.closeAll(1000, "peer closed");
  }

  async webSocketError(): Promise<void> {
    this.closeAll(1011, "peer error");
  }

  async alarm(): Promise<void> {
    if (this.ctx.getWebSockets().length < 2) {
      this.closeAll(1000, "peer timeout");
    }
  }

  private closeAll(code: number, reason: string): void {
    this.pending = [];
    this.pendingBytes = 0;
    for (const sock of this.ctx.getWebSockets()) {
      try {
        sock.close(code, reason);
      } catch {
        // Ignore already-closed sockets
      }
    }
  }
}

export default {
  async fetch(request: Request, env: RelayEnv): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/" || url.pathname === "/health") {
      return Response.json({ ok: true, service: "shibaflip-relay", version: 1 });
    }

    if (!(await authorized(request, url, env))) {
      return Response.json({ ok: false, error: "unauthorized" }, { status: 401 });
    }

    const parts = url.pathname.split("/").filter(Boolean);

    // GET /room/:roomId/peer
    if (parts.length === 3 && parts[0] === "room" && parts[2] === "peer") {
      const roomId = parts[1];
      if (!VALID_ID.test(roomId)) {
        return new Response("Invalid room id", { status: 400 });
      }
      return env.ROOMS.getByName(roomId).fetch(request);
    }

    // GET /room/:roomId/pipe/:token
    if (parts.length === 4 && parts[0] === "room" && parts[2] === "pipe") {
      const [, roomId, , token] = parts;
      if (!VALID_ID.test(roomId) || !VALID_ID.test(token)) {
        return new Response("Invalid pipe id", { status: 400 });
      }
      return env.PIPES.getByName(`${roomId}:${token}`).fetch(request);
    }

    return new Response("Not found", { status: 404 });
  },
} satisfies ExportedHandler<RelayEnv>;
