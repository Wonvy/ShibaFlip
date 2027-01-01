//! 界面。悬浮条是根窗口，其他窗口都附在它下面。
mod bar;
mod guide;
mod remote;
mod setup;
mod sort;
mod update;
mod window;

use eframe::egui::{self, Color32, Context, FontId, Pos2, Ui, ViewportId, vec2};
use shibaflip::device::{BoxEvent, Device};
use shibaflip::geometry::{Area, containing};
use shibaflip::keyboard;
use shibaflip::lan::{Info, Lan, Peer};
use shibaflip::lang::{self, t, tf};
use shibaflip::monitors::{Monitor, Monitors, SystemMonitors};
use shibaflip::settings::{Settings, ShortcutMod, Theme};
use shibaflip::switcher::{Hands, flip};
use shibaflip::viewer::{Stream, Target};
use shibaflip::{Event, Notify, Shortcut, autostart, clipboard, code, control, desktop, display, host, link, log, rdp, relay, tray, tunnel};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::Duration;

// 极简：只用黑、白、灰。ink 表示"这台电脑"和主要按钮
static DARK: AtomicBool = AtomicBool::new(false);

fn shade(light: u8, dark: u8) -> Color32 {
    Color32::from_gray(if DARK.load(Ordering::Relaxed) { dark } else { light })
}
fn paper() -> Color32 {
    shade(0xFF, 0x1B)
}
fn soft() -> Color32 {
    shade(0xF3, 0x2A)
}
fn ink() -> Color32 {
    shade(0x1A, 0xEE)
}
fn muted() -> Color32 {
    shade(0x76, 0x99)
}
const ALERT: Color32 = Color32::from_rgb(0xD0, 0x30, 0x30);

static ICON: LazyLock<Arc<egui::IconData>> = LazyLock::new(|| {
    // Mac 用软件包里带圆角的图标
    Arc::new(if cfg!(target_os = "macos") { Default::default() } else { icon() })
});

struct Parts {
    device: Arc<Device>,
    monitors: Arc<dyn Monitors>,
    lan: Option<Arc<Lan>>,
}

impl Hands for Parts {
    fn box_connected(&self) -> bool {
        self.device.is_connected()
    }
    fn move_box(&self, side: &str) {
        self.device.switch(side);
    }
    fn move_monitors(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
        self.monitors.apply(targets)
    }
    fn tell_others(&self, side: &str) -> Option<usize> {
        self.lan.as_ref().map(|lan| {
            lan.flip(side);
            lan.peers()
        })
    }
}

struct App {
    settings: Settings,
    path: PathBuf,
    notify: Notify,
    events: Receiver<Event>,
    device: Arc<Device>,
    monitors: Arc<dyn Monitors>,
    lan: Option<Arc<Lan>>,
    host: Option<host::Host>,
    relay: Option<relay::Relay>,
    relay_peers: BTreeMap<String, relay::RelayPeer>,
    relay_status: relay::RelayStatus,
    tunnel: Option<tunnel::Tunnel>,
    tunnel_state: tunnel::TunnelState,
    #[cfg(any(windows, target_os = "macos"))]
    hook: keyboard::Hook,
    #[cfg(any(windows, target_os = "macos"))]
    shortcuts: keyboard::Shortcuts,
    _tray: tray::Tray,
    rdp_probe: rdp::Probe,
    rdp_online: BTreeMap<String, bool>,
    transfer: Option<clipboard::TransferProgress>,
    autostart: bool,
    /// 本机显示器列表及当前选中的分辨率切换目标。
    displays: Vec<display::DisplayInfo>,
    display_pick: usize,
    /// 切换分辨率后的 15 秒自动恢复防黑屏保护状态。
    pending_revert: Option<PendingRevert>,
    /// 盒子上各台电脑有没有电。
    power: BTreeMap<String, bool>,
    /// 局域网里的其他电脑。
    places: BTreeMap<String, Peer>,
    scanned: Vec<Monitor>,
    busy: bool,
    status: String,
    operating: usize,
    watching: usize,
    main_open: bool,
    draft: Option<setup::Draft>,
    bar: bar::Bar,
    view: Option<remote::View>,
    rdp: rdp::Sessions,
    previews: window::Previews,
    cards: sort::Sort,
    columns: sort::Sort,
    updates: update::Updates,
    guide: Option<guide::Guide>,
    languages: Vec<String>,
}

struct PendingRevert {
    display_id: String,
    previous: display::DisplayMode,
    applied: display::DisplayMode,
    deadline: std::time::Instant,
}

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: bar::builder().with_inner_size(vec2(60.0, 26.0)),
        // 几个窗口轮流等显示器刷新会互相拖慢；只在有变化时才重画，所以不需要等
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: false, ..Default::default() },
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("ShibaFlip", options, Box::new(|creation| Ok(Box::new(App::new(&creation.egui_ctx)))))
}

