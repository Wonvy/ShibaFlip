//! 远程窗口：显示对方的画面，并把键鼠操作送过去。
use super::*;
use eframe::egui::{Align2, Event as Input, PointerButton, Rect, TextureHandle, TextureOptions, ViewportCommand, pos2};
use serde_json::json;
use shibaflip::geometry::wanted;
use shibaflip::viewer::State;
use std::time::{Duration, Instant};

pub const NO_PICTURE: &str = "对方锁屏了，或没有录屏权限";

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("view")
}

/// 画面在显卡里的那一份，只更新变化的部分。
#[derive(Default)]
pub struct Screen(Option<TextureHandle>);

impl Screen {
    pub fn update(&mut self, stream: &Stream, ctx: &Context) {
        let Some(update) = stream.take() else { return };
        let size = [update.size.0, update.size.1];
        let options = TextureOptions::LINEAR;
        if self.0.as_ref().is_none_or(|t| t.resolution() != size) {
            self.0 = Some(ctx.load_texture("remote", egui::ColorImage::filled(size, Color32::BLACK), options));
        }
        if let Some(texture) = &mut self.0 {
            for patch in update.patches {
                let image = egui::ColorImage::from_rgba_premultiplied([patch.width, patch.height], &patch.data);
                texture.set_partial([patch.x, patch.y], image, options);
            }
        }
    }

    /// 等比例放在正中间，返回画面占的地方。
    pub fn draw(&self, ui: &Ui, area: Rect) -> Option<Rect> {
        let texture = self.0.as_ref()?;
        let size = texture.resolution_vec2();
        let scale = ui.ctx().pixels_per_point();
        let mut size = size * (area.width() / size.x).min(area.height() / size.y);
        let real = texture.resolution_vec2() / scale;
        if (size - real).abs().max_elem() * scale < 1.5 {
            size = real; // 大小正好时一点对一点，字最清楚
        }
        let corner = ((area.center() - size / 2.0).to_vec2() * scale).round() / scale;
        let place = Rect::from_min_size(corner.to_pos2(), size);
        ui.painter().image(texture.id(), place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        Some(place)
    }
}

pub struct View {
    pub side: String,
    stream: Stream,
    screen: Screen,
    area: Area,
    asked: (u32, u32),
    /// 窗口大小变了，等停下来再告诉对方。
    resized: Option<Instant>,
    captured: bool,
    /// 窗口已经画过几次。先按普通窗口出现在正确的显示器上，再变成全屏。
    drawn: u8,
    since: Instant,
}

impl View {
    pub fn next_screen(&self) {
        let (screen, count) = self.stream.screen();
        if count > 1 {
            self.stream.remote().send(json!({"screen": (screen + 1) % count}));
        }
    }

    fn mouse(&self, ctx: &Context, place: Rect) {
        let remote = self.stream.remote();
        let ratio = |p: Pos2| {
            let at = (p - place.min) / place.size();
            [at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0)]
        };
        let mut moved = None; // 鼠标再快，每次重画也只发最后的位置
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                Input::PointerMoved(at) => moved = Some(ratio(at)),
                Input::PointerButton { pos, button, pressed, .. } => {
                    moved = None;
                    let number = match button {
                        PointerButton::Primary => 1,
                        PointerButton::Middle => 2,
                        PointerButton::Secondary => 3,
                        PointerButton::Extra1 => 4,
                        PointerButton::Extra2 => 5,
                    };
                    remote.send(json!({"m": ratio(pos), "b": [number, pressed]}));
                }
                Input::MouseWheel { unit, delta, .. } => {
                    let step = if unit == egui::MouseWheelUnit::Line { 120.0 } else { 2.4 };
                    remote.send(json!({"w": [(-delta.x * step).round(), (delta.y * step).round()]}));
                }
                _ => {}
            }
        }
        if let Some(at) = moved {
            remote.send(json!({"m": at}));
        }
    }
}

