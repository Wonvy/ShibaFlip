//! 悬浮条：极小的一条，点一下切换，拖动换位置，停在上面显示那台电脑的画面。
use super::*;
use eframe::egui::{Align2, Rect, Sense, ViewportCommand, pos2};
use remote::Screen;
use shibaflip::geometry::{from_ratio, to_ratio};
use shibaflip::settings::{HEIGHTS, now};
use shibaflip::viewer::State;
use std::time::{Duration, Instant};

const PER_ROW: usize = 12;
const CELL: egui::Vec2 = vec2(18.0, 14.0);
const PREVIEW: egui::Vec2 = vec2(320.0, 180.0);
const MENU: egui::Vec2 = vec2(210.0, 196.0);
const GAP: f32 = 4.0;

pub fn builder() -> egui::ViewportBuilder {
    floating("ShibaFlip-bar").with_active(false)
}

struct Preview {
    side: String,
    screen: Result<(Stream, Screen), &'static str>,
}

#[derive(Default)]
pub struct Bar {
    /// 还要对几次位置。换到缩放比例不同的显示器时，大小会变，所以要多对几次。
    settling: u8,
    visible: Option<bool>,
    protected: bool,
    /// 按下时鼠标和悬浮条的位置、是否已经拖动。
    held: Option<((i32, i32), (i32, i32), bool)>,
    /// 按下的是哪一格。松开前鼠标可能已经离开，所以要记住。
    pressed: Option<String>,
    pointed: Option<String>,
    timer: Option<(Instant, Option<String>)>,
    preview: Option<Preview>,
    menu: Option<Menu>,
    hint: Option<(String, Instant)>,
}

#[derive(Default)]
struct Menu {
    focused: bool,
}

impl Bar {
    pub fn settle(&mut self) {
        self.settling = 8;
    }

    /// 主窗口没打开时，也要让人看到为什么没切过去。
    pub fn hint(&mut self, text: &str) {
        (self.preview, self.timer) = (None, None);
        self.hint = Some((text.to_string(), Instant::now() + Duration::from_millis(2500)));
    }

    fn wait(&mut self, ctx: &Context, delay: u64, side: Option<String>) {
        let delay = Duration::from_millis(delay);
        self.timer = Some((Instant::now() + delay, side));
        ctx.request_repaint_after(delay);
    }

    fn quiet(&mut self) {
        (self.pointed, self.timer, self.preview, self.hint) = (None, None, None, None);
    }
}

impl App {
    fn bar_size(&self) -> egui::Vec2 {
        let count = self.settings.count;
        vec2(count.min(PER_ROW) as f32 * CELL.x, count.div_ceil(PER_ROW) as f32 * CELL.y)
    }