impl App {
    fn new(ctx: &Context) -> Self {
        style(ctx);
        let (sender, events) = channel();
        let (sender, wake) = (Mutex::new(sender), ctx.clone());
        let notify: Notify = Arc::new(move |event| {
            let _ = sender.lock().unwrap().send(event);
            wake.request_repaint_of(ViewportId::ROOT);
        });
        let path = Settings::default_path();
        let settings = Settings::load(&path);
        log::info(
            "app",
            format!(
                "config loaded: path={} this_pc={} count={} remote={} strong_code={} known={:?} inputs={}",
                path.display(),
                settings.this_pc,
                settings.count,
                settings.remote,
                code::is_strong(&settings.lan_code),
                settings.known,
                settings.inputs.len()
            ),
        );
        let ifaces: Vec<String> = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|c| match c.addr {
                if_addrs::IfAddr::V4(ref v4) if !c.is_loopback() => {
                    Some(format!("{}={} (bcast={:?})", c.name, v4.ip, v4.broadcast))
                }
                _ => None,
            })
            .collect();
        log::info("net", format!("ipv4 interfaces: [{}]", ifaces.join(", ")));
        let initial_mod = settings.shortcut_mod;
        #[cfg(any(windows, target_os = "macos"))]
        let shortcuts = keyboard::start_shortcuts(notify.clone(), initial_mod);
        #[cfg(any(windows, target_os = "macos"))]
        let hook = {
            let h = keyboard::Hook::start(notify.clone());
            h.set_shortcut_mod(initial_mod);
            h
        };
        let _ = initial_mod;
        let _tray = tray::Tray::start(notify.clone());
        let rdp_probe = rdp::Probe::start(notify.clone());
        let mut app = Self {
            main_open: !settings.bar_shown,
            device: Arc::new(Device::start(notify.clone())),
            monitors: Arc::new(SystemMonitors),
            #[cfg(any(windows, target_os = "macos"))]
            hook,
            #[cfg(any(windows, target_os = "macos"))]
            shortcuts,
            _tray,
            rdp_probe,
            rdp_online: BTreeMap::new(),
            transfer: None,
            autostart: autostart::is_enabled(),
            displays: display::list(),
            display_pick: 0,
            pending_revert: None,
            settings,
            path,
            events,
            lan: None,
            host: None,
            relay: None,
            relay_peers: BTreeMap::new(),
            relay_status: relay::RelayStatus::Off,
            tunnel: None,
            tunnel_state: tunnel::TunnelState::Off,
            power: BTreeMap::new(),
            places: BTreeMap::new(),
            scanned: vec![],
            busy: false,
            status: String::new(),
            operating: 0,
            watching: 0,
            draft: None,
            bar: Default::default(),
            view: None,
            rdp: Default::default(),
            previews: Default::default(),
            cards: Default::default(),
            columns: Default::default(),
            updates: Default::default(),
            guide: None,
            languages: imported_names(),
            notify,
        };
        let _ = control::listen(control::PORT, app.notify.clone()); // 端口被占用时只影响命令行切换
        app.start_lan();
        app.scan();
        app.show_theme(ctx);
        #[cfg(target_os = "macos")]
        desktop::mac::watch_mouse(app.notify.clone());
        if !app.settings.guided {
            app.open_guide(ctx);
        }
        let notify = app.notify.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(5));
            loop {
                notify(Event::UpdateDue);
                thread::sleep(Duration::from_secs(24 * 3600));
            }
        });
        app
    }

    fn say(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    fn save(&mut self) {
        self.sync_rdp_probe();
        if let Err(error) = self.settings.save(&self.path) {
            self.say(tf("设置保存失败：{}", &[&error]));
        }
    }

    fn sync_rdp_probe(&self) {
        let mut map = BTreeMap::new();
        for (side, raw) in &self.settings.endpoints {
            if *side != self.settings.this_pc
                && !self.settings.hidden.contains(side)
                && let Some(target) = rdp::parse(raw)
            {
                map.insert(side.clone(), target.address);
            }
        }
        self.rdp_probe.set_targets(map);
    }

    fn set_shortcut_mod(&mut self, mods: ShortcutMod) {
        self.settings.shortcut_mod = mods;
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.hook.set_shortcut_mod(mods);
            self.shortcuts.set_mod(mods);
        }
        self.save();
    }

    fn start_lan(&mut self) {
        if let Some(tunnel) = self.tunnel.take() {
            tunnel.stop();
        }
        self.tunnel_state = tunnel::TunnelState::Off;
        if let Some(relay) = self.relay.take() {
            relay.stop();
        }
        self.relay_peers.clear();
        self.relay_status = relay::RelayStatus::Off;
        if let Some(lan) = self.lan.take() {
            lan.stop();
        }
        self.host = None; // 先放开端口
        self.places.clear();
        self.sync_rdp_probe();
        let pair_code = self.settings.lan_code.clone();
        log::info(
            "app",
            format!(
                "start_lan: this_pc={} count={} remote={} strong_code={} relay_set={} endpoints={} tunnel={} known={:?}",
                self.settings.this_pc,
                self.settings.count,
                self.settings.remote,
                code::is_strong(&pair_code),
                !self.settings.relay.is_empty(),
                self.settings.endpoints.len(),
                self.settings.tunnel,
                self.settings.known
            ),
        );
        if let Some(desktop) = desktop::current().filter(|_| self.settings.remote && code::is_strong(&pair_code)) {
            let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, link::PORT));
            match host::Host::start(&pair_code, desktop, self.notify.clone(), address) {
                Ok(host) => self.host = Some(host),
                Err(error) => {
                    log::error("host", format!("failed to start on {address}: {error}"));
                    self.say(tf("远程没有启动：{}", &[&error]));
                }
            }
        }
        if !pair_code.is_empty() {
            let info = Info {
                side: self.settings.this_pc.clone(),
                port: self.host.as_ref().map_or(0, |h| h.port()),
                place: self.settings.place,
                name: self.settings.my_name(),
                known: self.settings.known.clone(),
            };
            match Lan::start(&pair_code, info, self.notify.clone()) {
                Ok(lan) => self.lan = Some(lan),
                Err(error) => {
                    log::error("lan", format!("failed to start on udp {}: {error}", shibaflip::lan::PORT));
                    self.say(tf("局域网联动没有启动：{}", &[&error]));
                }
            }
        }
        if !self.settings.relay.is_empty() && code::is_strong(&pair_code) {
            let incoming = self.host.as_ref().map(|h| h.incoming_handler());
            self.relay = relay::Relay::start(
                &self.settings.relay,
                &pair_code,
                self.settings.this_pc.clone(),
                self.settings.my_name(),
                self.host.is_some(),
                self.notify.clone(),
                incoming,
            );
        }
        if self.settings.tunnel {
            self.start_tunnel();
        }
    }

    fn start_tunnel(&mut self) {
        if let Some(old) = self.tunnel.take() {
            old.stop();
        }
        let Some(host) = &self.host else {
            self.tunnel_state = tunnel::TunnelState::Off;
            return;
        };
        match tunnel::Tunnel::start(host.port(), self.notify.clone()) {
            Ok(t) => self.tunnel = Some(t),
            Err(err) => {
                log::warn("tunnel", format!("start failed: {err}"));
                self.tunnel_state = tunnel::TunnelState::Error(err);
            }
        }
    }

    fn stop_tunnel(&mut self) {
        if let Some(old) = self.tunnel.take() {
            old.stop();
        }
        self.tunnel_state = tunnel::TunnelState::Off;
    }

    fn probe_relay(&self, raw: String) {
        let notify = self.notify.clone();
        thread::spawn(move || notify(Event::RelayProbe(relay::probe(&raw))));
    }

    fn scan(&self) {
        let (monitors, notify) = (self.monitors.clone(), self.notify.clone());
        thread::spawn(move || notify(Event::Monitors(monitors.scan())));
    }

    /// 眼前显示的是哪台电脑：正在看远程或 RDP 窗口时是对方，否则是本机。
    fn shown(&mut self) -> String {
        if let Some(view) = &self.view {
            view.side.clone()
        } else if let Some(side) = self.rdp.active() {
            side
        } else {
            self.settings.this_pc.clone()
        }
    }

    /// 解析连接目标（严格局域网优先：同局域网默认 0 延迟直连；不在局域网时再回退公网地址或云中继）。
    fn reach(&self, side: &str) -> Result<Target, &'static str> {
        if !code::is_strong(&self.settings.lan_code) {
            return Err(t("还没有连接电脑，点一下开始"));
        }
        // 1. 局域网默认优先本地直连
        if let Some(peer) = self.places.get(side) {
            if peer.address.port() == 0 {
                return Err(t("对方没有允许远程，请在那台电脑的设置里勾选"));
            }
            return Ok(Target::Direct(peer.address));
        }
        // 2. 已配置的直连/cloudflared 隧道地址
        if let Some(addr) = self.settings.endpoints.get(side).filter(|s| !s.trim().is_empty()) {
            return Ok(Target::Address(addr.trim().to_string()));
        }
        // 3. 类 RustDesk 云中继在线设备
        if let Some(peer) = self.relay_peers.get(side) {
            if !peer.remote {
                return Err(t("对方没有允许远程，请在那台电脑的设置里勾选"));
            }
            if let Some(relay) = &self.relay {
                return Ok(Target::Relay { side: side.to_string(), dialer: relay.dialer() });
            }
        }
        if !self.settings.relay.is_empty() || !self.settings.endpoints.is_empty() {
            Err(t("离线。请检查局域网或中继/隧道设置"))
        } else {
            Err(t("离线。那台电脑要开着 ShibaFlip，并连着同一个路由器"))
        }
    }

    /// 如果这台电脑的远程地址填了 `rdp://...`，返回解析后的 RDP 目标。
    fn rdp_target(&self, side: &str) -> Option<rdp::RdpTarget> {
        self.settings.endpoints.get(side).and_then(|raw| rdp::parse(raw))
    }

    /// 该电脑当前是否在线/可连接（用于悬浮条和主窗口卡片的在线/断开红色提示）。
    fn is_side_online(&self, side: &str) -> bool {
        if side == self.settings.this_pc {
            return true;
        }
        if self.places.get(side).is_some_and(|p| p.address.port() != 0) {
            return true;
        }
        if self.relay_peers.get(side).is_some_and(|p| p.remote) {
            return true;
        }
        if let Some(raw) = self.settings.endpoints.get(side).filter(|s| !s.trim().is_empty()) {
            if rdp::parse(raw).is_some() {
                return self.rdp_online.get(side).copied().unwrap_or(true);
            }
            return true;
        }
        if !self.settings.targets(side).is_empty() {
            return true;
        }
        self.device.is_connected() && self.power.get(side) == Some(&true)
    }

    /// 目标电脑是否可通过公网远程（中继在线或已配置远程地址），且当前不在局域网里。
    fn remote_only_kind(&self, side: &str) -> Option<bool> {
        if side == self.settings.this_pc || self.places.contains_key(side) || !code::is_strong(&self.settings.lan_code) {
            return None;
        }
        if self.settings.endpoints.get(side).is_some_and(|s| !s.trim().is_empty()) {
            return Some(false); // 显式配置了隧道/公网地址
        }
        if self.relay_peers.get(side).is_some_and(|p| p.remote) {
            return Some(true); // 中继实时在线
        }
        None
    }

    /// 点击或快捷键：给它设过显示器接口，或接着盒子，就真的切过去；否则看远程画面。
    fn go(&mut self, side: &str, ctx: &Context) {
        let home = side == self.settings.this_pc;
        let targets = self.settings.targets(side);
        log::info(
            "ui",
            format!(
                "go({side}): home={home} ddc_targets={} box={} places={:?}",
                targets.len(),
                self.device.is_connected(),
                self.places.keys().collect::<Vec<_>>()
            ),
        );
        if home {
            self.close_view();
            self.rdp.hide_all();
        } else if !targets.is_empty() || (self.device.is_connected() && self.power.contains_key(side)) {
            self.close_view();
            self.rdp.hide_all();
            self.flip(side, true);
        } else {
            self.look(side, ctx);
        }
    }

    /// 断开与某台电脑的当前远程画面、RDP 会话与实时预览（不删除卡片）。
    fn disconnect_side(&mut self, side: &str) {
        if self.view.as_ref().is_some_and(|v| v.side == side) {
            self.close_view();
        }
        self.rdp.close(side);
        self.previews.drop_remote(side);
        let name = self.settings.name(side);
        self.say(tf("已断开与 {} 的连接", &[&name]));
    }

    /// 删除一台电脑卡片，并阻止局域网/中继心跳把它自动加回来（重新配对或点“＋”时恢复）。
    fn remove_side(&mut self, side: &str) {
        let name = self.settings.name(side);
        if self.view.as_ref().is_some_and(|v| v.side == side) {
            self.close_view();
        }
        self.rdp.close(side);
        self.previews.drop_remote(side);
        self.places.remove(side);
        self.relay_peers.remove(side);
        if self.settings.remove_side(side) {
            self.save();
            self.draft = None;
            self.bar.settle();
            self.say(tf("已删除 {}", &[&name]));
        }
    }

    /// 清空配对码并断开全部局域网/公网联动，方便重新配对。
    fn unpair_all(&mut self) {
        self.close_view();
        self.previews.clear();
        self.settings.lan_code.clear();
        self.settings.known.clear();
        self.settings.hidden.clear();
        self.settings.remote = false;
        self.save();
        self.draft = None;
        self.start_lan();
        self.bar.settle();
        self.say(t("已断开配对"));
    }

    /// 全屏或窗口显示那台电脑，并用本机键鼠操作它（支持 ShibaFlip 局域网/公网协议与 rdp:// 一键直连/切换隐藏）。
    fn look(&mut self, side: &str, ctx: &Context) {
        if side == self.settings.this_pc {
            self.close_view();
            self.rdp.hide_all();
            return;
        }
        // rdp:// 地址无需配对码，直接拉起系统 RDP 引擎（复用已保存凭据、跳过配置弹窗；再点一次最小化隐藏）
        if let Some(target) = self.rdp_target(side)
            && !self.places.contains_key(side)
        {
            self.close_view();
            let full = self.settings.prefers_full(side, true);
            let area = self.bar_area(ctx);
            let win_w = ((area.width as f32 * 0.72).min(1280.0) as u32).max(800);
            let win_h = ((area.height as f32 * 0.72).min(760.0) as u32).max(600);
            match self.rdp.open(side, &target, full, (win_w, win_h)) {
                Ok(true) => self.say(tf("已打开 RDP：{}", &[&target.address])),
                Ok(false) => self.say(""),
                Err(err) => {
                    let text = format!("{}: {err}", self.settings.name(side));
                    self.bar.hint(&text);
                    self.say(text);
                }
            }
            return;
        }
        // 已打开这台电脑的窗口模式时，再次点击可一键收起隐藏
        if self.view.as_ref().is_some_and(|v| v.side == side) {
            self.close_view();
            return;
        }
        if !code::is_strong(&self.settings.lan_code) {
            return self.open_guide(ctx);
        }
        self.rdp.hide_all();
        match self.reach(side) {
            Err(reason) => {
                log::warn("ui", format!("look({side}) unreachable: {reason} (lan_active={}, places={:?})", self.lan.is_some(), self.places));
                let text = format!("{}: {reason}", self.settings.name(side));
                self.bar.hint(&text);
                self.say(text);
            }
            Ok(target) if self.view.as_ref().is_none_or(|v| v.side != side) => {
                log::info("ui", format!("look({side}) opening remote view via {}", target.describe()));
                let area = self.bar_area(ctx);
                self.open_view(side, target, area, ctx);
            }
            Ok(_) => {}
        }
    }

    fn flip(&mut self, side: &str, relay: bool) {
        if self.busy {
            return;
        }
        if !self.settings.sides().iter().any(|s| s == side) {
            return self.say(tf("设置里只有 {} 台电脑，还没有添加 {}", &[&self.settings.count, &side]));
        }
        self.busy = true;
        self.say(t("正在切换…"));
        let parts = Parts { device: self.device.clone(), monitors: self.monitors.clone(), lan: self.lan.clone() };
        let (settings, power, side) = (self.settings.clone(), self.power.clone(), side.to_string());
        let notify = self.notify.clone();
        thread::spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| flip(&settings, &power, &parts, &side, relay));
            notify(Event::Done(std::panic::catch_unwind(work).unwrap_or_else(|_| t("切换失败").into())));
        });
    }

    /// 设置窗口开着时，也显示在那里。
    fn note(&mut self, text: String) {
        if let Some(draft) = &mut self.draft {
            draft.set_note(text.clone());
        }
        self.say(text);
    }

    fn show_theme(&self, ctx: &Context) {
        ctx.set_theme(match self.settings.theme {
            Theme::Auto => egui::ThemePreference::System,
            Theme::Light => egui::ThemePreference::Light,
            Theme::Dark => egui::ThemePreference::Dark,
        });
    }

    fn set_language(&mut self, choice: String) {
        lang::choose(&choice, &lang::folder());
        self.settings.language = choice;
        self.status.clear();
        self.save();
        if let Some(draft) = &mut self.draft {
            draft.hint = String::new();
        }
    }

    fn refresh_displays(&mut self) {
        self.displays = display::list();
        if self.display_pick >= self.displays.len() {
            self.display_pick = 0;
        }
    }

    fn switch_display_mode(&mut self, display_id: &str, width: u32, height: u32, ctx: &Context) {
        let previous = self.displays.iter().find(|d| d.id == display_id).map(|d| d.current);
        match display::set_mode(display_id, width, height) {
            Ok(mode) => {
                self.refresh_displays();
                self.bar.settle();
                let msg = tf("已切换分辨率：{}", &[&mode.detail()]);
                self.say(msg.clone());
                if let Some(prev) = previous
                    && (prev.width != mode.width || prev.height != mode.height)
                {
                    self.pending_revert = Some(PendingRevert {
                        display_id: display_id.to_string(),
                        previous: prev,
                        applied: mode,
                        deadline: std::time::Instant::now() + Duration::from_secs(15),
                    });
                } else {
                    self.pending_revert = None;
                }
                ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint_of(ViewportId::ROOT);
            }
            Err(err) => {
                let msg = tf("切换分辨率失败：{}", &[&err]);
                self.say(msg.clone());
                if !self.main_open && self.settings.bar_shown {
                    self.bar.hint(&msg);
                }
            }
        }
    }

    fn revert_pending_display(&mut self, ctx: &Context) {
        let Some(pending) = self.pending_revert.take() else { return };
        let _ = display::set_mode(&pending.display_id, pending.previous.width, pending.previous.height);
        self.refresh_displays();
        self.bar.settle();
        let msg = tf("已恢复原分辨率：{}", &[&pending.previous.detail()]);
        self.say(msg.clone());
        if !self.main_open && self.settings.bar_shown {
            self.bar.hint(&msg);
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn tick_pending_revert(&mut self, ctx: &Context) {
        if let Some(pending) = &self.pending_revert {
            if std::time::Instant::now() >= pending.deadline {
                self.revert_pending_display(ctx);
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    /// 切换分辨率后的 15 秒安全确认胶囊：不点“保留”则在 15 秒后自动恢复原分辨率，彻底杜绝黑屏。
    fn revert_window(&mut self, ctx: &Context) {
        self.tick_pending_revert(ctx);
        let Some(pending) = self.pending_revert.as_ref() else { return };
        let secs = pending.deadline.saturating_duration_since(std::time::Instant::now()).as_secs().max(1);
        let label = tf("已切换为 {}（{}秒后自动恢复）", &[&pending.applied.label(), &secs]);
        let size = vec2(336.0, 44.0);
        let area = self.bar_area(ctx);
        let scale = unit(ctx);
        let x = area.x + ((area.width as f32 - size.x * scale) / 2.0).max(0.0) as i32;
        let y = area.y + (44.0 * scale) as i32;
        let corner = Pos2::new(x as f32, y as f32) / scale;
        let builder = floating("ShibaFlip-revert").with_inner_size(size).with_position(corner);
        let mut keep_new = false;
        let mut revert_now = false;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("display-revert"), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            put_at(&ctx, x, y);
            egui::Frame::new()
                .fill(paper())
                .stroke((1.0, shade(0xD8, 0x3A)))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    ui.horizontal_centered(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&label).size(12.0)).truncate());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new(t("保留")).size(12.0).color(paper()))
                                        .fill(ink())
                                        .corner_radius(6.0)
                                        .min_size(vec2(48.0, 26.0)),
                                )
                                .clicked()
                            {
                                keep_new = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(egui::RichText::new(t("恢复")).size(12.0).color(ALERT))
                                        .frame_when_inactive(false)
                                        .min_size(vec2(44.0, 26.0)),
                                )
                                .clicked()
                            {
                                revert_now = true;
                            }
                        });
                    });
                });
            ctx.request_repaint_after(Duration::from_millis(250));
        });
        if keep_new {
            self.pending_revert = None;
            ctx.request_repaint();
        } else if revert_now {
            self.revert_pending_display(ctx);
        }
    }

    fn show_bar(&mut self, on: bool, ctx: &Context) {
        if on {
            self.reveal_bar(ctx);
            self.say(t("悬浮条已显示"));
        } else {
            self.settings.bar_shown = false;
            self.main_open = true; // 两个都看不见的话，就没有地方可以点了
            self.bar.mark_hidden();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
            self.save();
            self.say(t("悬浮条已隐藏"));
        }
    }

    /// 智能切换悬浮条：如果当前隐藏、自动收起或漂到了屏幕外，优先立刻找回并显示在可见屏幕最前；已经在眼前可见时再隐藏。
    fn toggle_or_rescue_bar(&mut self, ctx: &Context) {
        if self.is_bar_lost(ctx) {
            self.show_bar(true, ctx);
        } else {
            self.show_bar(false, ctx);
        }
    }

    fn handle(&mut self, event: Event, ctx: &Context) {
        match event {
            Event::Redraw => {}
            Event::Toast(text) => self.toast(text),
            Event::RdpStatus(map) => self.rdp_online = map,
            Event::Transfer(prog) => {
                self.transfer = prog.active.then_some(prog);
            }
            Event::Tray(action) => match action {
                tray::TrayAction::ShowMain => self.show_main(ctx),
                tray::TrayAction::ShowBar => self.show_bar(true, ctx),
                tray::TrayAction::HideBar => self.show_bar(false, ctx),
                tray::TrayAction::SetResolution(id, w, h) => self.switch_display_mode(&id, w, h, ctx),
                tray::TrayAction::OpenSetup => self.open_setup(ctx),
                tray::TrayAction::Quit => {
                    self.close_view();
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::Close);
                }
            },
            Event::Flip(side) => self.flip(&side, true),
            Event::LanFlip(side) => self.flip(&side, false),
            Event::Show => {
                self.show_main(ctx);
                if self.settings.bar_shown && self.is_bar_lost(ctx) {
                    self.reveal_bar(ctx);
                }
            }
            Event::Say(text) => self.say(text),
            Event::Note(text) => self.note(text),
            Event::Shortcut(Shortcut::Number(0)) => self.toggle_or_rescue_bar(ctx),
            Event::Shortcut(Shortcut::Number(number)) => {
                if let Some(side) = self.settings.ordered().get(number as usize - 1) {
                    self.go(side, ctx);
                }
            }
            Event::Shortcut(Shortcut::Full) => self.set_full(!self.is_view_full()),
            Event::Shortcut(Shortcut::NextScreen) => self.next_screen(ctx),
            Event::Done(text) => {
                self.busy = false;
                if !text.is_empty() {
                    self.bar.hint(&text);
                }
                self.say(text);
            }
            Event::Peers(0) => self.say(t("局域网里暂时没有其他电脑")),
            Event::Peers(count) => self.say(tf("局域网里有 {} 台电脑在联动", &[&count])),
            Event::Sides(places) => {
                self.meet_places(places);
            }
            Event::RelayPeers(mut peers) => {
                peers.retain(|side, _| !self.settings.hidden.contains(side));
                let mut changed = false;
                for (side, peer) in &peers {
                    if !peer.name.is_empty() && !self.settings.names.contains_key(side) {
                        self.settings.names.insert(side.clone(), peer.name.clone());
                        changed = true;
                    }
                }
                let need = self.settings.fit_count(peers.keys());
                if need > self.settings.count {
                    self.settings.count = need;
                    self.bar.settle();
                    changed = true;
                }
                self.relay_peers = peers;
                if changed {
                    self.save();
                }
            }
            Event::RelayStatus(status) => {
                self.relay_status = status;
            }
            Event::RelayProbe(Ok(())) => self.note(t("中继连接正常").into()),
            Event::RelayProbe(Err(err)) => self.note(tf("中继测试失败：{}", &[&err])),
            Event::Tunnel(state) => {
                self.tunnel_state = state;
            }
            Event::Clash => self.change_side(),
            Event::WrongClock => self.say(t("有一台电脑的时间不准，请把两台的时钟都设成自动对时")),
            Event::Paired(result) => self.paired(result, ctx),
            Event::Place(place) => {
                if self.settings.accept_place(place) {
                    if let Some(lan) = &self.lan {
                        lan.update(|info| info.place = Some(place));
                    }
                    self.save();
                    self.bar.settle();
                }
            }
            Event::Viewers(operating, watching) => {
                if operating != self.operating {
                    self.say(if operating > 0 { t("有电脑正在操作本机") } else { "" });
                }
                (self.operating, self.watching) = (operating, watching);
            }
            Event::Operating(peer_ip, peer_side) => {
                // 对方正在操作本机时，如果本机恰好开着对方的远程窗口，立即关掉避免互相嵌套和键盘钩子打架
                let matches = self.view.as_ref().is_some_and(|v| {
                    peer_ip.is_some_and(|ip| v.peer_ip == Some(ip))
                        || peer_side.as_deref() == Some(v.side.as_str())
                });
                if matches {
                    let side = self.view.as_ref().unwrap().side.clone();
                    log::warn("ui", format!("auto-closing remote view of {side} to prevent mutual nesting"));
                    self.close_view();
                }
            }
            Event::Monitors(Err(error)) => self.say(tf("读取显示器失败：{}", &[&error])),
            Event::Monitors(Ok(found)) => {
                let usable = found.iter().filter(|m| m.current.is_some()).count();
                self.scanned = found;
                if let Some(draft) = &mut self.draft {
                    draft.fill(&self.scanned);
                }
                if !self.device.is_connected() && usable > 0 {
                    self.say(tf("找到 {} 台可切换的显示器", &[&usable]));
                }
            }
            Event::UpdateDue if self.settings.auto_update => self.check_update(false),
            Event::UpdateDue => {}
            Event::Update(result, asked) => self.update_checked(result, asked),
            Event::Progress(share) => self.updates.progress(share),
            Event::Installed(result) => self.update_installed(result, ctx),
            Event::AdBanner(result) => self.ad_banner_loaded(result, ctx),
            Event::Language(Ok(name)) => {
                self.languages = imported_names();
                self.set_language(name);
            }
            Event::Language(Err(error)) => {
                let text = tf("语言没有导入：{}", &[&error]);
                self.note(text);
            }
            Event::Box(event) => self.handle_box(event),
        }
    }

    fn handle_box(&mut self, event: BoxEvent) {
        match event {
            BoxEvent::Connected => self.say(t("盒子已连接")),
            BoxEvent::Disconnected => self.say(t("盒子不在这台电脑上（可能已切走）")),
            BoxEvent::Request(side) => self.flip(&side, true),
            BoxEvent::Switched(_) => {}
            BoxEvent::Error(text) if text == "NOPOWER" => self.say(t("目标电脑没有通电或没接线")),
            BoxEvent::Error(text) => self.say(tf("盒子报错：{}", &[&text])),
            BoxEvent::State(active, power) => {
                self.power = power;
                // 能和盒子说话的，一定是当前接通的那台，所以可以自动认出自己是哪一台
                if active != self.settings.this_pc {
                    let number = (active.as_bytes()[0] - b'A') as usize + 1;
                    self.settings.count = self.settings.count.max(number);
                    self.settings.this_pc = active.clone();
                    self.save();
                    self.bar.settle();
                    if let Some(lan) = &self.lan {
                        lan.update(|info| info.side = active);
                    }
                }
            }
        }
    }

    /// 悬浮条所在的那台显示器可用工作区，用真实像素表示（Windows 自动避开任务栏/侧边栏，Mac 自动避开菜单栏与刘海）。
    fn bar_area(&self, ctx: &Context) -> Area {
        let (x, y) = self.settings.bar_at.unwrap_or_default();
        let mut areas = desktop::work_screens();
        if areas.is_empty() {
            areas = desktop::screens();
        }
        containing(&areas, x, y).unwrap_or_else(|| {
            let size = ctx.input_for(ViewportId::ROOT, |i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
            let size = size * unit(ctx);
            Area::new(0, 0, size.x as i32, size.y as i32)
        })
    }

    fn peek(&self, side: &str, size: (u32, u32)) -> Result<Stream, &'static str> {
        if self.rdp_target(side).is_some() && !self.places.contains_key(side) {
            return Err(t("RDP 远程，点击直接连接"));
        }
        match self.reach(side)? {
            Target::Direct(address) => {
                Ok(Stream::start(address, &self.settings.lan_code, "peek", size, 8.0, self.notify.clone()))
            }
            Target::Address(_) | Target::Relay { .. } => Err(t("公网远程，点击卡片直接连接")),
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event, ctx);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
        }
        self.tick_pending_revert(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        DARK.store(ctx.theme() == egui::Theme::Dark, Ordering::Relaxed);
        self.bar_ui(ui, frame);
        self.revert_window(&ctx);
        self.view_window(&ctx);
        self.main_window(&ctx);
        self.setup_window(&ctx);
        self.guide_window(&ctx);
        self.update_window(&ctx);
    }
}

