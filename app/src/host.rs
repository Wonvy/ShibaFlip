//! 被远程的一方：把画面发出去，并执行对方的键鼠操作。
use crate::desktop::{Desktop, Injector};
use crate::link::{self, Inlet, Outlet};
use crate::picture::Compressor;
use crate::{Event, Notify, audio, clipboard, log, relay, ws};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_SESSIONS: usize = 12;
/// 最多几帧在路上。网络慢时自动降帧，而不是越积越多。
const CREDIT: usize = 3;

#[derive(Clone, Copy)]
struct Wanted {
    size: (u32, u32),
    fps: f64,
    screen: usize,
    /// 每改一次加一，发送的一方据此重发整幅画面。
    version: u64,
}

struct Session {
    outlet: Outlet,
    wanted: Mutex<Wanted>,
    /// 当前实际正在发送的那块显示器的物理像素区域，保证鼠标坐标和画面严格一一对应。
    active_area: Mutex<Option<crate::geometry::Area>>,
    credit: Mutex<usize>,
    ready: Condvar,
}

fn number(value: &Value, low: f64, high: f64) -> Option<f64> {
    value.as_f64().map(|v| v.clamp(low, high))
}

impl Session {
    fn configure(&self, message: &Value) -> Option<()> {
        let mut wanted = *self.wanted.lock().unwrap();
        if let Some(size) = message.get("size") {
            wanted.size = (number(&size[0], 64.0, 7680.0)? as u32, number(&size[1], 64.0, 4320.0)? as u32);
        }
        if let Some(fps) = message.get("fps") {
            wanted.fps = number(fps, 0.2, 120.0)?;
        }
        if let Some(screen) = message.get("screen") {
            let next = number(screen, 0.0, 15.0)? as usize;
            if next != wanted.screen {
                log::info("host", format!("switching captured display {} -> {}", wanted.screen, next));
                // 立即清除旧显示器区域缓存，避免新屏幕首帧尚未抓完时鼠标坐标落回上一块屏幕
                *self.active_area.lock().unwrap() = None;
            }
            wanted.screen = next;
        }
        wanted.version += 1;
        *self.wanted.lock().unwrap() = wanted;
        self.ready.notify_all();
        Some(())
    }

    fn operate(&self, message: &Value, input: &mut dyn Injector, desktop: &dyn Desktop) -> Option<()> {
        if let Some(at) = message.get("m") {
            let (x, y) = (number(&at[0], 0.0, 1.0)?, number(&at[1], 0.0, 1.0)?);
            let area = (*self.active_area.lock().unwrap()).or_else(|| {
                let areas = desktop.screens();
                let screen = self.wanted.lock().unwrap().screen;
                areas.get(screen.min(areas.len().saturating_sub(1))).copied()
            });
            if let Some(area) = area {
                let along = |start: i32, length: i32, at: f64| start + (at * (length - 1).max(0) as f64).round() as i32;
                input.move_to(along(area.x, area.width, x), along(area.y, area.height, y));
            }
        }
        if let Some(button) = message.get("b") {
            input.button(number(&button[0], 1.0, 5.0)? as u8, button[1].as_bool()?);
        }
        if let Some(wheel) = message.get("w") {
            input.wheel(number(&wheel[0], -1200.0, 1200.0)? as i32, number(&wheel[1], -1200.0, 1200.0)? as i32);
        }
        if let Some(key) = message.get("k") {
            input.key(number(&key[0], 1.0, 254.0)? as u8, key[1].as_bool()?);
        }
        if message.get("release").is_some() {
            input.release_all();
        }
        Some(())
    }

    /// 等到可以再发一帧；断线时返回 false。
    fn take_credit(&self) -> bool {
        let mut credit = self.credit.lock().unwrap();
        while *credit == 0 {
            if self.outlet.is_closed() {
                return false;
            }
            credit = self.ready.wait_timeout(credit, Duration::from_millis(500)).unwrap().0;
        }
        *credit -= 1;
        !self.outlet.is_closed()
    }

