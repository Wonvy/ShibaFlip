//! 观看的一方：接收画面，并把键鼠操作送过去。
use crate::link::{self, Outlet};
use crate::picture::{Patch, expand};
use crate::{Event, Notify, audio, clipboard, log};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connecting,
    Live,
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
    pub fn start(address: SocketAddr, code: &str, mode: &str, size: (u32, u32), fps: f64, notify: Notify) -> Self {
        Self::start_inner(address, code, mode, size, fps, None, false, notify)
    }

    /// 完整远程控制流：同时开启声音同步（可静音）和双向剪贴板/文件共享。
    pub fn start_view(address: SocketAddr, code: &str, size: (u32, u32), fps: f64, audio: bool, notify: Notify) -> Self {
        Self::start_inner(address, code, "view", size, fps, Some(audio), true, notify)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner(
        address: SocketAddr,
        code: &str,
        mode: &str,
        size: (u32, u32),
        fps: f64,
        audio: Option<bool>,
        clip: bool,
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
            audio_on: audio_on.clone(),
            clip: None,
            pending_drop: None,
        }));
        let mut first = json!({"mode": mode, "size": [size.0, size.1], "fps": fps});
        if let Some(on) = audio {
            first["audio"] = json!(on);
        }
        if clip {
            first["clip"] = json!(true);
        }
        let first = first.to_string();
        let (shared, code) = (inside.clone(), code.to_string());
        thread::spawn(move || {
            let _ = run(address, &code, &first, audio.is_some(), clip, &audio_on, &shared, &notify);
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

    pub fn state(&self) -> State {
        self.0.lock().unwrap().state
    }

    /// (正在看第几个屏幕, 一共几个)
    pub fn screen(&self) -> (usize, usize) {
        let inside = self.0.lock().unwrap();
        (inside.screen, inside.screens)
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

#[allow(clippy::too_many_arguments)]
fn run(
    address: SocketAddr,
    code: &str,
    first: &str,
    with_audio: bool,
    with_clip: bool,
    audio_on: &AtomicBool,
    shared: &Mutex<Inside>,
    notify: &Notify,
) -> Option<()> {
    log::info("viewer", format!("connecting to {address}"));
    let (outlet, mut inlet) = match link::connect(address, code, 64 << 20) {
        Ok(pair) => pair,
        Err(err) => {
            log::warn("viewer", format!("connect to {address} failed: {err}"));
            return None;
        }
    };
    log::info("viewer", format!("connected to {address}"));
    outlet.send(b'J', first.as_bytes());
    let player = with_audio.then(|| {
        let p = audio::Player::start();
        p.set_muted(!audio_on.load(Ordering::Relaxed));
        p
    });
    let clip = with_clip.then(|| {
        let n = notify.clone();
        Arc::new(clipboard::Sync::start(outlet.clone(), true, Arc::new(move |msg| n(Event::Toast(msg))), None))
    });
    let queued_drop = {
        let mut inside = shared.lock().unwrap();
        if inside.stopped {
            return None;
        }
        inside.outlet = Some(outlet);
        inside.clip = clip.clone();
        inside.pending_drop.take()
    };
    if let (Some((paths, drop_at)), Some(c)) = (queued_drop, &clip) {
        c.send_files(paths, drop_at);
    }
    loop {
        let (kind, payload) = inlet.receive().ok()?;
        match kind {
            b'F' => {
                let (width, height, patches) = expand(&payload)?;
                let mut inside = shared.lock().unwrap();
                if inside.size != (width, height) {
                    inside.size = (width, height);
                    inside.patches.clear(); // 旧尺寸的内容已经没用了
                }
                inside.patches.extend(patches);
                inside.frames += 1;
                inside.state = State::Live;
            }
            b'S' => {
                if let Some(player) = &player {
                    let muted = !audio_on.load(Ordering::Relaxed);
                    player.set_muted(muted);
                    if !muted {
                        player.push(&payload);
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
                let message: Value = serde_json::from_slice(&payload).ok()?;
                let mut inside = shared.lock().unwrap();
                if message["blocked"] == true {
                    inside.state = State::Blocked;
                } else {
                    inside.screen = message["screen"].as_u64()? as usize;
                    inside.screens = message["screens"].as_u64()? as usize;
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
}