fn style(ctx: &Context) {
    for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
        let shade = |light: u8, night: u8| Color32::from_gray(if dark { night } else { light });
        ctx.style_mut_of(theme, |style| {
            let visuals = &mut style.visuals;
            (visuals.panel_fill, visuals.window_fill) = (shade(0xFF, 0x1B), shade(0xFF, 0x22));
            visuals.extreme_bg_color = shade(0xF3, 0x2A);
            visuals.override_text_color = Some(shade(0x1A, 0xEE));
            visuals.selection.bg_fill = shade(0xD8, 0x4C);
            visuals.selection.stroke.color = shade(0x1A, 0xEE);
            visuals.text_cursor.stroke.color = shade(0x1A, 0xEE);
            visuals.popup_shadow = egui::Shadow::NONE;
            let widgets = &mut visuals.widgets;
            for (state, light, night) in [
                (&mut widgets.inactive, 0xF3, 0x2A),
                (&mut widgets.hovered, 0xE8, 0x36),
                (&mut widgets.active, 0xDC, 0x42),
                (&mut widgets.open, 0xE8, 0x36),
            ] {
                (state.bg_fill, state.weak_bg_fill) = (shade(light, night), shade(light, night));
                state.bg_stroke = egui::Stroke::NONE;
                state.fg_stroke.color = shade(0x1A, 0xEE);
                state.corner_radius = 6.into();
                state.expansion = 0.0;
            }
            style.spacing.button_padding = vec2(12.0, 5.0);
            style.spacing.item_spacing = vec2(8.0, 8.0);
            // 极简细圆角浮动滚动条（透明轨道 + 低饱和度半透明胶囊滑块 + 柔和边缘渐隐）
            style.spacing.scroll = egui::style::ScrollStyle {
                floating: true,
                bar_width: 6.0,
                floating_width: 4.0,
                floating_allocated_width: 0.0,
                handle_min_length: 28.0,
                bar_inner_margin: 4.0,
                bar_outer_margin: 2.0,
                foreground_color: true,
                dormant_background_opacity: 0.0,
                active_background_opacity: 0.0,
                interact_background_opacity: 0.0,
                dormant_handle_opacity: 0.16,
                active_handle_opacity: 0.32,
                interact_handle_opacity: 0.54,
                fade: egui::style::ScrollFadeStyle { strength: 0.25, size: 14.0 },
                ..Default::default()
            };
            for font in style.text_styles.values_mut() {
                *font = FontId::proportional(13.0);
            }
        });
    }
}

