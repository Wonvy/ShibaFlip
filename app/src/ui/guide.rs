//! 新手引导：起名字、和另一台电脑配对、学会切换。随时可以跳过，以后从主窗口或设置里再打开。
use super::*;
use eframe::egui::{Align2, Rect, RichText, Sense, ViewportCommand, pos2};
use shibaflip::lan::Peer;
use shibaflip::pair::{self, Found, Offer, Outcome, Pair};
use shibaflip::settings::side_id;
use std::time::Instant;

const SIZE: egui::Vec2 = vec2(480.0, 470.0);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Name,
    Find,
    Done,
}

pub struct Guide {
    page: Page,
    /// 这一页什么时候出现的。
    since: Instant,
    name: String,
    remote: bool,
    pair: Option<Pair>,
    /// 选中的电脑，正在输入它的数字。
    chosen: Option<Found>,
    digits: String,
    /// 找不到时手动输入地址。
    typing: bool,
    address: String,
    busy: bool,
    problem: String,
    other: String,
}

fn id() -> ViewportId {
    ViewportId::from_hash_of("guide")
}

fn main_button(ui: &mut Ui, text: &str, on: bool) -> bool {
    let text = RichText::new(text).color(paper());
    ui.add_enabled(on, egui::Button::new(text).fill(ink()).min_size(vec2(84.0, 30.0))).clicked()
}

fn heading(ui: &mut Ui, title: &str, text: &str) {
    ui.label(RichText::new(title).size(20.0));
    ui.label(RichText::new(text).color(muted()));
    ui.add_space(10.0);
}

impl Guide {
    fn turn(&mut self, page: Page) {
        (self.page, self.since) = (page, Instant::now());
        (self.chosen, self.problem, self.busy) = (None, String::new(), false);
        self.digits.clear();
    }
}