    pub fn bar_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.bar.visible.is_none() {
            self.bar.settle();
        }
        if self.bar.visible != Some(self.settings.bar_shown) {
            self.bar.visible = Some(self.settings.bar_shown);
            ctx.send_viewport_cmd(ViewportCommand::Visible(self.settings.bar_shown));
            self.bar.quiet();
        }
        // 被别的电脑看着时，不让悬浮条出现在对方画面里
        if self.bar.protected != (self.watching > 0) {
            self.bar.protected = self.watching > 0;
            ctx.send_viewport_cmd(ViewportCommand::ContentProtected(self.bar.protected));
        }
        if !self.settings.bar_shown {
            return;
        }
        #[cfg(windows)]
        keep_out_of_the_way(frame);
        #[cfg(not(windows))]
        let _ = frame;
        let size = self.bar_size();
        if ctx.input(|i| (i.viewport_rect().size() - size).abs().max_elem() > 0.6) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        self.place_bar(&ctx);
        self.draw_bar(ui);
        self.bar_mouse(ui);
        self.bar_timer(&ctx);
        if self.bar.hint.as_ref().is_some_and(|(_, end)| Instant::now() >= *end) {
            self.bar.hint = None;
        }
        self.preview_window(&ctx);
        self.menu_window(&ctx);
    }

    /// 留在原来那台显示器上，位置按共用的比例算；拔掉显示器后会回到看得见的地方。
    fn place_bar(&mut self, ctx: &Context) {
        if self.bar.settling == 0 || self.bar.held.is_some() {
            return;
        }
        self.bar.settling -= 1;
        let (area, size, place) = (self.bar_area(ctx), pixels(ctx), self.settings.place.unwrap_or([0.5, 0.0, 0.0]));
        let (x, y) = from_ratio(area, (size.0 as i32, size.1 as i32), place[0], place[1]);
        put_at(ctx, x, y);
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    fn cells(&self) -> Vec<(Rect, String)> {
        let cell = |(n, side)| {
            let corner = pos2((n % PER_ROW) as f32 * CELL.x, (n / PER_ROW) as f32 * CELL.y);
            (Rect::from_min_size(corner, CELL), side)
        };
        self.settings.sides().into_iter().enumerate().map(cell).collect()
    }

    fn draw_bar(&self, ui: &Ui) {
        let (painter, whole) = (ui.painter(), Rect::from_min_size(Pos2::ZERO, self.bar_size()));
        painter.rect_filled(ui.max_rect(), 0.0, PAPER);
        for (cell, side) in self.cells() {
            let active = side == self.shown();
            if active {
                painter.rect_filled(cell, 0.0, INK);
            }
            let colour = if active { PAPER } else { INK };
            painter.text(cell.center(), Align2::CENTER_CENTER, side, FontId::proportional(10.0), colour);
        }
        if self.operating > 0 {
            painter.rect_filled(whole.with_min_y(whole.max.y - 2.0), 0.0, ALERT); // 有人正在操作这台电脑
        }
    }

    fn side_at(&self, spot: Option<Pos2>) -> Option<String> {
        self.cells().into_iter().find(|(cell, _)| spot.is_some_and(|p| cell.contains(p))).map(|(_, side)| side)
    }

    fn bar_mouse(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let response = ui.interact(ui.max_rect(), ui.scope_id().with("bar"), Sense::click_and_drag());
        let (scale, spot, corner) = ctx.input(|i| {
            (i.pixels_per_point, i.pointer.latest_pos(), i.viewport().outer_rect.map_or(Pos2::ZERO, |r| r.min))
        });
        let whole = |p: Pos2| ((p.x * scale).round() as i32, (p.y * scale).round() as i32);
        let corner_at = whole(corner);
        let cursor = || desktop::cursor().unwrap_or_else(|| whole(corner + spot.unwrap_or_default().to_vec2()));
        if response.secondary_clicked() {
            self.bar.quiet();
            self.bar.menu = Some(Menu::default());
            return;
        }
        // 直接看鼠标事件：点得很快时，按下、松开和离开会挤在同一次重画里
        let primary = |down: bool| {
            ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } if *pressed == down => {
                        Some(*pos)
                    }
                    _ => None,
                })
            })
        };
        if let Some(origin) = primary(true) {
            self.bar.quiet();
            self.bar.pressed = self.side_at(Some(origin));
            self.bar.held = Some((cursor(), corner_at, false));
        }
        if let Some((from, start, moved)) = self.bar.held {
            let at = cursor();
            let (dx, dy) = (at.0 - from.0, at.1 - from.1);
            let moved = moved || (dx.abs() + dy.abs()) as f32 > 5.0 * scale; // 手抖一点点仍算点击
            if primary(false).is_none() && ctx.input(|i| i.pointer.primary_down()) {
                self.bar.held = Some((from, start, moved));
                if moved {
                    put_at(&ctx, start.0 + dx, start.1 + dy);
                }
            } else {
                self.bar.held = None;
                if moved {
                    self.bar_dropped(&ctx, start.0 + dx, start.1 + dy);
                } else if let Some(side) = self.bar.pressed.take() {
                    self.go(&side, &ctx);
                }
            }
            return;
        }
        let pointed = self.side_at(spot.filter(|_| response.contains_pointer()));
        if pointed == self.bar.pointed || self.bar.menu.is_some() {
            return;
        }
        self.bar.pointed = pointed.clone();
        match pointed {
            // 已经在看别的小画面时，换得快一点
            Some(side) => self.bar.wait(&ctx, if self.bar.preview.is_some() { 80 } else { 250 }, Some(side)),
            // 稍等一下再收起，让鼠标来得及移到小画面上
            None => self.bar.wait(&ctx, 200, None),
        }
    }

    fn bar_dropped(&mut self, ctx: &Context, x: i32, y: i32) {
        let (width, height) = pixels(ctx);
        let size = (width as i32, height as i32);
        self.settings.bar_at = Some((x, y));
        let areas = desktop::screens();
        let area = containing(&areas, x + size.0 / 2, y + size.1 / 2).unwrap_or_else(|| self.bar_area(ctx));
        let (across, down) = to_ratio(area, size, x, y);
        self.settings.move_place(across, down, now());
        self.save();
        if let Some(lan) = &self.lan {
            let place = self.settings.place;
            lan.update(|info| info.place = place);
        }
        self.bar.settle(); // 拖出屏幕的部分收回来，和其他电脑保持一致
    }

    fn bar_timer(&mut self, ctx: &Context) {
        let Some((time, side)) = self.bar.timer.clone() else { return };
        if Instant::now() < time {
            return ctx.request_repaint_after(time - Instant::now());
        }
        self.bar.timer = None;
        let Some(side) = side.filter(|s| s != self.shown()) else {
            self.bar.preview = None; // 离开了，或眼前就是它
            return;
        };
        if self.bar.preview.as_ref().is_some_and(|p| p.side == side) {
            return;
        }
        self.bar.hint = None;
        let screen = if side == self.settings.this_pc {
            Err("本机")
        } else {
            let scale = ctx.pixels_per_point();
            self.peek(&side, ((PREVIEW.x * scale) as u32, (PREVIEW.y * scale) as u32)).map(|s| (s, Screen::default()))
        };
        self.bar.preview = Some(Preview { side, screen });
    }

    /// 放在悬浮条下面，下面放不下就放上面，并留在同一台显示器里。
    fn beside_bar(&self, ctx: &Context, size: egui::Vec2) -> (i32, i32) {
        let (scale, bar) = ctx.input(|i| (i.pixels_per_point, i.viewport().outer_rect.unwrap_or(Rect::ZERO)));
        let area = self.bar_area(ctx);
        let (bar, size) = (bar * scale, size * scale);
        let below = bar.max.y + GAP * scale;
        let fits = below + size.y <= (area.y + area.height) as f32;
        let y = if fits { below } else { bar.min.y - GAP * scale - size.y };
        let x = bar.center().x - size.x / 2.0;
        (x.min((area.x + area.width) as f32 - size.x).max(area.x as f32) as i32, y as i32)
    }

    fn preview_window(&mut self, ctx: &Context) {
        let hint = self.bar.hint.as_ref().map(|(text, end)| (text.clone(), *end));
        if hint.is_none() && self.bar.preview.is_none() {
            return;
        }
        let size = if hint.is_some() { vec2(280.0, 34.0) } else { PREVIEW };
        let (x, y) = self.beside_bar(ctx, size);
        let corner = Pos2::new(x as f32, y as f32) / ctx.pixels_per_point();
        let builder = floating("ShibaFlip-preview").with_inner_size(size).with_position(corner).with_active(false);
        let protected = self.watching > 0;
        let id = ViewportId::from_hash_of(("preview", hint.is_some()));
        ctx.show_viewport_immediate(id, builder, |ui, _| {
            let ctx = ui.ctx().clone();
            put_at(&ctx, x, y);
            ctx.send_viewport_cmd(ViewportCommand::ContentProtected(protected));
            let area = ui.max_rect();
            ui.painter().rect_filled(area, 0.0, Color32::BLACK);
            let text = |text: &str| {
                let grey = Color32::from_gray(0xB0);
                ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), grey);
            };
            if let Some((words, end)) = &hint {
                text(words);
                ctx.request_repaint_after(end.saturating_duration_since(Instant::now()));
                return;
            }
            let Some(preview) = &mut self.bar.preview else { return };
            match &mut preview.screen {
                Err(reason) => text(reason),
                Ok((stream, screen)) => {
                    screen.update(stream, &ctx);
                    match stream.state() {
                        State::Live => drop(screen.draw(ui, area)),
                        State::Connecting => text("…"),
                        State::Blocked => text(remote::NO_PICTURE),
                        State::Closed => text("连接不上"),
                    }
                }
            }
            let side = preview.side.clone();
            let response = ui.interact(area, ui.scope_id().with("preview"), Sense::click());
            if response.contains_pointer() && self.bar.pointed.is_none() {
                self.bar.timer = None;
                self.bar.pointed = Some(String::new()); // 鼠标在小画面上，先别收起
            } else if !response.contains_pointer() && self.bar.pointed.as_deref() == Some("") {
                self.bar.pointed = None;
                self.bar.wait(&ctx, 200, None);
            }
            if response.clicked() {
                self.bar.quiet();
                self.look(&side, &ctx);
            }
        });
    }

    fn menu_window(&mut self, ctx: &Context) {
        if self.bar.menu.is_none() {
            return;
        }
        let (x, y) = self.beside_bar(ctx, MENU);
        let corner = Pos2::new(x as f32, y as f32) / ctx.pixels_per_point();
        let builder = floating("ShibaFlip-menu").with_inner_size(MENU).with_position(corner);
        let mut close = false;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("menu"), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            put_at(&ctx, x, y);
            if let Some(menu) = &mut self.bar.menu {
                let focused = ctx.input(|i| i.viewport().focused) == Some(true);
                close |= menu.focused && !focused; // 点了别的地方
                menu.focused |= focused;
            }
            close |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
            egui::Frame::new().fill(PAPER).stroke((1.0, SOFT)).inner_margin(6).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                close |= self.menu_rows(ui);
            });
        });
        if close {
            self.bar.menu = None;
            if self.view.is_some() {
                ctx.send_viewport_cmd_to(remote::id(), ViewportCommand::Focus);
            }
        }
    }

    fn menu_rows(&mut self, ui: &mut Ui) -> bool {
        let ctx = ui.ctx().clone();
        let row = |ui: &mut Ui, text: &str| {
            let button = egui::Button::new(text).frame_when_inactive(false).min_size(vec2(ui.available_width(), 26.0));
            ui.add(button.right_text("")).clicked()
        };
        if row(ui, if self.settings.full { "✔ 全屏" } else { "全屏" }) {
            self.set_full(!self.settings.full);
            return true;
        }
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(3.0, 5.0);
            for height in HEIGHTS {
                let text = if height == 0 { "自动".to_string() } else { height.to_string() };
                let button = egui::Button::selectable(height == self.settings.height, text).min_size(vec2(39.0, 26.0));
                if ui.add(button).clicked() {
                    chosen = Some(height);
                }
            }
        });
        if let Some(height) = chosen {
            self.settings.height = height;
            self.save();
            return true;
        }
        if row(ui, "下一个屏幕") {
            if let Some(view) = &self.view {
                view.next_screen();
            }
            return true;
        }
        if row(ui, "主窗口") {
            self.show_main(&ctx);
            return true;
        }
        if row(ui, "设置") {
            self.open_setup(&ctx);
            return true;
        }
        if row(ui, "隐藏") {
            self.show_bar(false);
            return true;
        }
        if row(ui, "退出") {
            self.close_view();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            return true;
        }
        false
    }
}

/// 不抢焦点、不进任务栏；Windows 11 上再加一点圆角。界面库有时会改回去，所以每次都确认。
#[cfg(windows)]
fn keep_out_of_the_way(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::*;
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let window = HWND(handle.hwnd.get() as *mut _);
    unsafe {
        let (style, wanted) =
            (GetWindowLongPtrW(window, GWL_EXSTYLE), (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize);
        if style & wanted != wanted {
            SetWindowLongPtrW(window, GWL_EXSTYLE, style | wanted);
            let corner = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), 4);
        }
    }
}