/// 从编译时打包的图标读取窗口图标。
fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!(concat!(env!("OUT_DIR"), "/icon.png"))).expect("invalid icon")
}

/// 没有边框、一直在最前的小窗口。
fn floating(title: &str) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_icon(ICON.clone())
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top()
        .with_taskbar(false)
}

/// 界面的一点等于桌面坐标的几格。Windows 的桌面用真实像素，Mac 的桌面本来就按点算。
fn unit(ctx: &Context) -> f32 {
    if cfg!(target_os = "macos") { 1.0 } else { ctx.pixels_per_point() }
}

/// 鼠标在当前窗口里的位置，不在里面时为 None。Mac 不告诉没有激活的窗口鼠标在哪，所以自己算。
fn mouse(ctx: &Context) -> Option<Pos2> {
    let area = ctx.input(|i| i.viewport_rect());
    let spot = if cfg!(target_os = "macos") {
        let corner = ctx.input(|i| i.viewport().outer_rect)?.min;
        desktop::cursor().map(|(x, y)| Pos2::new(x as f32 + 0.5, y as f32 + 0.5) - corner.to_vec2())
    } else {
        ctx.input(|i| i.pointer.latest_pos())
    };
    spot.filter(|p| area.contains(*p))
}

fn imported_names() -> Vec<String> {
    lang::imported(&lang::folder()).into_iter().map(|p| p.name).collect()
}

/// 刚出现时从 0 平滑地变到 1。
fn appear(ctx: &Context, since: std::time::Instant) -> f32 {
    let share = (since.elapsed().as_secs_f32() / 0.16).min(1.0);
    if share < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(share)
}

/// 把当前窗口放到桌面坐标 (x, y)。位置已经对了就什么也不做。
fn put_at(ctx: &Context, x: i32, y: i32) -> bool {
    let (scale, now) = (unit(ctx), ctx.input(|i| i.viewport().outer_rect.map(|r| r.min)));
    let there = now.is_some_and(|p| (p.x * scale).round() as i32 == x && (p.y * scale).round() as i32 == y);
    if !there {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::new(x as f32, y as f32) / scale));
    }
    there
}

/// 当前窗口内容区的真实像素大小。
fn pixels(ctx: &Context) -> (u32, u32) {
    let size = ctx.input(|i| i.viewport_rect().size() * i.pixels_per_point);
    (size.x.round() as u32, size.y.round() as u32)
}