impl App {
    pub fn open_guide(&mut self, ctx: &Context) {
        if self.guide.is_none() {
            self.guide = Some(Guide {
                page: Page::Name,
                since: Instant::now(),
                name: self.settings.my_name(),
                remote: true,
                pair: None,
                chosen: None,
                digits: String::new(),
                typing: false,
                address: String::new(),
                busy: false,
                problem: String::new(),
                other: String::new(),
            });
        }
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    fn close_guide(&mut self) {
        self.guide = None;
        self.settings.guided = true;
        self.save();
    }

    fn start_pair(&mut self, guide: &mut Guide) {
        let others = self.places.iter().map(|(side, peer)| (side.clone(), peer.name.clone()));
        // 不在线的也算上，免得代号重复
        let names = self.settings.names.iter().filter(|(_, n)| !n.is_empty()).map(|(s, n)| (s.clone(), n.clone()));
        let strong = code::is_strong(&self.settings.lan_code);
        let mut others: BTreeMap<String, String> = if strong { names.chain(others).collect() } else { BTreeMap::new() };
        others.remove(&self.settings.this_pc);
        let offer = Offer {
            name: guide.name.clone(),
            code: if strong { self.settings.lan_code.clone() } else { String::new() },
            side: self.settings.this_pc.clone(),
            others,
            peers: self.places.len(),
        };
        match Pair::start(offer, self.notify.clone()) {
            Ok(pair) => guide.pair = Some(pair),
            Err(error) => guide.problem = tf("配对没有启动：{}", &[&error]),
        }
    }

    pub fn paired(&mut self, result: Result<Outcome, String>, ctx: &Context) {
        let Some(mut guide) = self.guide.take() else { return };
        match result {
            Err(problem) => {
                (guide.busy, guide.problem) = (false, problem);
                guide.digits.clear();
            }
            Ok(outcome) => {
                let now = &mut self.settings;
                let old_side = now.this_pc.clone();
                (now.lan_code, now.this_pc) = (outcome.code, outcome.side);
                if old_side != now.this_pc {
                    // 本机代号变化时（例如从 A 改成 B），把原本属于本机的显示器接口配置同步挪到新代号，
                    // 避免点击对方的旧代号时误触发本机 DDC/CI 切屏而打不开远程画面
                    for sides in now.inputs.values_mut() {
                        if let Some(input) = sides.remove(&old_side) {
                            sides.entry(now.this_pc.clone()).or_insert(input);
                        }
                    }
                }
                log::info(
                    "pair",
                    format!(
                        "applied pairing outcome: side {} -> {}, other={}, peer_ip={}",
                        old_side, now.this_pc, outcome.other, outcome.address
                    ),
                );
                now.names = outcome.names;
                now.hidden.remove(&now.this_pc);
                now.hidden.remove(&outcome.other);
                now.count = now.fit_count([].iter());
                (now.remote, now.guided) = (guide.remote, true);
                now.meet(outcome.address);
                guide.other = outcome.other;
                guide.pair = None;
                guide.turn(Page::Done);
                self.save();
                self.start_lan();
                self.bar.settle();
                self.draft = None; // 设置窗口里的内容已经过时
                ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
            }
        }
        self.guide = Some(guide);
    }

    pub fn guide_window(&mut self, ctx: &Context) {
        let Some(mut guide) = self.guide.take() else { return };
        let builder = egui::ViewportBuilder::default()
            .with_icon(ICON.clone())
            .with_title(t("连接电脑"))
            .with_transparent(false)
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_maximize_button(false);
        let mut keep = true;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            dots(ui, guide.page);
            let shown = appear(&ctx, guide.since);
            ui.set_opacity(shown);
            let slide = ((1.0 - shown) * 16.0) as i8;
            let margin = egui::Margin { left: 32 + slide, right: 32 - slide, top: 24, bottom: 24 };
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                keep = match guide.page {
                    Page::Name => self.name_page(ui, &mut guide),
                    Page::Find => self.find_page(ui, &mut guide),
                    Page::Done => self.done_page(ui, &mut guide),
                };
            });
            keep &= !ctx.input(|i| i.viewport().close_requested());
        });
        if keep {
            self.guide = Some(guide);
        } else {
            self.close_guide();
            ctx.request_repaint();
        }
    }

    fn name_page(&mut self, ui: &mut Ui, guide: &mut Guide) -> bool {
        heading(ui, t("给这台电脑起个名字"), t("另一台电脑上会看到这个名字。"));
        let edit = egui::TextEdit::singleline(&mut guide.name).char_limit(24).margin(egui::vec2(12.0, 10.0));
        ui.add(edit.font(FontId::proportional(16.0)).desired_width(f32::INFINITY));
        ui.add_space(10.0);
        ui.checkbox(&mut guide.remote, t("允许配对的电脑看到并操作本机"));
        ui.label(RichText::new(t("画面和操作都是加密的。以后可以在设置里关掉。")).color(muted()));
        let mut keep = true;
        bottom(ui, |ui| {
            let ready = !pair::clean_name(&guide.name).is_empty();
            if main_button(ui, t("下一步"), ready) {
                guide.name = pair::clean_name(&guide.name);
                self.start_pair(guide);
                let problem = std::mem::take(&mut guide.problem);
                guide.turn(Page::Find);
                guide.problem = problem;
            }
            keep = !ui.button(t("跳过")).clicked();
        });
        keep
    }

    fn find_page(&mut self, ui: &mut Ui, guide: &mut Guide) -> bool {
        if guide.chosen.is_some() {
            return digits_page(ui, guide);
        }
        heading(ui, t("在另一台电脑上也打开 ShibaFlip"), t("两台都停在这一页，任选一台操作就行。"));
        let digits = guide.pair.as_ref().map(|p| p.digits()).unwrap_or_default();
        egui::Frame::new().fill(soft()).corner_radius(12).inner_margin(14).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(t("本机的数字")).color(muted()));
                let text = if digits.len() == 6 { format!("{} {}", &digits[..3], &digits[3..]) } else { "—".into() };
                ui.label(RichText::new(text).size(32.0));
            });
        });
        ui.add_space(8.0);
        let found = guide.pair.as_ref().map(|p| p.found()).unwrap_or_default();
        if found.is_empty() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(muted()));
                ui.label(t("正在找其他电脑…"));
            });
            // 找了一会儿还没有，再告诉用户可以检查什么
            let waited = guide.since.elapsed();
            if waited < Duration::from_secs(8) {
                ui.ctx().request_repaint_after(Duration::from_secs(8) - waited);
            } else {
                for text in [
                    t("· 两台电脑要连同一个路由器"),
                    t("· 防火墙询问时，选“允许”和“专用网络”"),
                    t("· Mac 询问能否查找本地网络上的设备时，选“允许”"),
                    t("· 两台都要用最新版本，并停在这一页"),
                ] {
                    ui.label(RichText::new(text).color(muted()));
                }
            }
        } else {
            ui.label(RichText::new(t("找到了，点一下要连接的电脑：")).color(muted()));
        }
        egui::ScrollArea::vertical().max_height(96.0).show(ui, |ui| {
            for one in found {
                let button = egui::Button::new(RichText::new(&one.name).size(15.0)).right_text("→");
                if ui.add(button.min_size(vec2(ui.available_width(), 40.0))).clicked() {
                    guide.problem.clear();
                    guide.chosen = Some(one);
                }
            }
        });
        if guide.typing {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut guide.address).hint_text("192.168.1.20").desired_width(160.0));
                let address = guide.address.trim().parse::<std::net::Ipv4Addr>().ok();
                if ui.add_enabled(address.is_some(), egui::Button::new(t("连接"))).clicked()
                    && let Some(ip) = address
                {
                    guide.problem.clear();
                    guide.chosen = Some(Found { name: ip.to_string(), address: (ip, pair::PORT).into() });
                }
            });
            let mine = pair::my_addresses().iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join("  ");
            ui.label(RichText::new(tf("本机的地址是 {}", &[&mine])).color(muted()));
        }
        if !guide.problem.is_empty() {
            ui.label(RichText::new(&guide.problem).color(ALERT));
        }
        let mut keep = true;
        bottom(ui, |ui| {
            keep = !ui.button(t("跳过")).clicked();
            if ui.button(t("上一步")).clicked() {
                guide.pair = None;
                guide.turn(Page::Name);
            }
            if !guide.typing && ui.button(t("手动输入地址")).clicked() {
                guide.typing = true;
            }
        });
        keep
    }

    fn done_page(&mut self, ui: &mut Ui, guide: &mut Guide) -> bool {
        let name = self.settings.name(&guide.other);
        let place = self.places.get(&guide.other).cloned();
        let ready = place.as_ref().is_some_and(|p: &Peer| p.address.port() != 0);
        let state = match &place {
            _ if ready => t("现在可以切换过去了。"),
            Some(_) => t("那台电脑没有允许远程，请在它的设置里勾选。"),
            None if guide.since.elapsed() < Duration::from_secs(10) => {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                t("正在等它上线…")
            }
            None => t("还没有等到它。请看看那台电脑的防火墙有没有允许 ShibaFlip。"),
        };
        heading(ui, &tf("已经和 {} 配对", &[&name]), state);
        egui::Frame::new().fill(soft()).corner_radius(12).inner_margin(16).show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
            demo(ui, area, self.settings.ordered(), &self.settings.this_pc, guide.since);
            let number = |side: &str| self.settings.ordered().iter().position(|s| s == side).map_or(1, |n| n + 1);
            let keys = keyboard::label(self.settings.shortcut_mod, &number(&guide.other).to_string());
            for (what, how) in [
                (tf("点 {}", &[&guide.other]), tf("切到 {}", &[&name])),
                (tf("点 {}", &[&self.settings.this_pc]), t("回到本机").to_string()),
                (t("停在上面").to_string(), t("先看一眼那边的画面").to_string()),
                (t("拖动").to_string(), t("换个位置，每台电脑都一样").to_string()),
                (t("右键").to_string(), t("全屏、分辨率和设置").to_string()),
                (keys, t("不用鼠标也能切换").to_string()),
            ] {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(128.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(128.0);
                        ui.label(what);
                    });
                    ui.label(RichText::new(how).color(muted()));
                });
            }
        });
        if let Some(missing) = desktop::missing_permission().filter(|_| self.settings.remote) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tf("要让别的电脑操作这台 Mac，请允许“{}”，再重新打开 ShibaFlip", &[&missing])).color(ALERT));
                if ui.button(t("打开系统设置")).clicked() {
                    desktop::ask_permission();
                }
            });
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let mut keep = true;
        bottom(ui, |ui| {
            if main_button(ui, t("试一试"), ready) {
                self.look(&guide.other, &ui.ctx().clone());
                keep = false;
            }
            keep &= !ui.button(t("完成")).clicked();
            if ui.button(t("再连一台")).clicked() {
                self.start_pair(guide);
                guide.turn(Page::Find);
            }
        });
        keep
    }
}