    fn stream(&self, desktop: &dyn Desktop, fast: bool, send_cursor: bool) {
        let (mut grabber, mut compressor) = (desktop.grabber(fast), Compressor::default());
        let (mut version, mut announced, mut blocked) = (0, None, false);
        let (mut areas, mut checked) = (vec![], Instant::now());
        let mut last_cursor: Option<u8> = None;
        let mut cursor_checked = Instant::now();
        while self.take_credit() {
            loop {
                if self.outlet.is_closed() {
                    return;
                }
                let started = Instant::now();
                if send_cursor && cursor_checked.elapsed() >= Duration::from_millis(40) {
                    cursor_checked = started;
                    let shape = desktop.cursor_shape();
                    if last_cursor != Some(shape) {
                        last_cursor = Some(shape);
                        self.outlet.send(b'J', json!({"cursor": shape}).to_string().as_bytes());
                    }
                }
                if areas.is_empty() || checked.elapsed() > Duration::from_secs(2) {
                    (areas, checked) = (desktop.screens(), started); // 对方可能改了分辨率或插拔显示器
                }
                let wanted = *self.wanted.lock().unwrap();
                let screen = wanted.screen.min(areas.len().saturating_sub(1));
                *self.active_area.lock().unwrap() = areas.get(screen).copied();
                let whole = blocked || version != wanted.version;
                let image = areas.get(screen).and_then(|area| grabber.grab(*area, whole).ok());
                let Some(image) = image else {
                    // 锁屏、管理员确认窗口、没有权限
                    if !blocked {
                        blocked = true;
                        self.outlet.send(b'J', br#"{"blocked":true}"#);
                    }
                    thread::sleep(Duration::from_millis(500));
                    continue;
                };
                if image.is_some() {
                    (blocked, version) = (false, wanted.version); // 真拿到画面才算数，否则下次还要整幅
                }
                if announced != Some((screen, areas.len())) {
                    announced = Some((screen, areas.len()));
                    log::info("host", format!("streaming display {}/{} ({:?})", screen + 1, areas.len(), areas.get(screen)));
                    self.outlet.send(
                        b'J',
                        json!({"screen": screen, "screens": areas.len(), "os": std::env::consts::OS}).to_string().as_bytes(),
                    );
                }
                let message = image.and_then(|image| compressor.next(image.shrink(wanted.size), whole))
                    .or_else(|| if whole { None } else { compressor.refine() });
                let sent = message.is_some();
                if let Some(message) = message {
                    self.outlet.send(b'F', &message);
                }
                let spare = Duration::from_secs_f64(1.0 / wanted.fps).saturating_sub(started.elapsed());
                thread::sleep(spare.max(Duration::from_millis(1)));
                if sent {
                    break;
                }
            }
        }
    }
}

struct Shared {
    code: String,
    desktop: Arc<dyn Desktop>,
    notify: Notify,
    sessions: Mutex<HashMap<u64, (Outlet, bool)>>,
    count: AtomicUsize,
    next: AtomicU64,
    stopping: AtomicBool,
}

impl Shared {
    fn viewers(&self) {
        let sessions = self.sessions.lock().unwrap();
        let operating = sessions.values().filter(|s| s.1).count();
        (self.notify)(Event::Viewers(operating, sessions.len()));
    }