impl App {
    pub fn open_view(&mut self, side: &str, address: SocketAddr, area: Area, ctx: &Context) {
        // 窗口不关，只换画面，所以切换很快
        let old = self.view.take();
        let (area, drawn) = old.as_ref().map_or((area, 0), |v| (v.area, v.drawn));
        let window = match &old {
            Some(view) => view.asked,
            None => {
                let share = if self.settings.full { 1.0 } else { 2.0 / 3.0 } * ctx.pixels_per_point() / unit(ctx);
                ((area.width as f32 * share) as u32, (area.height as f32 * share) as u32)
            }
        };
        let asked = if old.is_some() { window } else { wanted(window, self.settings.height) };
        self.capture(None);
        let stream = Stream::start(address, &self.settings.lan_code, "view", asked, 60.0, self.notify.clone());
        let screen = Screen::default();
        let (side, captured) = (side.to_string(), false);
        self.view = Some(View { side, stream, screen, area, asked, resized: None, captured, drawn, since: Instant::now() });
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    pub fn close_view(&mut self) {
        if let Some(view) = self.view.take() {
            view.stream.remote().send(json!({"release": true}));
            self.capture(None);
        }
    }

    pub fn set_full(&mut self, full: bool) {
        self.settings.full = full;
        self.save();
    }

    fn capture(&self, _view: Option<&View>) {
        #[cfg(any(windows, target_os = "macos"))]
        self.hook.capture(_view.map(|v| v.stream.remote()));
    }

    pub fn view_window(&mut self, ctx: &Context) {
        let Some(mut view) = self.view.take() else { return };
        let (area, scale) = (view.area, unit(ctx));
        let part = |of: i32, share: f32| of as f32 * share / scale;
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.settings.name(&view.side))
            .with_icon(ICON.clone())
            .with_inner_size(vec2(part(area.width, 2.0 / 3.0), part(area.height, 2.0 / 3.0)))
            .with_position(pos2(part(area.x, 1.0) + part(area.width, 1.0 / 6.0), part(area.y, 1.0) + part(area.height, 1.0 / 6.0)));
        if view.drawn >= 2 {
            builder = builder.with_fullscreen(self.settings.full);
        }
        let mut keep = true;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            if view.drawn < 2 {
                view.drawn += 1;
                ctx.request_repaint();
            }
            let window = ui.max_rect();
            ui.painter().rect_filled(window, 0.0, Color32::BLACK);
            view.screen.update(&view.stream, &ctx);
            let place = view.screen.draw(ui, window);
            let text = match view.stream.state() {
                State::Connecting => t("正在连接…"),
                State::Blocked => t(NO_PICTURE),
                State::Live => "",
                State::Closed => {
                    keep = false;
                    ""
                }
            };
            if !text.is_empty() {
                ui.painter().text(window.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), Color32::from_gray(0x99));
            }
            // 刚进来时告诉用户怎么回去
            let left = 5.0 - view.since.elapsed().as_secs_f32();
            if left > 0.0 && text.is_empty() {
                let number = self.settings.ordered().iter().position(|s| *s == self.settings.this_pc).map_or(1, |n| n + 1);
                let words = tf("回到本机：点悬浮条上的 {}，或按 {}", &[&self.settings.this_pc, &keyboard::label(&number.to_string())]);
                let strength = left.min(1.0);
                let words = ui.painter().layout_no_wrap(words, FontId::proportional(14.0), Color32::WHITE.gamma_multiply(strength));
                let place = Align2::CENTER_BOTTOM.anchor_size(window.center_bottom() - vec2(0.0, 40.0), words.size());
                ui.painter().rect_filled(place.expand2(vec2(16.0, 10.0)), 10.0, Color32::from_black_alpha((190.0 * strength) as u8));
                ui.painter().galley(place.min, words, Color32::WHITE);
                ctx.request_repaint_after(Duration::from_millis(if left > 1.0 { 200 } else { 30 }));
            }
            // 拖动边框时别一直请求
            let size = wanted(pixels(&ctx), self.settings.height);
            if size == view.asked || view.drawn < 2 {
                view.resized = None;
            } else {
                let since = *view.resized.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(200) {
                    (view.asked, view.resized) = (size, None);
                    view.stream.remote().send(json!({"size": [size.0, size.1]}));
                } else {
                    ctx.request_repaint_after(Duration::from_millis(210));
                }
            }
            let (focused, closing) = ctx.input(|i| (i.viewport().focused == Some(true), i.viewport().close_requested()));
            keep &= !closing;
            if let (Some(place), true) = (place, focused) {
                view.mouse(&ctx, place);
            }
            if focused != view.captured {
                view.captured = focused;
                self.capture(focused.then_some(&view));
                if !focused {
                    view.stream.remote().send(json!({"release": true}));
                }
            }
        });
        if view.stream.state() == State::Closed {
            let text = tf("{}：远程画面已断开", &[&self.settings.name(&view.side)]);
            self.bar.hint(&text);
            self.say(text);
        }
        self.view = Some(view);
        if !keep {
            self.close_view();
            ctx.request_repaint();
        }
    }
}