fn digits_page(ui: &mut Ui, guide: &mut Guide) -> bool {
    let Some(chosen) = guide.chosen.clone() else { return true };
    heading(ui, &tf("输入 {} 屏幕上的数字", &[&chosen.name]), t("就是那台电脑上显示的六位数字。"));
    let edit = egui::TextEdit::singleline(&mut guide.digits).font(FontId::proportional(32.0)).char_limit(8);
    let edit = edit.align(Align2::CENTER_CENTER).margin(egui::vec2(12.0, 12.0));
    let response = ui.add_enabled(!guide.busy, edit.desired_width(f32::INFINITY));
    if !guide.busy && !response.has_focus() {
        response.request_focus();
    }
    guide.digits.retain(|c| c.is_ascii_digit());
    guide.digits.truncate(6);
    if response.changed() && !guide.digits.is_empty() {
        guide.problem.clear();
    }
    ui.add_space(6.0);
    if guide.busy {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0).color(muted()));
            ui.label(t("正在连接…"));
        });
    } else if !guide.problem.is_empty() {
        ui.label(RichText::new(&guide.problem).color(ALERT));
    }
    // 输满六位就自动连接
    if !guide.busy && guide.digits.len() == 6 {
        if let Some(pair) = &guide.pair {
            guide.busy = true;
            pair.join(chosen.address, &guide.digits);
        }
    }
    bottom(ui, |ui| {
        if ui.add_enabled(!guide.busy, egui::Button::new(t("上一步"))).clicked() {
            guide.chosen = None;
            guide.problem.clear();
            guide.digits.clear();
        }
    });
    true
}