    fn serve(self: &Arc<Self>, stream: TcpStream) {
        let peer_ip = stream.peer_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback());
        let peer = stream.peer_addr().map_or_else(|_| "unknown".into(), |a| a.to_string());
        // 同时兼容原版局域网直连 TCP 与 cloudflared / 反向代理的 HTTP WebSocket 升级（GET ...）
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut magic = [0u8; 4];
        let stream = match stream.peek(&mut magic) {
            Ok(4) if &magic == b"GET " => match ws::accept(stream).and_then(ws::into_local_tcp) {
                Ok(local) => {
                    log::info("host", format!("accepted websocket tunnel from {peer}"));
                    local
                }
                Err(err) => {
                    log::warn("host", format!("websocket upgrade failed from {peer}: {err}"));
                    return;
                }
            },
            _ => stream,
        };
        // 配对码不对会在这里失败，对方什么也看不到（32 MB 上限用于剪贴板图片）
        let (outlet, mut inlet) = match link::open(stream, &self.code, true, 32 << 20) {
            Ok(pair) => pair,
            Err(err) => {
                log::warn("host", format!("handshake failed from {peer}: {err}"));
                return;
            }
        };
        let Ok((b'J', first)) = inlet.receive() else { return };
        let Ok(first) = serde_json::from_slice::<Value>(&first) else { return };
        let operator = first["mode"] == "view"; // 其他的只能看小画面
        let want_audio = operator && first["audio"].as_bool() == Some(true);
        let want_adpcm = operator && first["adpcm"].as_bool() == Some(true);
        let want_cursor = operator && first["cursor"].as_bool() == Some(true);
        let want_clip = operator && first["clip"].as_bool() == Some(true);
        log::info(
            "host",
            format!(
                "session opened from {peer} (mode={}, audio={want_audio}, adpcm={want_adpcm}, cursor={want_cursor}, clip={want_clip})",
                if operator { "view" } else { "peek" }
            ),
        );
        let session = Arc::new(Session {
            outlet: outlet.clone(),
            wanted: Mutex::new(Wanted { size: (1920, 1080), fps: 30.0, screen: 0, version: 0 }),
            active_area: Mutex::new(None),
            credit: Mutex::new(CREDIT),
            ready: Condvar::new(),
        });
        if session.configure(&first).is_none() {
            return;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.sessions.lock().unwrap().insert(id, (outlet.clone(), operator));
        let peer_side = first["side"].as_str().map(str::to_string);
        if operator && (peer_ip.is_some() || peer_side.is_some()) {
            (self.notify)(Event::Operating(peer_ip, peer_side));
        }
        self.viewers();
        if self.stopping.load(Ordering::SeqCst) {
            outlet.close();
        }
        let audio_enabled = Arc::new(AtomicBool::new(want_audio));
        let _capturer = if operator && first["audio"].is_boolean() {
            let out = outlet.clone();
            let flag = audio_enabled.clone();
            Some(audio::Capturer::start(move |pcm| {
                if flag.load(Ordering::Relaxed) && !out.is_closed() {
                    if want_adpcm {
                        let compressed = audio::adpcm_encode(pcm);
                        out.send(b'U', &compressed);
                    } else {
                        out.send(b'S', pcm);
                    }
                }
            }))
        } else {
            None
        };
        let clip = want_clip.then(|| {
            let notify = self.notify.clone();
            let prog_notify = self.notify.clone();
            let drop_session = session.clone();
            let drop_desktop = self.desktop.clone();
            let on_drop = Arc::new(move |at: [f64; 2]| {
                // 跨屏拖拽松手后：在后台线程把鼠标移到对应落点、点击聚焦目标文件夹/桌面/窗口并执行 Ctrl+V 粘贴（不阻塞画面传输）
                let area = (*drop_session.active_area.lock().unwrap()).or_else(|| {
                    let areas = drop_desktop.screens();
                    let screen = drop_session.wanted.lock().unwrap().screen;
                    areas.get(screen.min(areas.len().saturating_sub(1))).copied()
                });
                let Some(area) = area else { return };
                let x = area.x + (at[0] * (area.width - 1).max(0) as f64).round() as i32;
                let y = area.y + (at[1] * (area.height - 1).max(0) as f64).round() as i32;
                let desk = drop_desktop.clone();
                thread::spawn(move || {
                    log::info("clip", format!("auto-pasting dropped files at ({x}, {y})"));
                    let mut inj = desk.injector();
                    inj.move_to(x, y);
                    thread::sleep(Duration::from_millis(25));
                    inj.button(1, true);
                    thread::sleep(Duration::from_millis(20));
                    inj.button(1, false);
                    thread::sleep(Duration::from_millis(80));
                    // Ctrl+V（macOS 映射时同样由 keyboard/mac 处理，Windows 为 VK_CONTROL=0x11, 'V'=0x56）
                    let modifier = if cfg!(target_os = "macos") { 0x5B } else { 0x11 };
                    inj.key(modifier, true);
                    thread::sleep(Duration::from_millis(15));
                    inj.key(0x56, true);
                    thread::sleep(Duration::from_millis(20));
                    inj.key(0x56, false);
                    thread::sleep(Duration::from_millis(15));
                    inj.key(modifier, false);
                });
            });
            clipboard::Sync::start(
                outlet.clone(),
                false,
                Arc::new(move |msg| notify(Event::Toast(msg))),
                Arc::new(move |prog| prog_notify(Event::Transfer(prog))),
                Some(on_drop),
            )
        });
        let (streamer, desktop) = (session.clone(), self.desktop.clone());
        let thread = thread::spawn(move || streamer.stream(&*desktop, operator, want_cursor));
        let mut input = self.desktop.injector();
        let mut last_blocked_warn: Option<Instant> = None;
        while self
            .handle(&session, &mut inlet, &mut *input, operator, &audio_enabled, clip.as_ref(), &mut last_blocked_warn)
            .is_some()
        {}
        drop(clip);
        drop(_capturer);
        input.release_all(); // 断线时松开所有按键，免得 Ctrl 之类一直按着
        outlet.close();
        session.ready.notify_all();
        let _ = thread.join();
        self.sessions.lock().unwrap().remove(&id);
        self.viewers();
        log::info("host", format!("session closed from {peer}"));
    }

