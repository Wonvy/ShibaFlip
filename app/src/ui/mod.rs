//! 界面。悬浮条是根窗口，其他窗口都附在它下面。
mod bar;
mod remote;
mod setup;
mod window;

use eframe::egui::{self, Color32, Context, FontId, Pos2, Ui, ViewportId, vec2};
use shibaflip::device::{BoxEvent, Device};
use shibaflip::geometry::{Area, containing};
use shibaflip::keyboard;
use shibaflip::lan::{Info, Lan};
use shibaflip::monitors::{Monitor, Monitors, SystemMonitors};
use shibaflip::settings::{Settings, side_id};
use shibaflip::switcher::{Hands, flip};
use shibaflip::viewer::Stream;
use shibaflip::{Event, Notify, Shortcut, code, control, desktop, host, link};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;

// 极简：只用黑、白、灰。深色表示"这台电脑"和主要按钮
const PAPER: Color32 = Color32::WHITE;
const SOFT: Color32 = Color32::from_gray(0xF3);
const INK: Color32 = Color32::from_gray(0x1A);
const MUTED: Color32 = Color32::from_gray(0x76);
const ALERT: Color32 = Color32::from_rgb(0xD0, 0x30, 0x30);

static ICON: LazyLock<Arc<egui::IconData>> = LazyLock::new(|| Arc::new(icon()));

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
    #[cfg(windows)]
    hook: keyboard::Hook,
    /// 盒子上各台电脑有没有电。
    power: BTreeMap<String, bool>,
    /// 局域网里的其他电脑。
    places: BTreeMap<String, SocketAddr>,
    scanned: Vec<Monitor>,
    busy: bool,
    status: String,
    operating: usize,
    watching: usize,
    main_open: bool,
    draft: Option<setup::Draft>,
    bar: bar::Bar,
    view: Option<remote::View>,
}

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: bar::builder().with_inner_size(vec2(54.0, 14.0)),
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
        #[cfg(windows)]
        keyboard::start_shortcuts(notify.clone());
        let mut app = Self {
            main_open: !settings.bar_shown || !path.exists(), // 第一次运行时要让人看到设置在哪
            device: Arc::new(Device::start(notify.clone())),
            monitors: Arc::new(SystemMonitors),
            #[cfg(windows)]
            hook: keyboard::Hook::start(notify.clone()),
            settings,
            path,
            events,
            lan: None,
            host: None,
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
            notify,
        };
        let _ = control::listen(control::PORT, app.notify.clone()); // 端口被占用时只影响命令行切换
        app.start_lan();
        app.scan();
        app
    }

    fn say(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    fn save(&mut self) {
        if let Err(error) = self.settings.save(&self.path) {
            self.say(format!("设置保存失败：{error}"));
        }
    }

    fn start_lan(&mut self) {
        if let Some(lan) = self.lan.take() {
            lan.stop();
        }
        self.host = None; // 先放开端口
        self.places.clear();
        let pair_code = self.settings.lan_code.clone();
        if let Some(desktop) = desktop::current().filter(|_| self.settings.remote && code::is_strong(&pair_code)) {
            let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, link::PORT));
            match host::Host::start(&pair_code, desktop, self.notify.clone(), address) {
                Ok(host) => self.host = Some(host),
                Err(error) => self.say(format!("远程没有启动：{error}")),
            }
        }
        if !pair_code.is_empty() {
            let info = Info {
                side: self.settings.this_pc.clone(),
                port: self.host.as_ref().map_or(0, |h| h.port()),
                place: self.settings.place,
            };
            match Lan::start(&pair_code, info, self.notify.clone()) {
                Ok(lan) => self.lan = Some(lan),
                Err(error) => self.say(format!("局域网联动没有启动：{error}")),
            }
        }
    }

    fn scan(&self) {
        let (monitors, notify) = (self.monitors.clone(), self.notify.clone());
        thread::spawn(move || notify(Event::Monitors(monitors.scan())));
    }

    /// 眼前显示的是哪台电脑：正在看远程时是对方，否则是本机。
    fn shown(&self) -> &str {
        self.view.as_ref().map_or(&self.settings.this_pc, |v| &v.side)
    }

    /// 那台电脑的地址，或不能看的原因。
    fn reach(&self, side: &str) -> Result<SocketAddr, &'static str> {
        if !code::is_strong(&self.settings.lan_code) {
            return Err("请在设置里生成配对码");
        }
        match self.places.get(side) {
            None => Err("离线"),
            Some(place) if place.port() == 0 => Err("对方没有允许远程"),
            Some(place) => Ok(*place),
        }
    }

    /// 点击或快捷键：给它设过显示器接口，或接着盒子，就真的切过去；否则看远程画面。
    fn go(&mut self, side: &str, ctx: &Context) {
        let home = side == self.settings.this_pc;
        if home && self.view.is_some() {
            self.close_view();
        } else if !self.settings.targets(side).is_empty() || (self.device.is_connected() && self.power.contains_key(side)) {
            self.close_view();
            self.flip(side, true);
        } else if !home {
            self.look(side, ctx);
        }
    }

    /// 全屏或窗口显示那台电脑，并用本机键鼠操作它。
    fn look(&mut self, side: &str, ctx: &Context) {
        if side == self.settings.this_pc {
            return self.close_view();
        }
        match self.reach(side) {
            Err(reason) => {
                let text = format!("{}：{reason}", self.settings.name(side));
                self.bar.hint(&text);
                self.say(text);
            }
            Ok(address) if self.view.as_ref().is_none_or(|v| v.side != side) => {
                let area = self.bar_area(ctx);
                self.open_view(side, address, area, ctx);
            }
            Ok(_) => {}
        }
    }

    fn flip(&mut self, side: &str, relay: bool) {
        if self.busy {
            return;
        }
        if !self.settings.sides().iter().any(|s| s == side) {
            return self.say(format!("设置里只有 {} 台电脑，还没有添加 {side}", self.settings.count));
        }
        self.busy = true;
        self.say("正在切换…");
        let parts = Parts { device: self.device.clone(), monitors: self.monitors.clone(), lan: self.lan.clone() };
        let (settings, power, side) = (self.settings.clone(), self.power.clone(), side.to_string());
        let notify = self.notify.clone();
        thread::spawn(move || {
            let work = std::panic::AssertUnwindSafe(|| flip(&settings, &power, &parts, &side, relay));
            notify(Event::Done(std::panic::catch_unwind(work).unwrap_or_else(|_| "切换失败".into())));
        });
    }

    fn show_bar(&mut self, on: bool) {
        self.settings.bar_shown = on;
        self.main_open |= !on; // 两个都看不见的话，就没有地方可以点了
        self.bar.settle();
        self.save();
    }

    fn handle(&mut self, event: Event, ctx: &Context) {
        match event {
            Event::Redraw => {}
            Event::Flip(side) => self.flip(&side, true),
            Event::LanFlip(side) => self.flip(&side, false),
            Event::Show => self.show_main(ctx),
            Event::Say(text) => self.say(text),
            Event::Shortcut(Shortcut::Number(0)) => self.show_bar(!self.settings.bar_shown),
            Event::Shortcut(Shortcut::Number(number)) => {
                let side = side_id(number as usize - 1);
                if self.settings.sides().contains(&side) {
                    self.go(&side, ctx);
                }
            }
            Event::Shortcut(Shortcut::Full) => self.set_full(!self.settings.full),
            Event::Done(text) => {
                self.busy = false;
                if !text.is_empty() {
                    self.bar.hint(&text);
                }
                self.say(text);
            }
            Event::Peers(0) => self.say("局域网里暂时没有其他电脑"),
            Event::Peers(count) => self.say(format!("局域网里有 {count} 台电脑在联动")),
            Event::Sides(places) => {
                if places.contains_key(&self.settings.this_pc) {
                    let side = &self.settings.this_pc;
                    self.say(format!("局域网里还有一台也设成了 {side}，请在设置里改掉一台"));
                }
                self.places = places;
            }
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
                    self.say(if operating > 0 { "有电脑正在操作本机" } else { "" });
                }
                (self.operating, self.watching) = (operating, watching);
            }
            Event::Monitors(Err(error)) => self.say(format!("读取显示器失败：{error}")),
            Event::Monitors(Ok(found)) => {
                let usable = found.iter().filter(|m| m.current.is_some()).count();
                self.scanned = found;
                if let Some(draft) = &mut self.draft {
                    draft.fill(&self.scanned);
                }
                if !self.device.is_connected() && usable > 0 {
                    self.say(format!("找到 {usable} 台可切换的显示器"));
                }
            }
            Event::Box(event) => self.handle_box(event),
        }
    }

    fn handle_box(&mut self, event: BoxEvent) {
        match event {
            BoxEvent::Connected => self.say("盒子已连接"),
            BoxEvent::Disconnected => self.say("盒子不在这台电脑上（可能已切走）"),
            BoxEvent::Request(side) => self.flip(&side, true),
            BoxEvent::Switched(_) => {}
            BoxEvent::Error(text) if text == "NOPOWER" => self.say("目标电脑没有通电或没接线"),
            BoxEvent::Error(text) => self.say(format!("盒子报错：{text}")),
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

    /// 悬浮条所在的那台显示器，用真实像素表示。
    fn bar_area(&self, ctx: &Context) -> Area {
        let (x, y) = self.settings.bar_at.unwrap_or_default();
        containing(&desktop::screens(), x, y).unwrap_or_else(|| {
            let size = ctx.input_for(ViewportId::ROOT, |i| i.viewport().monitor_size).unwrap_or(vec2(1920.0, 1080.0));
            let size = size * ctx.input_for(ViewportId::ROOT, |i| i.pixels_per_point);
            Area::new(0, 0, size.x as i32, size.y as i32)
        })
    }

    fn peek(&self, side: &str, size: (u32, u32)) -> Result<Stream, &'static str> {
        let address = self.reach(side)?;
        Ok(Stream::start(address, &self.settings.lan_code, "peek", size, 8.0, self.notify.clone()))
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event, ctx);
            ctx.send_viewport_cmd_to(ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.bar_ui(ui, frame);
        self.view_window(&ctx);
        self.main_window(&ctx);
        self.setup_window(&ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [1.0; 4]
    }
}

fn style(ctx: &Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|style| {
        let visuals = &mut style.visuals;
        (visuals.panel_fill, visuals.window_fill, visuals.extreme_bg_color) = (PAPER, PAPER, SOFT);
        visuals.override_text_color = Some(INK);
        visuals.selection.bg_fill = Color32::from_gray(0xD8);
        visuals.selection.stroke.color = INK;
        visuals.popup_shadow = egui::Shadow::NONE;
        let widgets = &mut visuals.widgets;
        for (state, fill) in
            [(&mut widgets.inactive, 0xF3), (&mut widgets.hovered, 0xE8), (&mut widgets.active, 0xDC), (&mut widgets.open, 0xE8)]
        {
            (state.bg_fill, state.weak_bg_fill) = (Color32::from_gray(fill), Color32::from_gray(fill));
            state.bg_stroke = egui::Stroke::NONE;
            state.corner_radius = 6.into();
            state.expansion = 0.0;
        }
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.item_spacing = vec2(8.0, 8.0);
        for font in style.text_styles.values_mut() {
            *font = FontId::proportional(13.0);
        }
    });
}

/// 黑白各一半的方块，和悬浮条一个样子。
fn icon() -> egui::IconData {
    const SIZE: usize = 32;
    let pixel = |n: usize| {
        let (x, y) = (n % SIZE, n / SIZE);
        let edge = |v: usize| !(2..SIZE - 2).contains(&v);
        if edge(x) || x < SIZE / 2 || edge(y) { [0x1A, 0x1A, 0x1A, 255] } else { [255; 4] }
    };
    egui::IconData { rgba: (0..SIZE * SIZE).flat_map(pixel).collect(), width: SIZE as u32, height: SIZE as u32 }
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

/// 把当前窗口放到真实像素坐标 (x, y)。位置已经对了就什么也不做。
fn put_at(ctx: &Context, x: i32, y: i32) -> bool {
    let (scale, now) = ctx.input(|i| (i.pixels_per_point, i.viewport().outer_rect.map(|r| r.min)));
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