/// 窗口最下面的一行按钮，从右往左排。
fn bottom(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let area = ui.max_rect();
    let place = Rect::from_min_max(pos2(area.min.x, area.max.y - 32.0), area.max);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), add);
}

/// 左下角的三个点，表示走到第几步。
fn dots(ui: &Ui, page: Page) {
    for (n, one) in [Page::Name, Page::Find, Page::Done].into_iter().enumerate() {
        let lit = ui.ctx().animate_bool(egui::Id::unique(("dot", n)), one == page);
        let spot = pos2(38.0 + n as f32 * 14.0, ui.max_rect().max.y - 40.0);
        ui.painter().circle_filled(spot, 3.0, shade(0xD0, 0x48).lerp_to_gamma(ink(), lit));
    }
}

/// 画一条放大的悬浮条，深色的一格来回滑动，演示切换。
fn demo(ui: &Ui, area: Rect, sides: Vec<String>, home: &str, since: Instant) {
    let cell = vec2(40.0, 30.0);
    let sides: Vec<String> = sides.into_iter().take(8).collect();
    let start = area.center() - vec2(sides.len() as f32 * cell.x, cell.y) / 2.0;
    let place = |n: usize| Rect::from_min_size(start + vec2(n as f32 * cell.x, 0.0), cell);
    let home = sides.iter().position(|s| s == home).unwrap_or(0);
    let step = (since.elapsed().as_millis() / 1400) as usize;
    let target = if step % 2 == 0 { home } else { (home + 1) % sides.len().max(1) };
    let x = ui.ctx().animate_value_with_time(egui::Id::unique("demo"), target as f32, 0.25);
    ui.ctx().request_repaint_after(Duration::from_millis(100));
    let whole = Rect::from_min_size(start, vec2(sides.len() as f32 * cell.x, cell.y));
    let letters = |painter: &egui::Painter, colour| {
        for (n, side) in sides.iter().enumerate() {
            painter.text(place(n).center(), Align2::CENTER_CENTER, side, FontId::proportional(16.0), colour);
        }
    };
    ui.painter().rect_filled(whole, 0.0, paper());
    letters(ui.painter(), ink());
    let block = place(0).translate(vec2(x * cell.x, 0.0));
    ui.painter().rect_filled(block, 0.0, ink());
    letters(&ui.painter().with_clip_rect(block), paper());
}

impl App {
    /// 没有设过名字的电脑，用它自己报的名字；新出现的代号要显示得下（忽略用户手动删除的代号）。
    pub fn meet_places(&mut self, mut places: BTreeMap<String, Peer>) {
        places.retain(|side, _| !self.settings.hidden.contains(side));
        let before = self.settings.clone();
        for (side, peer) in &places {
            if !peer.name.is_empty() && *side != self.settings.this_pc {
                self.settings.names.insert(side.clone(), peer.name.clone());
            }
            self.settings.meet(peer.address.ip());
        }
        self.settings.count = self.settings.count.max(self.settings.fit_count(places.keys()));
        self.places = places;
        if self.settings != before {
            self.save();
            self.bar.settle();
        }
    }

    /// 有另一台也叫这个代号。没设过显示器接口时，自己换一个就好。
    pub fn change_side(&mut self) {
        let old = self.settings.this_pc.clone();
        if !self.settings.inputs.is_empty() {
            return self.say(tf("局域网里还有一台也设成了 {}，请在设置里改掉一台", &[&old]));
        }
        let taken = |side: &String| *side == old || self.places.contains_key(side);
        let Some(new) = (0..).map(side_id).find(|side| !taken(side)) else { return };
        let name = self.settings.my_name();
        self.settings.names.remove(&old);
        self.settings.names.insert(new.clone(), name);
        self.settings.this_pc = new.clone();
        self.settings.count = self.settings.count.max(self.settings.fit_count([].iter()));
        self.save();
        self.bar.settle();
        if let Some(lan) = &self.lan {
            lan.update(|info| info.side = new.clone());
        }
        self.say(tf("有两台电脑都叫 {}，这台已改成 {}", &[&old, &new]));
    }
}
