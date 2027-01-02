//! 观看的一方：接收画面，并把键鼠操作送过去。
use crate::lang::t;
use crate::link::{self, Inlet, Outlet};
use crate::picture::{Patch, expand};
use crate::{Event, Notify, audio, clipboard, log, relay, ws};
use serde_json::{Value, json};
use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 远程连接目标：局域网直连（最高优先级）、自定义公网/cloudflared 地址、或云中继。
#[derive(Clone)]
pub enum Target {
    /// 局域网直连 TCP（0 延迟优先通道）。
    Direct(SocketAddr),
    /// 自定义公网地址：支持 cloudflared 隧道（https:// / wss://）或 host[:port] 直连。
    Address(String),
    /// 通过 Cloudflare Workers 中继穿透 NAT。
    Relay { side: String, dialer: relay::Dialer },
}

impl From<SocketAddr> for Target {
    fn from(addr: SocketAddr) -> Self {
        Self::Direct(addr)
    }
}

impl Target {
    pub fn is_lan(&self) -> bool {
        matches!(self, Self::Direct(_))
    }

    pub fn peer_ip(&self) -> Option<std::net::IpAddr> {
        match self {
            Self::Direct(addr) => Some(addr.ip()),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Direct(addr) => format!("LAN {addr}"),
            Self::Address(url) => format!("Direct/Tunnel {url}"),
            Self::Relay { side, .. } => format!("Relay -> {side}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connecting,
    Live,
    /// 网络抖动中断，正在后台自动重连。
    Reconnecting,
    /// 对方锁屏了，或没有录屏权限。
    Blocked,
    Closed,
}

struct Inside {
    state: State,
    outlet: Option<Outlet>,
    stopped: bool,
    size: (usize, usize),
    patches: Vec<Patch>,
    frames: usize,
    screen: usize,
    screens: usize,
    peer_os: String,
    cursor_shape: u8,
    fps_window: Instant,
    fps_frames: u32,
    fps_value: u32,
    audio_on: Arc<AtomicBool>,
    clip: Option<Arc<clipboard::Sync>>,
    pending_drop: Option<(Vec<PathBuf>, Option<[f64; 2]>)>,
}

/// 一条正在看的画面。丢掉它就断开。
pub struct Stream(Arc<Mutex<Inside>>);

/// 界面一次取走的更新。
pub struct Update {
    pub size: (usize, usize),
    pub patches: Vec<Patch>,
}

/// 可以在任何线程发送键鼠操作。
#[derive(Clone)]
pub struct Remote(Arc<Mutex<Inside>>);

impl Remote {
    pub fn send(&self, message: Value) {
        if let Some(outlet) = &self.0.lock().unwrap().outlet {
            outlet.send(b'J', message.to_string().as_bytes());
        }
    }
}

impl Stream {
    pub fn start(address: impl Into<Target>, code: &str, mode: &str, size: (u32, u32), fps: f64, notify: Notify) -> Self {
        Self::start_inner(address.into(), None, code, mode, size, fps, None, false, false, notify)
    }

    /// 完整远程控制流：同时开启声音同步（可静音）、IMA-ADPCM 压缩、光标同步、自动重连和双向剪贴板/文件共享。
    pub fn start_view(address: impl Into<Target>, code: &str, size: (u32, u32), fps: f64, audio: bool, notify: Notify) -> Self {
        Self::start_inner(address.into(), None, code, "view", size, fps, Some(audio), true, true, notify)
    }

    /// 带本机代号标识的完整远程流（跨公网中继或隧道时也能准确防互相嵌套）。
    #[allow(clippy::too_many_arguments)]
    pub fn start_view_from(
        target: Target,
        my_side: &str,
        code: &str,
        size: (u32, u32),
        fps: f64,
        audio: bool,
        notify: Notify,
    ) -> Self {
        Self::start_inner(target, Some(my_side.to_string()), code, "view", size, fps, Some(audio), true, true, notify)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner(
        target: Target,
        my_side: Option<String>,
        code: &str,
        mode: &str,
        size: (u32, u32),
        fps: f64,
        audio: Option<bool>,
        clip: bool,
        auto_reconnect: bool,
        notify: Notify,
    ) -> Self {
        let audio_on = Arc::new(AtomicBool::new(audio.unwrap_or(false)));
        let inside = Arc::new(Mutex::new(Inside {
            state: State::Connecting,
            outlet: None,
            stopped: false,
            size: (0, 0),
            patches: vec![],
            frames: 0,
            screen: 0,
            screens: 1,
            peer_os: String::new(),
            cursor_shape: 0,
            fps_window: Instant::now(),
            fps_frames: 0,
            fps_value: 0,
            audio_on: audio_on.clone(),
            clip: None,
            pending_drop: None,
        }));
        let make_first = {
            let mode = mode.to_string();
            move |cur_size: (u32, u32), cur_screen: usize, audio_now: Option<bool>| -> String {
                let mut first = json!({"mode": mode, "size": [cur_size.0, cur_size.1], "fps": fps, "cursor": mode == "view"});
                if cur_screen > 0 {
                    first["screen"] = json!(cur_screen);
                }
                if let Some(side) = &my_side {
                    first["side"] = json!(side);
                }
                if let Some(on) = audio_now {
                    first["audio"] = json!(on);
                    first["adpcm"] = json!(true);
                }
                if clip {
                    first["clip"] = json!(true);
                }
                first.to_string()
            }
        };
        let (shared, code) = (inside.clone(), code.to_string());
        thread::spawn(move || {
            let mut cur_size = size;
            let mut connected_once = false;
            let mut attempt = 0u32;
            loop {
                if shared.lock().unwrap().stopped {
                    break;
                }
                let cur_screen = shared.lock().unwrap().screen;
                let audio_now = audio.map(|_| audio_on.load(Ordering::Relaxed));
                let first = make_first(cur_size, cur_screen, audio_now);
                let had_session = run(&target, &code, &first, audio.is_some(), clip, &audio_on, &shared, &notify);
                if had_session {
                    connected_once = true;
                    attempt = 0;
                    let sz = shared.lock().unwrap().size;
                    if sz.0 > 0 && sz.1 > 0 {
                        cur_size = (sz.0 as u32, sz.1 as u32);
                    }
                }
                if !auto_reconnect || !connected_once || shared.lock().unwrap().stopped {
                    break;
                }
                attempt += 1;
                if attempt > 5 {
                    log::warn("viewer", "auto-reconnect gave up after 5 attempts");
                    break;
                }
                {
                    let mut inside = shared.lock().unwrap();
                    inside.state = State::Reconnecting;
                    inside.outlet = None;
                    inside.clip = None;
                }
                notify(Event::Redraw);
                let wait_ms = (attempt as u64 * 1000).min(5000);
                log::info("viewer", format!("connection dropped, auto-reconnecting in {wait_ms}ms (attempt {attempt}/5)"));
                let deadline = Instant::now() + Duration::from_millis(wait_ms);
                while Instant::now() < deadline {
                    if shared.lock().unwrap().stopped {
                        break;
                    }
                    thread::sleep(Duration::from_millis(80));
                }
            }
            let mut inside = shared.lock().unwrap();
            (inside.state, inside.outlet, inside.clip) = (State::Closed, None, None);
            drop(inside);
            notify(Event::Redraw);
        });
        Self(inside)
    }

    pub fn set_audio(&self, on: bool) {
        let inside = self.0.lock().unwrap();
        inside.audio_on.store(on, Ordering::Relaxed);
        if let Some(outlet) = &inside.outlet {
            outlet.send(b'J', json!({"audio": on}).to_string().as_bytes());
        }
    }

    /// 跨屏拖拽文件：连上后立刻发送（还在握手中则暂存，连上自动发出）。
    pub fn drop_files(&self, paths: Vec<PathBuf>, drop_at: Option<[f64; 2]>) {
        if paths.is_empty() {
            return;
        }
        let mut inside = self.0.lock().unwrap();
        if let Some(clip) = &inside.clip {
            clip.send_files(paths, drop_at);
        } else {
            inside.pending_drop = Some((paths, drop_at));
        }
    }

    /// 取消当前正在进行的文件上传或接收。
    pub fn cancel_transfer(&self) {
        if let Some(clip) = &self.0.lock().unwrap().clip {
            clip.cancel_transfer();
        }
    }

    pub fn state(&self) -> State {
        self.0.lock().unwrap().state
    }

    /// (正在看第几个屏幕, 一共几个)
    pub fn screen(&self) -> (usize, usize) {
        let inside = self.0.lock().unwrap();
        (inside.screen, inside.screens)
    }

    /// 对方主机汇报的操作系统（如 "windows"、"macos"、"linux"）。
    pub fn peer_os(&self) -> String {
        self.0.lock().unwrap().peer_os.clone()
    }

    /// 对方当前鼠标光标形态代号。
    pub fn cursor_shape(&self) -> u8 {
        self.0.lock().unwrap().cursor_shape
    }

    /// 过去 1 秒接收到的实时帧率（FPS）。
    pub fn fps(&self) -> u32 {
        let inside = self.0.lock().unwrap();
        if inside.fps_window.elapsed() > Duration::from_secs(2) { 0 } else { inside.fps_value }
    }

    pub fn remote(&self) -> Remote {
        Remote(self.0.clone())
    }

    /// 取走积累的更新。取走以后对方才会继续发，所以界面慢时不会堆积。
    pub fn take(&self) -> Option<Update> {
        let mut inside = self.0.lock().unwrap();
        let frames = std::mem::take(&mut inside.frames);
        if let Some(outlet) = &inside.outlet {
            (0..frames).for_each(|_| outlet.send(b'A', b""));
        }
        let patches = std::mem::take(&mut inside.patches);
        (!patches.is_empty()).then_some(Update { size: inside.size, patches })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let mut inside = self.0.lock().unwrap();
        inside.stopped = true;
        if let Some(outlet) = inside.outlet.take() {
            outlet.close();
        }
    }
}

fn connect_target(target: &Target, code: &str, limit: usize) -> io::Result<(Outlet, Inlet)> {
    match target {
        Target::Direct(addr) => link::connect(*addr, code, limit),
        Target::Address(raw) => {
            let raw = raw.trim();
            if raw.starts_with("ws://")
                || raw.starts_with("wss://")
                || raw.starts_with("http://")
                || raw.starts_with("https://")
            {
                let sock = ws::connect(raw, Duration::from_secs(10))?;
                let tcp = ws::into_local_tcp(sock)?;
                link::open(tcp, code, false, limit)
            } else {
                let host_port = if raw.contains(':') && (!raw.contains('[') || raw.contains("]:")) {
                    raw.to_string()
                } else {
                    format!("{raw}:{}", link::PORT)
                };
                let mut last_err = None;
                for addr in host_port.to_socket_addrs()? {
                    match TcpStream::connect_timeout(&addr, Duration::from_secs(6)) {
                        Ok(tcp) => return link::open(tcp, code, false, limit),
                        Err(e) => last_err = Some(e),
                    }
                }
                Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "could not connect")))
            }
        }
        Target::Relay { side, dialer } => {
            let tcp = dialer.dial(side)?;
            link::open(tcp, code, false, limit)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    target: &Target,
    code: &str,
    first: &str,
    with_audio: bool,
    with_clip: bool,
    audio_on: &AtomicBool,
    shared: &Mutex<Inside>,
    notify: &Notify,
) -> bool {
    let label = target.describe();
    log::info("viewer", format!("connecting via {label}"));
    let (outlet, mut inlet) = match connect_target(target, code, 64 << 20) {
        Ok(pair) => pair,
        Err(err) => {
            log::warn("viewer", format!("connect via {label} failed: {err}"));
            return false;
        }
    };
    log::info("viewer", format!("connected via {label}"));
    outlet.send(b'J', first.as_bytes());
    let player = with_audio.then(|| {
        let p = audio::Player::start();
        p.set_muted(!audio_on.load(Ordering::Relaxed));
        p
    });
    let clip = with_clip.then(|| {
        let n = notify.clone();
        let np = notify.clone();
        Arc::new(clipboard::Sync::start(
            outlet.clone(),
            true,
            Arc::new(move |msg| n(Event::Toast(msg))),
            Arc::new(move |prog| np(Event::Transfer(prog))),
            None,
        ))
    });
    let queued_drop = {
        let mut inside = shared.lock().unwrap();
        if inside.stopped {
            return false;
        }
        inside.outlet = Some(outlet);
        inside.clip = clip.clone();
        inside.pending_drop.take()
    };
    if let (Some((paths, drop_at)), Some(c)) = (queued_drop, &clip) {
        c.send_files(paths, drop_at);
    }
    let mut got_traffic = false;
    loop {
        let Ok((kind, payload)) = inlet.receive() else { return got_traffic };
        got_traffic = true;
        match kind {
            b'F' => {
                let Some((width, height, patches)) = expand(&payload) else { return got_traffic };
                let mut inside = shared.lock().unwrap();
                if inside.size != (width, height) {
                    inside.size = (width, height);
                    inside.patches.clear(); // 旧尺寸的内容已经没用了
                }
                inside.patches.extend(patches);
                inside.frames += 1;
                inside.fps_frames += 1;
                let elapsed = inside.fps_window.elapsed();
                if elapsed >= Duration::from_secs(1) {
                    inside.fps_value = (inside.fps_frames as f64 / elapsed.as_secs_f64()).round() as u32;
                    inside.fps_frames = 0;
                    inside.fps_window = Instant::now();
                }
                inside.state = State::Live;
            }
            b'S' | b'U' => {
                if let Some(player) = &player {
                    let muted = !audio_on.load(Ordering::Relaxed);
                    player.set_muted(muted);
                    if !muted {
                        if kind == b'U' {
                            let pcm = audio::adpcm_decode(&payload);
                            if !pcm.is_empty() {
                                player.push(&pcm);
                            }
                        } else {
                            player.push(&payload);
                        }
                    }
                }
                continue;
            }
            b'C' | b'D' => {
                if let Some(clip) = &clip {
                    clip.handle(kind, &payload);
                }
                continue;
            }
            b'J' => {
                let Ok(message) = serde_json::from_slice::<Value>(&payload) else { return got_traffic };
                if message["input_blocked"] == true {
                    notify(Event::Toast(t("对方窗口需要管理员权限或辅助功能授权，当前无法点击").into()));
                    continue;
                }
                let mut inside = shared.lock().unwrap();
                if message["blocked"] == true {
                    inside.state = State::Blocked;
                } else if let Some(cursor) = message["cursor"].as_u64() {
                    inside.cursor_shape = cursor as u8;
                } else if let (Some(screen), Some(screens)) = (message["screen"].as_u64(), message["screens"].as_u64()) {
                    inside.screen = screen as usize;
                    inside.screens = screens as usize;
                    if let Some(os) = message["os"].as_str() {
                        inside.peer_os = os.to_string();
                    }
                }
            }
            _ => continue,
        }
        notify(Event::Redraw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::fake::{Action, FakeDesktop};
    use crate::host::Host;
    use std::time::{Duration, Instant};

    fn wait<T>(mut check: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            if let Some(value) = check() {
                return value;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("等不到结果");
    }

    struct Setup {
        code: String,
        desktop: Arc<FakeDesktop>,
        events: Arc<Mutex<Vec<Event>>>,
        host: Host,
    }

    impl Setup {
        fn new() -> Self {
            let (code, desktop) = (crate::code::generate(), Arc::new(FakeDesktop::default()));
            let events = Arc::new(Mutex::new(vec![]));
            let log = events.clone();
            let notify: Notify = Arc::new(move |e| log.lock().unwrap().push(e));
            let host = Host::start(&code, desktop.clone(), notify, "127.0.0.1:0".parse().unwrap()).unwrap();
            Self { code, desktop, events, host }
        }

        fn stream(&self, mode: &str, size: (u32, u32)) -> Stream {
            self.stream_with(&self.code, mode, size)
        }

        fn stream_with(&self, code: &str, mode: &str, size: (u32, u32)) -> Stream {
            let address = SocketAddr::from(([127, 0, 0, 1], self.host.port()));
            Stream::start(address, code, mode, size, 60.0, Arc::new(|_| ()))
        }

        fn last_event(&self) -> Option<Event> {
            self.events.lock().unwrap().last().cloned()
        }

        fn log(&self) -> Vec<Action> {
            self.desktop.log.lock().unwrap().clone()
        }
    }

    #[test]
    fn picture_follows_changes_size_and_screen() {
        let setup = Setup::new();
        let stream = setup.stream("view", (800, 800));
        assert_eq!(wait(|| stream.take()).size, (800, 450));
        *setup.desktop.colour.lock().unwrap() = [20, 30, 220, 0];
        wait(|| stream.take().filter(|u| u.patches[0].data[0] > 200));
        wait(|| {
            thread::sleep(Duration::from_millis(100));
            stream.take().is_none().then_some(()) // 画面不变就不发
        });
        // 画面不动时连续改尺寸，每次都要生效
        for i in 0..30 {
            let size = if i % 2 == 0 { (320, 180) } else { (640, 360) };
            stream.remote().send(json!({"size": [size.0, size.1]}));
            wait(|| stream.take().filter(|u| u.size == size));
        }
        stream.remote().send(json!({"screen": 1, "size": [2000, 2000]}));
        wait(|| stream.take().filter(|u| u.size == (800, 600)));
        assert_eq!(stream.screen(), (1, 2));
    }

    #[test]
    fn control_and_release() {
        let setup = Setup::new();
        let stream = setup.stream("view", (800, 800));
        wait(|| stream.take());
        let remote = stream.remote();
        remote.send(json!({"m": [1, 1], "b": [1, true]}));
        remote.send(json!({"w": [0, 120]}));
        remote.send(json!({"k": [65, true]}));
        wait(|| (setup.log().len() >= 4).then_some(()));
        let expected = [Action::Move(1599, 899), Action::Button(1, true), Action::Wheel(0, 120), Action::Key(65, true)];
        assert_eq!(setup.log(), expected);
        assert_eq!(setup.last_event(), Some(Event::Viewers(1, 1)));
        drop(stream);
        wait(|| (setup.log().last() == Some(&Action::Release)).then_some(()));
        wait(|| (setup.last_event() == Some(Event::Viewers(0, 0))).then_some(()));
    }

    #[test]
    fn peek_cannot_control() {
        let setup = Setup::new();
        let stream = setup.stream("peek", (320, 180));
        assert_eq!(wait(|| stream.take()).size, (320, 180));
        for message in [json!({"m": [0, 0], "b": [1, true]}), json!({"mode": "view"}), json!({"k": [65, true]})] {
            stream.remote().send(message);
        }
        thread::sleep(Duration::from_millis(300));
        assert_eq!((setup.log(), setup.last_event()), (vec![], Some(Event::Viewers(0, 1))));
    }

    #[test]
    fn strangers_get_nothing() {
        let setup = Setup::new();
        let stream = setup.stream_with(&crate::code::generate(), "view", (800, 800));
        wait(|| (stream.state() == State::Closed).then_some(()));
        assert!(stream.take().is_none());
        assert_eq!(setup.last_event(), None);
    }

    #[test]
    fn bad_messages_end_only_that_viewer() {
        let setup = Setup::new();
        for bad in [json!({"m": [1]}), json!({"b": [1]}), json!({"k": "x"}), json!({"size": [1, null]})] {
            let stream = setup.stream("view", (800, 800));
            wait(|| stream.take());
            stream.remote().send(bad);
            wait(|| (stream.state() == State::Closed).then_some(()));
        }
        wait(|| setup.stream("view", (800, 800)).take().or_else(|| Some(Update { size: (0, 0), patches: vec![] })));
        let stream = setup.stream("view", (800, 800));
        wait(|| stream.take());
    }

    #[test]
    fn lock_screen_is_reported_and_recovers() {
        let setup = Setup::new();
        setup.desktop.locked.store(true, std::sync::atomic::Ordering::SeqCst);
        let stream = setup.stream("view", (800, 800));
        wait(|| (stream.state() == State::Blocked).then_some(()));
        setup.desktop.locked.store(false, std::sync::atomic::Ordering::SeqCst);
        wait(|| stream.take());
        assert_eq!(stream.state(), State::Live);
        drop(setup.host);
        wait(|| (stream.state() == State::Closed).then_some(()));
    }

    #[test]
    fn auto_reconnects_after_host_restart() {
        let code = crate::code::generate();
        let desktop = Arc::new(FakeDesktop::default());
        let host = Host::start(&code, desktop.clone(), Arc::new(|_| ()), "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = SocketAddr::from(([127, 0, 0, 1], host.port()));
        let stream = Stream::start_view(addr, &code, (640, 360), 30.0, false, Arc::new(|_| ()));
        wait(|| stream.take());
        assert_eq!(stream.state(), State::Live);
        // 模拟网络/主机短暂重启
        drop(host);
        wait(|| (stream.state() == State::Reconnecting).then_some(()));
        let _host2 = Host::start(&code, desktop, Arc::new(|_| ()), addr).unwrap();
        wait(|| (stream.state() == State::Live).then_some(()));
        wait(|| stream.take());
    }

    #[test]
    fn screen_switch_updates_mouse_coordinates_immediately_and_reports_uipi_block() {
        let setup = Setup::new();
        let toasts = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = toasts.clone();
        let notify: Notify = Arc::new(move |e| {
            if let Event::Toast(msg) = e {
                sink.lock().unwrap().push(msg);
            }
        });
        let address = SocketAddr::from(([127, 0, 0, 1], setup.host.port()));
        let stream = Stream::start(address, &setup.code, "view", (800, 800), 60.0, notify);
        wait(|| stream.take());
        // 切到第二块屏幕 (1600, 0, 800x600) 后立刻移动鼠标，坐标必须映射到第二块屏
        stream.remote().send(json!({"screen": 1}));
        stream.remote().send(json!({"m": [0.5, 0.5]}));
        wait(|| setup.log().iter().any(|a| matches!(a, Action::Move(x, _) if *x >= 1600)).then_some(()));
        // 模拟对方进入管理员窗口（UIPI 拦截）：点击后观影端必须立刻收到中文 Toast 提示
        setup.desktop.input_blocked.store(true, std::sync::atomic::Ordering::SeqCst);
        stream.remote().send(json!({"b": [1, true]}));
        wait(|| (!toasts.lock().unwrap().is_empty()).then_some(()));
    }
}
