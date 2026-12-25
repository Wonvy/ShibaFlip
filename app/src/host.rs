//! 被远程的一方：把画面发出去，并执行对方的键鼠操作。
use crate::desktop::{Desktop, Injector};
use crate::link::{self, Inlet, Outlet};
use crate::picture::Compressor;
use crate::{Event, Notify};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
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
            wanted.screen = number(screen, 0.0, 15.0)? as usize;
        }
        wanted.version += 1;
        *self.wanted.lock().unwrap() = wanted;
        Some(())
    }

    fn operate(&self, message: &Value, input: &mut dyn Injector, desktop: &dyn Desktop) -> Option<()> {
        if let Some(at) = message.get("m") {
            let (x, y) = (number(&at[0], 0.0, 1.0)?, number(&at[1], 0.0, 1.0)?);
            let areas = desktop.screens();
            let screen = self.wanted.lock().unwrap().screen;
            if let Some(area) = areas.get(screen.min(areas.len().saturating_sub(1))) {
                let along = |start: i32, length: i32, at: f64| start + (at * (length - 1) as f64).round() as i32;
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

    fn stream(&self, desktop: &dyn Desktop, fast: bool) {
        let (mut grabber, mut compressor) = (desktop.grabber(fast), Compressor::default());
        let (mut version, mut announced, mut blocked) = (0, None, false);
        let (mut areas, mut checked) = (vec![], Instant::now());
        while self.take_credit() {
            loop {
                if self.outlet.is_closed() {
                    return;
                }
                let started = Instant::now();
                if areas.is_empty() || checked.elapsed() > Duration::from_secs(2) {
                    (areas, checked) = (desktop.screens(), started); // 对方可能改了分辨率或插拔显示器
                }
                let wanted = *self.wanted.lock().unwrap();
                let screen = wanted.screen.min(areas.len().saturating_sub(1));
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
                    self.outlet.send(b'J', json!({"screen": screen, "screens": areas.len()}).to_string().as_bytes());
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
        // 配对码不对会在这里失败，对方什么也看不到
        let Ok((outlet, mut inlet)) = link::open(stream, &self.code, true, 65536) else { return };
        let Ok((b'J', first)) = inlet.receive() else { return };
        let Ok(first) = serde_json::from_slice::<Value>(&first) else { return };
        let operator = first["mode"] == "view"; // 其他的只能看小画面
        let session = Arc::new(Session {
            outlet: outlet.clone(),
            wanted: Mutex::new(Wanted { size: (1920, 1080), fps: 30.0, screen: 0, version: 0 }),
            credit: Mutex::new(CREDIT),
            ready: Condvar::new(),
        });
        if session.configure(&first).is_none() {
            return;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.sessions.lock().unwrap().insert(id, (outlet.clone(), operator));
        self.viewers();
        if self.stopping.load(Ordering::SeqCst) {
            outlet.close();
        }
        let (streamer, desktop) = (session.clone(), self.desktop.clone());
        let thread = thread::spawn(move || streamer.stream(&*desktop, operator));
        let mut input = self.desktop.injector();
        while self.handle(&session, &mut inlet, &mut *input, operator).is_some() {}
        input.release_all(); // 断线时松开所有按键，免得 Ctrl 之类一直按着
        outlet.close();
        session.ready.notify_all();
        let _ = thread.join();
        self.sessions.lock().unwrap().remove(&id);
        self.viewers();
    }

    fn handle(&self, session: &Session, inlet: &mut Inlet, input: &mut dyn Injector, operator: bool) -> Option<()> {
        let (kind, payload) = inlet.receive().ok()?;
        if kind == b'A' {
            let mut credit = session.credit.lock().unwrap();
            *credit = (*credit + 1).min(CREDIT);
            session.ready.notify_all();
        } else if kind == b'J' {
            let message: Value = serde_json::from_slice(&payload).ok()?;
            if message.get("size").is_some() || message.get("screen").is_some() {
                session.configure(&message)?;
            } else if operator {
                session.operate(&message, input, &*self.desktop)?;
            }
        }
        Some(())
    }
}

pub struct Host {
    shared: Arc<Shared>,
    address: SocketAddr,
}

impl Host {
    pub fn start(code: &str, desktop: Arc<dyn Desktop>, notify: Notify, address: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        let address = listener.local_addr()?;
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
        thread::spawn(move || {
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
        Ok(Self { shared, address })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        for (outlet, _) in self.shared.sessions.lock().unwrap().values() {
            outlet.close();
        }
        // 连自己一下，让等待连接的线程醒来并结束
        let ip = if self.address.ip().is_unspecified() { IpAddr::from([127, 0, 0, 1]) } else { self.address.ip() };
        let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, self.address.port()), Duration::from_millis(300));
    }
}
