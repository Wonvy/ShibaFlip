//! 类 RustDesk 云中继客户端：配合 Cloudflare Workers（relay/）实现跨公网在线发现与穿透转发。
//!
//! 安全性：中继永远不会看到配对码（房间号由配对码单向派生），且数据通道只转发 Noise NNpsk0 密文。
use crate::settings::clean_place;
use crate::{Event, Notify, code, log, ws};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PING_EVERY: Duration = Duration::from_secs(25);
const SILENCE_TIMEOUT: Duration = Duration::from_secs(65);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPeer {
    pub name: String,
    pub remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RelayStatus {
    #[default]
    Off,
    Connecting,
    Connected,
    Error(String),
}

/// 标准化中继地址 -> (ws(s)://host[:port][base_path], 可选私有访问令牌)。
pub fn normalize(raw: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = ws::parse_url(&with_scheme, "/").ok()?;
    let scheme = if parsed.tls { "wss" } else { "ws" };
    let host_port = if (parsed.tls && parsed.port == 443) || (!parsed.tls && parsed.port == 80) {
        parsed.host
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let (path, query) = match parsed.path_and_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (parsed.path_and_query.as_str(), None),
    };
    let base_path = path.trim_end_matches('/');
    let token = query.and_then(|q| {
        q.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == "token" && !v.is_empty()).then(|| v.to_string())
        })
    });
    Some((format!("{scheme}://{host_port}{base_path}"), token))
}

/// 派生 32 位十六进制房间号；中继服务器无法从房间号反推出配对码。
pub fn room_id(pair_code: &str) -> String {
    let key = code::key("ShibaFlip relay room", pair_code);
    key[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_random_16() -> String {
    code::random::<16>().iter().map(|b| format!("{b:02x}")).collect()
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pipe_url(base: &str, token_auth: Option<&str>, room: &str, pipe_token: &str) -> String {
    match token_auth {
        Some(t) => format!("{base}/room/{room}/pipe/{pipe_token}?token={}", url_encode(t)),
        None => format!("{base}/room/{room}/pipe/{pipe_token}"),
    }
}

/// 测试中继服务器是否在线（用于设置页的“测试”按钮）。
pub fn probe(raw: &str) -> Result<(), String> {
    let Some((base, _)) = normalize(raw) else {
        return Err("invalid URL".into());
    };
    let http_base = if let Some(rest) = base.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = base.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        base
    };
    let url = format!("{http_base}/health");
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(6)))
        .user_agent("ShibaFlip")
        .build()
        .into();
    let body = agent.get(&url).call().map_err(|e| e.to_string())?.into_body().read_to_string().map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&body).map_err(|_| "not a ShibaFlip relay".to_string())?;
    if val["ok"] == true && val["service"] == "shibaflip-relay" {
        Ok(())
    } else {
        Err("unexpected health response".into())
    }
}

/// 给 viewer 用的中继拨号器：通过信令通知对方连入同一个一次性加密管道。
#[derive(Clone)]
pub struct Dialer {
    base: String,
    auth: Option<String>,
    room: String,
    tx: Arc<Mutex<Option<Sender<String>>>>,
}

impl Dialer {
    pub fn dial(&self, target_side: &str) -> io::Result<TcpStream> {
        let pipe_token = hex_random_16();
        let url = pipe_url(&self.base, self.auth.as_deref(), &self.room, &pipe_token);
        log::info("relay", format!("opening relay pipe to {target_side}"));
        let pipe_ws = ws::connect(&url, Duration::from_secs(10))?;
        let msg = json!({"cmd": "dial", "to": target_side, "token": pipe_token}).to_string();
        let sent = self.tx.lock().unwrap().as_ref().is_some_and(|tx| tx.send(msg).is_ok());
        if !sent {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "relay signaling offline"));
        }
        ws::into_local_tcp(pipe_ws)
    }
}

pub type IncomingHandler = Arc<dyn Fn(TcpStream) + Send + Sync>;

pub struct Relay {
    stopping: Arc<AtomicBool>,
    tx: Arc<Mutex<Option<Sender<String>>>>,
    dialer: Dialer,
    handle: Option<JoinHandle<()>>,
}