    #[allow(clippy::too_many_arguments)]
    fn handle(
        &self,
        session: &Session,
        inlet: &mut Inlet,
        input: &mut dyn Injector,
        operator: bool,
        audio_enabled: &AtomicBool,
        clip: Option<&clipboard::Sync>,
        last_blocked_warn: &mut Option<Instant>,
    ) -> Option<()> {
        let (kind, payload) = inlet.receive().ok()?;
        if kind == b'A' {
            let mut credit = session.credit.lock().unwrap();
            *credit = (*credit + 1).min(CREDIT);
            session.ready.notify_all();
        } else if kind == b'C' || kind == b'D' {
            if let Some(clip) = clip {
                clip.handle(kind, &payload);
            }
        } else if kind == b'J' {
            let message: Value = serde_json::from_slice(&payload).ok()?;
            if let Some(on) = message.get("audio").and_then(Value::as_bool) {
                audio_enabled.store(on, Ordering::Relaxed);
                log::info("host", format!("remote audio toggled -> {on}"));
            }
            if message.get("size").is_some() || message.get("screen").is_some() {
                session.configure(&message)?;
            } else if operator && message.get("audio").is_none() {
                session.operate(&message, input, &*self.desktop)?;
                if input.take_blocked() && last_blocked_warn.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
                    *last_blocked_warn = Some(Instant::now());
                    log::warn("host", "input injection blocked by OS privilege isolation (UIPI / accessibility)");
                    session.outlet.send(b'J', br#"{"input_blocked":true}"#);
                }
            }
        }
        Some(())
    }
}

pub struct Host {
    shared: Arc<Shared>,
    address: SocketAddr,
    handle: Option<JoinHandle<()>>,
}

impl Host {
    pub fn start(code: &str, desktop: Arc<dyn Desktop>, notify: Notify, address: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
        log::info("host", format!("listening on tcp {address}"));
        let shared = Arc::new(Shared {
            code: code.to_string(),
            desktop,
            notify,
            sessions: Mutex::default(),
            count: AtomicUsize::new(0),
            next: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
        });
        let owner = shared.clone();
        let handle = thread::spawn(move || {
            for stream in listener.incoming() {
                if owner.stopping.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if owner.count.load(Ordering::SeqCst) < MAX_SESSIONS {
                    owner.count.fetch_add(1, Ordering::SeqCst);
                    let owner = owner.clone();
                    thread::spawn(move || {
                        // 就算出现意外，也要把名额还回去
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.serve(stream)));
                        owner.count.fetch_sub(1, Ordering::SeqCst);
                        drop(result);
                    });
                }
            }
        });
        Ok(Self { shared, address, handle: Some(handle) })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// 供中继客户端把对端连入的加密通道直接交给 Host 处理（共享会话上限与加密握手）。
    pub fn incoming_handler(&self) -> relay::IncomingHandler {
        let shared = self.shared.clone();
        Arc::new(move |stream: TcpStream| {
            if shared.stopping.load(Ordering::SeqCst) {
                return;
            }
            if shared.count.load(Ordering::SeqCst) < MAX_SESSIONS {
                shared.count.fetch_add(1, Ordering::SeqCst);
                let owner = shared.clone();
                thread::spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.serve(stream)));
                    owner.count.fetch_sub(1, Ordering::SeqCst);
                    drop(result);
                });
            }
        })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        for (outlet, _) in self.shared.sessions.lock().unwrap().values() {
            outlet.close();
        }
        // 连自己一下，让等待连接的线程醒来并放开端口，再等线程退出
        let ip = if self.address.ip().is_unspecified() { IpAddr::from([127, 0, 0, 1]) } else { self.address.ip() };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, self.address.port()), Duration::from_millis(300));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        log::info("host", format!("stopped tcp {}", self.address));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code;
    use crate::desktop::fake::FakeDesktop;

    #[test]
    fn restart_rebinds_same_port_immediately() {
        let code = code::generate();
        let desktop = Arc::new(FakeDesktop::default());
        let first = Host::start(&code, desktop.clone(), Arc::new(|_| ()), ([127, 0, 0, 1], 0).into()).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], first.port()));
        drop(first);
        for _ in 0..8 {
            let host = Host::start(&code, desktop.clone(), Arc::new(|_| ()), addr)
                .expect("Host::drop must release TCP port synchronously");
            drop(host);
        }
    }

    #[test]
    fn accepts_websocket_remote_on_same_port() {
        let code = code::generate();
        let desktop = Arc::new(FakeDesktop::default());
        let host = Host::start(&code, desktop, Arc::new(|_| ()), ([127, 0, 0, 1], 0).into()).unwrap();
        let url = format!("ws://127.0.0.1:{}/ws", host.port());
        let sock = ws::connect(&url, Duration::from_secs(3)).unwrap();
        let tcp = ws::into_local_tcp(sock).unwrap();
        let (out, mut inlet) = link::open(tcp, &code, false, 1 << 20).unwrap();
        out.send(b'J', br#"{"mode":"peek","size":[320,180],"fps":10,"side":"B"}"#);
        let (kind, payload) = inlet.receive().unwrap();
        assert!(kind == b'J' || kind == b'F', "unexpected kind={kind}, len={}", payload.len());
    }
}