impl Relay {
    pub fn start(
        raw_url: &str,
        pair_code: &str,
        side: String,
        name: String,
        remote: bool,
        notify: Notify,
        on_incoming: Option<IncomingHandler>,
    ) -> Option<Self> {
        if !code::is_strong(pair_code) {
            return None;
        }
        let (base, auth) = normalize(raw_url)?;
        let room = room_id(pair_code);
        let stopping = Arc::new(AtomicBool::new(false));
        let tx_slot: Arc<Mutex<Option<Sender<String>>>> = Arc::new(Mutex::new(None));
        let dialer = Dialer { base: base.clone(), auth: auth.clone(), room: room.clone(), tx: tx_slot.clone() };

        let (stop_flag, slot, cb_notify) = (stopping.clone(), tx_slot.clone(), notify);
        let handle = thread::Builder::new()
            .name("relay".into())
            .spawn(move || run_loop(base, auth, room, side, name, remote, stop_flag, slot, cb_notify, on_incoming))
            .ok()?;

        Some(Self { stopping, tx: tx_slot, dialer, handle: Some(handle) })
    }

    pub fn dialer(&self) -> Dialer {
        self.dialer.clone()
    }

    pub fn send_place(&self, place: [f64; 3]) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(json!({"cmd": "place", "place": place}).to_string());
        }
    }

    pub fn stop(mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.tx.lock().unwrap().take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.tx.lock().unwrap().take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_loop(
    base: String,
    auth: Option<String>,
    room: String,
    side: String,
    name: String,
    remote: bool,
    stopping: Arc<AtomicBool>,
    tx_slot: Arc<Mutex<Option<Sender<String>>>>,
    notify: Notify,
    on_incoming: Option<IncomingHandler>,
) {
    let mut backoff_secs = 2u64;
    while !stopping.load(Ordering::SeqCst) {
        notify(Event::RelayStatus(RelayStatus::Connecting));
        let mut peer_url = format!(
            "{base}/room/{room}/peer?side={}&name={}&remote={}",
            url_encode(&side),
            url_encode(&name),
            if remote { 1 } else { 0 }
        );
        if let Some(t) = &auth {
            peer_url.push_str("&token=");
            peer_url.push_str(&url_encode(t));
        }

        match ws::connect(&peer_url, Duration::from_secs(10)) {
            Ok(mut sock) => {
                log::info("relay", format!("connected to relay room (side={side}, remote={remote})"));
                backoff_secs = 2;
                let (tx, rx) = mpsc::channel::<String>();
                *tx_slot.lock().unwrap() = Some(tx);
                notify(Event::RelayStatus(RelayStatus::Connected));
                let _ = sock.set_timeouts(None, None);
                let _ = sock.set_nonblocking(true);
                serve_presence(&mut sock, &rx, &base, auth.as_deref(), &room, &side, &stopping, &notify, on_incoming.as_ref());
                tx_slot.lock().unwrap().take();
                sock.send_close();
                sock.shutdown();
                notify(Event::RelayPeers(BTreeMap::new()));
            }
            Err(err) => {
                log::warn("relay", format!("relay connect failed: {err}"));
                notify(Event::RelayStatus(RelayStatus::Error(err.to_string())));
                notify(Event::RelayPeers(BTreeMap::new()));
            }
        }

        // 可中断退避重连
        let wait_until = Instant::now() + Duration::from_secs(backoff_secs);
        backoff_secs = (backoff_secs * 2).min(20);
        while !stopping.load(Ordering::SeqCst) && Instant::now() < wait_until {
            thread::sleep(Duration::from_millis(120));
        }
    }
    notify(Event::RelayPeers(BTreeMap::new()));
    notify(Event::RelayStatus(RelayStatus::Off));
}

#[allow(clippy::too_many_arguments)]
fn serve_presence(
    sock: &mut ws::WsStream,
    rx: &Receiver<String>,
    base: &str,
    auth: Option<&str>,
    room: &str,
    my_side: &str,
    stopping: &AtomicBool,
    notify: &Notify,
    on_incoming: Option<&IncomingHandler>,
) {
    let mut last_ping = Instant::now();
    let mut last_seen = Instant::now();

    while !stopping.load(Ordering::SeqCst) {
        while let Ok(msg) = rx.try_recv() {
            if sock.send_text(&msg).is_err() {
                return;
            }
        }
        if last_ping.elapsed() >= PING_EVERY {
            last_ping = Instant::now();
            if sock.send_text("ping").is_err() {
                return;
            }
        }
        if last_seen.elapsed() >= SILENCE_TIMEOUT {
            log::warn("relay", "presence heartbeat timed out, reconnecting");
            return;
        }
        match sock.try_recv() {
            Ok(Some(ws::Message::Text(text))) => {
                last_seen = Instant::now();
                if text == "pong" {
                    continue;
                }
                if text == "ping" {
                    let _ = sock.send_text("pong");
                    continue;
                }
                handle_signal(&text, base, auth, room, my_side, notify, on_incoming);
            }
            Ok(Some(ws::Message::Ping(data))) => {
                last_seen = Instant::now();
                if sock.send_pong(&data).is_err() {
                    return;
                }
            }
            Ok(Some(ws::Message::Pong(_))) => {
                last_seen = Instant::now();
            }
            Ok(Some(ws::Message::Close)) => return,
            Ok(Some(ws::Message::Binary(_))) => {
                last_seen = Instant::now();
            }
            Ok(None) => sock.poll_read(60),
            Err(err) => {
                log::warn("relay", format!("presence read closed: {err}"));
                return;
            }
        }
    }
}

fn handle_signal(
    text: &str,
    base: &str,
    auth: Option<&str>,
    room: &str,
    my_side: &str,
    notify: &Notify,
    on_incoming: Option<&IncomingHandler>,
) {
    let Ok(val) = serde_json::from_str::<Value>(text) else { return };
    match val["cmd"].as_str().unwrap_or_default() {
        "peers" => {
            let mut map = BTreeMap::new();
            if let Some(arr) = val["peers"].as_array() {
                for item in arr {
                    let Some(side) = item["side"].as_str() else { continue };
                    if side == my_side {
                        continue;
                    }
                    let name = item["name"].as_str().unwrap_or_default().to_string();
                    let remote = item["remote"].as_bool().unwrap_or(false);
                    map.insert(side.to_string(), RelayPeer { name, remote });
                }
            }
            notify(Event::RelayPeers(map));
        }
        "incoming" => {
            let Some(token) = val["token"].as_str() else { return };
            let Some(handler) = on_incoming.cloned() else { return };
            let from = val["from"].as_str().unwrap_or("?").to_string();
            let url = pipe_url(base, auth, room, token);
            log::info("relay", format!("incoming relay remote request from {from}"));
            thread::spawn(move || match ws::connect(&url, Duration::from_secs(10)).and_then(ws::into_local_tcp) {
                Ok(tcp) => handler(tcp),
                Err(err) => log::warn("relay", format!("failed to join relay pipe from {from}: {err}")),
            });
        }
        "place" => {
            if let Some(place) = clean_place(&val["place"]) {
                notify(Event::Place(place));
            }
        }
        "flip" => {
            if let Some(target) = val["target"].as_str() {
                notify(Event::LanFlip(target.to_string()));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relay_urls() {
        assert_eq!(
            normalize("https://shibaflip-relay.demo.workers.dev/"),
            Some(("wss://shibaflip-relay.demo.workers.dev".into(), None))
        );
        assert_eq!(
            normalize("shibaflip-relay.demo.workers.dev?token=my-secret"),
            Some(("wss://shibaflip-relay.demo.workers.dev".into(), Some("my-secret".into())))
        );
        assert_eq!(
            normalize("http://127.0.0.1:8787"),
            Some(("ws://127.0.0.1:8787".into(), None))
        );
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn room_id_is_deterministic_and_opaque() {
        let code = code::generate();
        let id = room_id(&code);
        assert_eq!(id.len(), 32);
        assert_eq!(id, room_id(&code));
        assert!(!id.contains(&code));
    }

    #[test]
    fn end_to_end_relay_streams_encrypted_frames() {
        use crate::desktop::fake::FakeDesktop;
        use crate::host::Host;
        use crate::viewer::{State, Stream, Target};
        use std::collections::HashMap;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;

        // 启动一个极简本地模拟中继服务器（支持 /peer 信令 + /pipe 双向二进制转发）
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay_addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_bg = stop_srv.clone();
        let peers_tx: Arc<Mutex<HashMap<String, mpsc::Sender<String>>>> = Arc::new(Mutex::new(HashMap::new()));
        let pipe_wait: Arc<Mutex<HashMap<String, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));

        let srv_thread = thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_srv_bg.load(Ordering::SeqCst) {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let (peers_tx, pipe_wait, stop_srv_bg) = (peers_tx.clone(), pipe_wait.clone(), stop_srv_bg.clone());
                thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let mut peek = [0u8; 512];
                    let n = stream.peek(&mut peek).unwrap_or(0);
                    let first_line = String::from_utf8_lossy(&peek[..n]).lines().next().unwrap_or_default().to_string();
                    let path = first_line.split_whitespace().nth(1).unwrap_or_default().to_string();
                    let Ok(mut sock) = ws::accept(stream) else { return };
                    if path.contains("/peer") {
                        let side = path.split("side=").nth(1).and_then(|s| s.split('&').next()).unwrap_or("A").to_string();
                        let (tx, rx) = mpsc::channel::<String>();
                        peers_tx.lock().unwrap().insert(side.clone(), tx);
                        // 广播在线列表
                        let list: Vec<_> = peers_tx
                            .lock()
                            .unwrap()
                            .keys()
                            .map(|s| json!({"side": s, "name": format!("PC-{s}"), "remote": true}))
                            .collect();
                        let broadcast = json!({"cmd": "peers", "peers": list}).to_string();
                        for ch in peers_tx.lock().unwrap().values() {
                            let _ = ch.send(broadcast.clone());
                        }
                        let _ = sock.set_nonblocking(true);
                        while !stop_srv_bg.load(Ordering::SeqCst) {
                            while let Ok(out) = rx.try_recv() {
                                if sock.send_text(&out).is_err() {
                                    return;
                                }
                            }
                            match sock.try_recv() {
                                Ok(Some(ws::Message::Text(txt))) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(&txt)
                                        && v["cmd"] == "dial"
                                        && let (Some(to), Some(tok)) = (v["to"].as_str(), v["token"].as_str())
                                        && let Some(ch) = peers_tx.lock().unwrap().get(to)
                                    {
                                        let _ = ch.send(json!({"cmd": "incoming", "from": side, "token": tok}).to_string());
                                    }
                                }
                                Ok(Some(ws::Message::Close)) | Err(_) => return,
                                _ => sock.poll_read(20),
                            }
                        }
                    } else if path.contains("/pipe/") {
                        let tok = path.rsplit('/').next().unwrap_or_default().to_string();
                        let Ok(local_end) = ws::into_local_tcp(sock) else { return };
                        let maybe_pair = {
                            let mut map = pipe_wait.lock().unwrap();
                            if let Some(other) = map.remove(&tok) {
                                Some((local_end, other))
                            } else {
                                map.insert(tok, local_end);
                                None
                            }
                        };
                        if let Some((mut a, mut b)) = maybe_pair {
                            let (mut a2, mut b2) = (a.try_clone().unwrap(), b.try_clone().unwrap());
                            thread::spawn(move || {
                                let mut buf = [0u8; 8192];
                                while let Ok(n @ 1..) = a2.read(&mut buf) {
                                    if b2.write_all(&buf[..n]).is_err() {
                                        break;
                                    }
                                }
                            });
                            let mut buf = [0u8; 8192];
                            while let Ok(n @ 1..) = b.read(&mut buf) {
                                if a.write_all(&buf[..n]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        let pair_code = code::generate();
        let desktop = Arc::new(FakeDesktop::default());
        let host = Host::start(&pair_code, desktop, Arc::new(|_| ()), ([127, 0, 0, 1], 0).into()).unwrap();
        let (a_tx, a_rx) = mpsc::channel();
        let relay_url = format!("ws://{relay_addr}");
        let relay_b = Relay::start(&relay_url, &pair_code, "B".into(), "HostB".into(), true, Arc::new(|_| ()), Some(host.incoming_handler())).unwrap();
        let relay_a = Relay::start(
            &relay_url,
            &pair_code,
            "A".into(),
            "ViewA".into(),
            false,
            Arc::new(move |ev| {
                let _ = a_tx.send(ev);
            }),
            None,
        )
        .unwrap();

        // 等待 A 收到 B 上线通知
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_b = false;
        while Instant::now() < deadline {
            if let Ok(Event::RelayPeers(peers)) = a_rx.recv_timeout(Duration::from_millis(100))
                && peers.contains_key("B")
            {
                saw_b = true;
                break;
            }
        }
        assert!(saw_b, "Peer A should discover Peer B via relay");

        // A 通过中继拉流连接 B，验证真正收到 Noise 加密的远程画面帧
        let stream = Stream::start_view_from(
            Target::Relay { side: "B".into(), dialer: relay_a.dialer() },
            "A",
            &pair_code,
            (320, 180),
            30.0,
            false,
            Arc::new(|_| ()),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_frame = false;
        while Instant::now() < deadline {
            if stream.state() == State::Live && stream.take().is_some() {
                got_frame = true;
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        assert!(got_frame, "Stream over Relay must reach Live and deliver frames");

        drop(stream);
        relay_a.stop();
        relay_b.stop();
        drop(host);
        stop_srv.store(true, Ordering::SeqCst);
        let _ = srv_thread.join();
    }
}
