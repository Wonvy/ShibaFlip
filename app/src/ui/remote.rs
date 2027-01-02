//! 远程窗口：显示对方的画面，并把键鼠操作送过去。
use super::*;
use eframe::egui::{Align2, CursorIcon, Event as Input, PointerButton, Rect, Sense, TextureHandle, TextureOptions, ViewportCommand, pos2};
use serde_json::json;
use shibaflip::clipboard::{TransferDir, TransferProgress};
use shibaflip::desktop::{
    CURSOR_ALL, CURSOR_EW, CURSOR_HAND, CURSOR_NESW, CURSOR_NO, CURSOR_NS, CURSOR_NWSE, CURSOR_TEXT, CURSOR_WAIT,
};
use shibaflip::geometry::wanted;
use shibaflip::viewer::State;
use std::net::IpAddr;
use std::time::{Duration, Instant};

fn cursor_icon(shape: u8) -> CursorIcon {
    match shape {
        CURSOR_TEXT => CursorIcon::Text,
        CURSOR_HAND => CursorIcon::PointingHand,
        CURSOR_EW => CursorIcon::ResizeHorizontal,
        CURSOR_NS => CursorIcon::ResizeVertical,
        CURSOR_NWSE => CursorIcon::ResizeNwSe,
        CURSOR_NESW => CursorIcon::ResizeNeSw,
        CURSOR_ALL => CursorIcon::Move,
        CURSOR_WAIT => CursorIcon::Wait,
        CURSOR_NO => CursorIcon::NotAllowed,
        _ => CursorIcon::Default,
    }
}

fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub const NO_PICTURE: &str = "对方锁屏了，或没有录屏权限";

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("view")
}

/// 画面在显卡里的那一份，只更新变化的部分。
#[derive(Default)]
pub struct Screen(Option<TextureHandle>);

impl Screen {
    pub fn update(&mut self, stream: &Stream, ctx: &Context) {
        self.update_named("remote", stream, ctx);
    }

    pub fn update_named(&mut self, name: &str, stream: &Stream, ctx: &Context) {
        let Some(update) = stream.take() else { return };
        let size = [update.size.0, update.size.1];
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        let options = TextureOptions::LINEAR;
        if self.0.as_ref().is_none_or(|t| t.resolution() != size) {
            self.0 = Some(ctx.load_texture(name, egui::ColorImage::filled(size, Color32::BLACK), options));
        }
        if let Some(texture) = &mut self.0 {
            for patch in update.patches {
                // 严格边界校验，防止切屏或改分辨率瞬间因尺寸错位触发 egui 纹理断言闪退
                if patch.width == 0
                    || patch.height == 0
                    || patch.x.saturating_add(patch.width) > size[0]
                    || patch.y.saturating_add(patch.height) > size[1]
                    || patch.data.len() != patch.width * patch.height * 4
                {
                    continue;
                }
                let image = egui::ColorImage::from_rgba_premultiplied([patch.width, patch.height], &patch.data);
                texture.set_partial([patch.x, patch.y], image, options);
            }
        }
    }

    /// 等比例放在正中间，返回画面占的地方。
    pub fn draw(&self, ui: &Ui, area: Rect) -> Option<Rect> {
        let texture = self.0.as_ref()?;
        let size = texture.resolution_vec2();
        if size.x <= 0.0 || size.y <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
            return None;
        }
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
    pub peer_ip: Option<IpAddr>,
    via_wan: bool,
    full: bool,
    applied_os: bool,
    stream: Stream,
    screen: Screen,
    area: Area,
    asked: (u32, u32),
    /// 窗口大小变了，等停下来再告诉对方。
    resized: Option<Instant>,
    captured: bool,
    /// 只发送一次 ContentProtected，避免每帧重复调用 Win32 SetWindowDisplayAffinity 引发驱动异常。
    protected: bool,
    /// 窗口已经画过几次。先按普通窗口出现在正确的显示器上，再变成全屏。
    drawn: u8,
    /// 搬移到本机另一块显示器时的多帧过渡阶段（复用同一 GL 上下文，避免重建 viewport 导致闪退）。
    relocating: u8,
    /// 窗口刚打开、切全屏或跨屏搬移完成后主动拉取焦点的剩余重试次数。
    need_focus: u8,
    /// 当前本机转发给远程端且尚未抬起的鼠标按键位掩码（位 1..=5），避免经过浮层或失焦后远端按键卡死。
    pressed_buttons: u8,
    since: Instant,
    /// 切屏或文件同步时的短暂提示文字。
    notice: Option<(String, Instant)>,
}

impl View {
    pub fn viewport_id(&self) -> ViewportId {
        id()
    }

    pub fn screen_info(&self) -> (usize, usize) {
        self.stream.screen()
    }

    pub fn drop_files(&self, paths: Vec<PathBuf>, drop_at: Option<[f64; 2]>) {
        self.stream.drop_files(paths, drop_at);
    }

    /// 转发鼠标事件。返回是否需要立即为远程窗口拉取焦点（例如未聚焦时点击画面直通激活）。
    fn mouse(&mut self, ctx: &Context, place: Rect, focused: bool, over_overlay: bool, file_hover: bool, live: bool) -> bool {
        let remote = self.stream.remote();
        let ratio = |p: Pos2| {
            let at = (p - place.min) / place.size();
            [at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0)]
        };
        // 全屏远程时即使 Windows 未自动交出前台焦点，也允许直接移动/滚轮/点击；
        // 窗口模式下未聚焦时点击画面也会立刻直通点击并请求聚焦，不再吞掉第一次点击。
        let allow_hover = !over_overlay && !file_hover && (focused || (self.full && live));
        let allow_click = !over_overlay && !file_hover;
        let mut moved = None; // 鼠标再快，每次重画也只发最后的位置
        let mut want_focus = false;
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                Input::PointerMoved(at) => {
                    if allow_hover || (self.pressed_buttons != 0 && !file_hover) {
                        moved = Some(ratio(at));
                    }
                }
                Input::PointerButton { pos, button, pressed, .. } => {
                    let number = match button {
                        PointerButton::Primary => 1,
                        PointerButton::Middle => 2,
                        PointerButton::Secondary => 3,
                        PointerButton::Extra1 => 4,
                        PointerButton::Extra2 => 5,
                    };
                    let bit = 1u8 << number;
                    if pressed {
                        if allow_click && (focused || place.contains(pos)) {
                            moved = None;
                            self.pressed_buttons |= bit;
                            remote.send(json!({"m": ratio(pos), "b": [number, true]}));
                            if !focused {
                                want_focus = true;
                            }
                        }
                    } else if (self.pressed_buttons & bit) != 0 || allow_hover {
                        // 即使拖动时划过顶部悬停条或失焦，也必须把按键抬起发给对方，防止左键永久卡死
                        moved = None;
                        self.pressed_buttons &= !bit;
                        remote.send(json!({"m": ratio(pos), "b": [number, false]}));
                    }
                }
                Input::MouseWheel { unit, delta, .. } => {
                    if allow_hover {
                        let step = if unit == egui::MouseWheelUnit::Line { 120.0 } else { 2.4 };
                        remote.send(json!({"w": [(-delta.x * step).round(), (delta.y * step).round()]}));
                    }
                }
                _ => {}
            }
        }
        if let Some(at) = moved {
            remote.send(json!({"m": at}));
        }
        // 兜底：若本机已没有任何鼠标键按下，但仍有未配对抬起的远端按键，立刻全部释放
        if self.pressed_buttons != 0 && !ctx.input(|i| i.pointer.any_down()) {
            for number in 1..=5u8 {
                if (self.pressed_buttons & (1u8 << number)) != 0 {
                    remote.send(json!({"b": [number, false]}));
                }
            }
            self.pressed_buttons = 0;
        }
        want_focus
    }
}

impl App {
    pub fn open_view(&mut self, side: &str, target: Target, area: Area, ctx: &Context) {
        // 窗口不关，只换画面，所以切换很快
        let old = self.view.take();
        let (area, drawn, protected) = old.as_ref().map_or((area, 0, false), |v| (v.area, v.drawn, v.protected));
        let full = self.settings.prefers_full(side, false);
        let window = match &old {
            Some(view) => view.asked,
            None => {
                let share = if full { 1.0 } else { 2.0 / 3.0 } * ctx.pixels_per_point() / unit(ctx);
                ((area.width as f32 * share) as u32, (area.height as f32 * share) as u32)
            }
        };
        let asked = if old.is_some() { window } else { wanted(window, self.settings.height) };
        let peer_ip = target.peer_ip();
        let via_wan = !target.is_lan();
        self.capture(None);
        let stream = Stream::start_view_from(
            target,
            &self.settings.this_pc,
            &self.settings.lan_code,
            asked,
            60.0,
            self.settings.audio,
            self.notify.clone(),
        );
        let screen = Screen::default();
        let (side, captured) = (side.to_string(), false);
        self.view = Some(View {
            side,
            peer_ip,
            via_wan,
            full,
            applied_os: false,
            stream,
            screen,
            area,
            asked,
            resized: None,
            captured,
            protected,
            drawn,
            relocating: 0,
            need_focus: 4,
            pressed_buttons: 0,
            since: Instant::now(),
            notice: None,
        });
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
        #[cfg(target_os = "macos")]
        desktop::mac::raise_bar();
        ctx.request_repaint();
    }

    pub fn close_view(&mut self) {
        if let Some(view) = self.view.take() {
            view.stream.remote().send(json!({"release": true}));
            self.capture(None);
        }
    }

    /// 切换屏幕：对方是多屏时切换对方屏幕；对方只有单屏而本机是多屏时，把远程窗口移到本机另一块屏幕。
    pub fn next_screen(&mut self, ctx: &Context) {
        let Some(view) = &mut self.view else { return };
        let (screen, count) = view.stream.screen();
        if count > 1 {
            let next = (screen + 1) % count;
            view.stream.remote().send(json!({"screen": next}));
            view.need_focus = view.need_focus.max(2);
            view.notice = Some((tf("屏幕 {} / {}", &[&(next + 1), &count]), Instant::now() + Duration::from_secs(2)));
            log::info("ui", format!("switched remote display of {} to {}/{}", view.side, next + 1, count));
            ctx.request_repaint();
            return;
        }
        let local = desktop::screens();
        if local.len() > 1 {
            let current = local.iter().position(|a| *a == view.area).unwrap_or(0);
            let next_idx = (current + 1) % local.len();
            view.area = local[next_idx];
            view.relocating = 1;
            view.need_focus = 4;
            view.resized = None;
            view.notice = Some((tf("已移到屏幕 {} / {}", &[&(next_idx + 1), &local.len()]), Instant::now() + Duration::from_secs(2)));
            log::info(
                "ui",
                format!("moving remote view of {} to local display {}/{} ({:?})", view.side, next_idx + 1, local.len(), view.area),
            );
            ctx.request_repaint();
            return;
        }
        view.notice = Some((t("对方和本机都只有一个屏幕").into(), Instant::now() + Duration::from_secs(2)));
        ctx.request_repaint();
    }

    pub fn is_view_full(&self) -> bool {
        self.view.as_ref().map_or(self.settings.full, |v| v.full)
    }

    pub fn set_full(&mut self, full: bool) {
        if let Some(view) = &mut self.view {
            view.full = full;
            view.need_focus = view.need_focus.max(3);
            self.settings.set_windowed(&view.side, !full);
        } else {
            self.settings.full = full;
        }
        self.save();
    }

    pub fn toggle_windowed(&mut self, side: &str) {
        let now_windowed = !self.settings.windowed.contains(side);
        self.settings.set_windowed(side, now_windowed);
        if let Some(view) = &mut self.view
            && view.side == side
        {
            view.full = !now_windowed;
        }
        self.save();
    }

    pub fn set_audio(&mut self, on: bool) {
        self.settings.audio = on;
        self.save();
        if let Some(view) = &self.view {
            view.stream.set_audio(on);
        }
    }

    pub fn toast(&mut self, text: String) {
        if let Some(view) = &mut self.view {
            view.notice = Some((text, Instant::now() + Duration::from_secs(3)));
        } else {
            self.bar.hint(&text);
            self.say(text);
        }
    }

    fn capture(&self, _view: Option<&View>) {
        #[cfg(any(windows, target_os = "macos"))]
        self.hook.capture(_view.map(|v| v.stream.remote()));
    }

    pub fn view_window(&mut self, ctx: &Context) {
        let Some(mut view) = self.view.take() else { return };
        if !view.applied_os {
            let os = view.stream.peer_os();
            if !os.is_empty() {
                view.applied_os = true;
                view.full = self.settings.prefers_full(&view.side, os == "linux");
            }
        }
        let (area, scale) = (view.area, unit(ctx));
        let win_w = ((area.width as f32 * 0.72).min(1280.0) / scale).max(640.0);
        let win_h = ((area.height as f32 * 0.72).min(760.0) / scale).max(400.0);
        let pos_x = area.x as f32 / scale + (area.width as f32 / scale - win_w).max(0.0) / 2.0;
        let pos_y = area.y as f32 / scale + (area.height as f32 / scale - win_h).max(0.0) / 2.0;
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.settings.name(&view.side))
            .with_icon(ICON.clone())
            .with_transparent(false)
            .with_active(true)
            .with_inner_size(vec2(win_w, win_h))
            .with_position(pos2(pos_x, pos_y));
        if view.drawn >= 2 && view.relocating == 0 {
            builder = builder.with_fullscreen(view.full);
        }
        let mut keep = true;
        let mut toggle_full = false;
        let mut toggle_audio = false;
        let mut switch_screen = false;
        let mut cancel_xfer = false;
        let peer_name = self.settings.name(&view.side);
        let audio_on = self.settings.audio;
        let shortcut_mod = self.settings.shortcut_mod;
        let local_screens = desktop::screens().len();
        let active_transfer: Option<TransferProgress> = self.transfer.clone().filter(|t| t.active && t.total_bytes > 0);
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            if !view.protected {
                view.protected = true;
                ctx.send_viewport_cmd(ViewportCommand::ContentProtected(true));
            }
            if view.drawn < 2 {
                view.drawn += 1;
                #[cfg(target_os = "macos")]
                if view.drawn == 2 {
                    desktop::mac::raise_bar();
                }
                ctx.request_repaint();
            }
            // 安全地将现有远程窗口移到另一块本地显示器（退出全屏 -> 移动位置 -> 恢复全屏）
            if view.relocating > 0 {
                match view.relocating {
                    1 => {
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                        view.relocating = 2;
                    }
                    2 => {
                        let scale = unit(&ctx);
                        let pos = pos2(
                            (area.x as f32 + area.width as f32 / 6.0) / scale,
                            (area.y as f32 + area.height as f32 / 6.0) / scale,
                        );
                        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                        view.relocating = 3;
                    }
                    _ => {
                        if view.full {
                            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                        }
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        view.relocating = 0;
                        view.need_focus = 4;
                    }
                }
                ctx.request_repaint();
            }
            let window = ui.max_rect();
            ui.painter().rect_filled(window, 0.0, Color32::BLACK);
            view.screen.update(&view.stream, &ctx);
            let place = view.screen.draw(ui, window);

            // 支持直接拖文件到远程画面任意位置：拖拽时实时同步对方光标位置，松手后传输并在对应落点粘贴
            let (file_hover, dropped_paths): (bool, Vec<PathBuf>) = ctx.input(|i| {
                let paths = i
                    .raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect();
                (!i.raw.hovered_files.is_empty(), paths)
            });
            let drag_ratio = |rect: Rect| {
                let scale = unit(&ctx);
                let outer = ctx.input(|i| i.viewport().outer_rect.map_or(Pos2::ZERO, |r| r.min));
                let spot = desktop::cursor()
                    .map(|(cx, cy)| pos2(cx as f32 / scale - outer.x, cy as f32 / scale - outer.y))
                    .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
                    .unwrap_or_else(|| rect.center());
                let rel = (spot - rect.min) / rect.size();
                [rel.x.clamp(0.0, 1.0) as f64, rel.y.clamp(0.0, 1.0) as f64]
            };
            if file_hover {
                if let Some(rect) = place {
                    let rel = drag_ratio(rect);
                    view.stream.remote().send(json!({"m": [rel[0] as f32, rel[1] as f32]}));
                }
                ui.painter().rect_stroke(window.shrink(6.0), 10.0, (2.5, Color32::from_white_alpha(210)), egui::StrokeKind::Inside);
                let label = t("松开鼠标，将文件复制到此处");
                let galley = ui.painter().layout_no_wrap(label.into(), FontId::proportional(14.5), Color32::WHITE);
                let pill = Align2::CENTER_TOP.anchor_size(window.center_top() + vec2(0.0, 22.0), galley.size());
                ui.painter().rect_filled(pill.expand2(vec2(18.0, 9.0)), 10.0, Color32::from_black_alpha(205));
                ui.painter().galley(pill.min, galley, Color32::WHITE);
                ctx.request_repaint_after(Duration::from_millis(25));
            }
            if !dropped_paths.is_empty() {
                let drop_at = place.map(drag_ratio);
                log::info("ui", format!("files dropped onto remote view {} ({} item(s), at={drop_at:?})", view.side, dropped_paths.len()));
                view.stream.drop_files(dropped_paths, drop_at);
            }
            let stream_state = view.stream.state();
            let text = match stream_state {
                State::Connecting if view.via_wan => t("通过远程通道连接中…"),
                State::Connecting => t("正在连接…"),
                State::Blocked => t(NO_PICTURE),
                State::Live | State::Reconnecting => "",
                State::Closed => {
                    keep = false;
                    ""
                }
            };
            if !text.is_empty() {
                ui.painter().text(window.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), Color32::from_gray(0x99));
            }
            let mut over_overlay = false;
            // 断线自动重连遮罩胶囊：保留最后一帧画面，同时允许随时点断开
            if stream_state == State::Reconnecting {
                let box_rect = Rect::from_center_size(window.center(), vec2(270.0, 44.0));
                ui.painter().rect_filled(box_rect, 12.0, Color32::from_rgba_unmultiplied(18, 18, 22, 225));
                ui.painter().rect_stroke(box_rect, 12.0, (1.0, Color32::from_white_alpha(38)), egui::StrokeKind::Inside);
                let mut ui_box = ui.new_child(egui::UiBuilder::new().max_rect(box_rect.shrink2(vec2(14.0, 6.0))));
                ui_box.horizontal_centered(|ui| {
                    ui.label(egui::RichText::new(t("正在自动重连…")).size(13.0).color(Color32::WHITE));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = egui::Button::new(egui::RichText::new(t("断开连接")).size(12.0).color(Color32::from_rgb(0xFC, 0xA5, 0xA5)))
                            .fill(Color32::from_white_alpha(20))
                            .corner_radius(6.0);
                        if ui.add(btn).clicked() {
                            keep = false;
                        }
                    });
                });
                over_overlay = true;
                ctx.request_repaint_after(Duration::from_millis(120));
            }
            // 对方有多块显示器时，在右上角提供极简悬浮切屏小条（不抢焦点）
            let (cur_screen, screen_count) = view.stream.screen();
            if screen_count > 1 && text.is_empty() {
                let pill_w = screen_count as f32 * 26.0 + 8.0;
                let pill_rect = Rect::from_min_size(pos2(window.max.x - pill_w - 14.0, window.min.y + 12.0), vec2(pill_w, 24.0));
                if ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| pill_rect.contains(p)) {
                    over_overlay = true;
                }
                ui.painter().rect_filled(pill_rect, 12.0, Color32::from_black_alpha(150));
                for idx in 0..screen_count {
                    let btn = Rect::from_min_size(pos2(pill_rect.min.x + 4.0 + idx as f32 * 26.0, pill_rect.min.y + 3.0), vec2(24.0, 18.0));
                    let resp = ui.interact(btn, ui.scope_id().with(("disp", idx)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    let active = idx == cur_screen;
                    if active {
                        ui.painter().rect_filled(btn, 9.0, Color32::WHITE);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(btn, 9.0, Color32::from_white_alpha(45));
                    }
                    ui.painter().text(
                        btn.center(),
                        Align2::CENTER_CENTER,
                        (idx + 1).to_string(),
                        FontId::proportional(11.0),
                        if active { Color32::from_gray(0x1A) } else { Color32::WHITE },
                    );
                    if resp.clicked() {
                        over_overlay = true;
                        if idx != cur_screen {
                            view.stream.remote().send(json!({"screen": idx}));
                            view.notice = Some((tf("屏幕 {} / {}", &[&(idx + 1), &screen_count]), Instant::now() + Duration::from_secs(2)));
                            log::info("ui", format!("switched remote display of {} to {}/{}", view.side, idx + 1, screen_count));
                        }
                    }
                }
            }
            // 顶部极简悬停控制条：鼠标靠近远程窗口顶部边缘时柔和淡出（按住拖拽窗口时不弹出，防止吞掉拖拽释放）
            let pointer_pos = ctx.input(|i| i.pointer.latest_pos());
            let near_top = stream_state == State::Live
                && !file_hover
                && view.pressed_buttons == 0
                && pointer_pos.is_some_and(|p| {
                    p.y <= window.min.y + 52.0 && (p.x - window.center().x).abs() <= 210.0
                });
            let bar_alpha = ctx.animate_bool_with_time_and_easing(
                egui::Id::unique(("remote-top-bar", &view.side)),
                near_top,
                0.15,
                egui::emath::easing::cubic_out,
            );
            if bar_alpha > 0.02 {
                let has_multi = screen_count > 1 || local_screens > 1;
                let pill_w = if has_multi { 340.0 } else { 286.0 };
                let pill_h = 30.0;
                let top_y = window.min.y + 8.0 - (1.0 - bar_alpha) * 10.0;
                let pill_rect = Rect::from_center_size(pos2(window.center().x, top_y + pill_h * 0.5), vec2(pill_w, pill_h));
                if pointer_pos.is_some_and(|p| pill_rect.expand(4.0).contains(p)) {
                    over_overlay = true;
                }
                ui.painter().rect_filled(pill_rect, 15.0, Color32::from_rgba_unmultiplied(20, 20, 24, (215.0 * bar_alpha) as u8));
                ui.painter().rect_stroke(pill_rect, 15.0, (1.0, Color32::from_white_alpha((36.0 * bar_alpha) as u8)), egui::StrokeKind::Inside);
                let mut tb = ui.new_child(egui::UiBuilder::new().max_rect(pill_rect.shrink2(vec2(10.0, 3.0))));
                tb.set_opacity(bar_alpha);
                tb.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let fps = view.stream.fps();
                    let label = if fps > 0 { format!("{peer_name} · {fps}fps") } else { peer_name.clone() };
                    ui.add(egui::Label::new(egui::RichText::new(label).size(11.5).color(Color32::from_gray(0xD8))).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let pill_btn = |ui: &mut Ui, text: &str, col: Color32| {
                            ui.add(
                                egui::Button::new(egui::RichText::new(text).size(11.5).color(col))
                                    .fill(Color32::from_white_alpha(22))
                                    .corner_radius(10.0)
                                    .min_size(vec2(0.0, 22.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                        };
                        if pill_btn(ui, t("断开"), Color32::from_rgb(0xFC, 0xA5, 0xA5)).clicked() {
                            keep = false;
                            over_overlay = true;
                        }
                        if has_multi && pill_btn(ui, t("切屏"), Color32::WHITE).clicked() {
                            switch_screen = true;
                            over_overlay = true;
                        }
                        if pill_btn(ui, if audio_on { t("声音") } else { t("静音") }, if audio_on { Color32::WHITE } else { Color32::from_gray(0x9A) }).clicked() {
                            toggle_audio = true;
                            over_overlay = true;
                        }
                        if pill_btn(ui, if view.full { t("窗口") } else { t("全屏") }, Color32::WHITE).clicked() {
                            toggle_full = true;
                            over_overlay = true;
                        }
                    });
                });
            }
            // 大文件同步/拖拽进度卡片（右下角，带取消按钮）
            if let Some(xfer) = &active_transfer {
                let card = Rect::from_min_size(pos2(window.max.x - 252.0, window.max.y - 68.0), vec2(236.0, 52.0));
                if pointer_pos.is_some_and(|p| card.contains(p)) {
                    over_overlay = true;
                }
                ui.painter().rect_filled(card, 10.0, Color32::from_rgba_unmultiplied(20, 20, 24, 225));
                ui.painter().rect_stroke(card, 10.0, (1.0, Color32::from_white_alpha(36)), egui::StrokeKind::Inside);
                let mut pb = ui.new_child(egui::UiBuilder::new().max_rect(card.shrink2(vec2(10.0, 7.0))));
                pb.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        let title = match xfer.dir {
                            TransferDir::Sending => tf("正在同步 {} 个文件…", &[&xfer.files]),
                            TransferDir::Receiving => tf("正在接收 {} 个文件…", &[&xfer.files]),
                        };
                        ui.add(egui::Label::new(egui::RichText::new(title).size(11.5).color(Color32::WHITE)).truncate());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let cancel = egui::Button::new(egui::RichText::new(t("取消")).size(11.0).color(Color32::from_rgb(0xFC, 0xA5, 0xA5)))
                                .frame_when_inactive(false)
                                .min_size(vec2(0.0, 18.0));
                            if ui.add(cancel).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                cancel_xfer = true;
                                over_overlay = true;
                            }
                        });
                    });
                    let frac = (xfer.done_bytes as f32 / xfer.total_bytes.max(1) as f32).clamp(0.0, 1.0);
                    let bar_rect = ui.allocate_space(vec2(ui.available_width(), 5.0)).1;
                    ui.painter().rect_filled(bar_rect, 2.5, Color32::from_white_alpha(32));
                    let fill_rect = Rect::from_min_size(bar_rect.min, vec2(bar_rect.width() * frac, bar_rect.height()));
                    ui.painter().rect_filled(fill_rect, 2.5, Color32::from_rgb(0x38, 0xBD, 0xF8));
                    ui.label(
                        egui::RichText::new(format!("{} / {}", fmt_bytes(xfer.done_bytes), fmt_bytes(xfer.total_bytes)))
                            .size(10.0)
                            .color(Color32::from_gray(0xA0)),
                    );
                });
                ctx.request_repaint_after(Duration::from_millis(80));
            }
            // 刚进来时告诉用户怎么回去
            let left = 5.0 - view.since.elapsed().as_secs_f32();
            if left > 0.0 && text.is_empty() {
                let number = self.settings.ordered().iter().position(|s| *s == self.settings.this_pc).map_or(1, |n| n + 1);
                let words = tf("回到本机：点悬浮条上的 {}，或按 {}", &[&self.settings.this_pc, &keyboard::label(shortcut_mod, &number.to_string())]);
                let strength = left.min(1.0);
                let words = ui.painter().layout_no_wrap(words, FontId::proportional(14.0), Color32::WHITE.gamma_multiply(strength));
                let place = Align2::CENTER_BOTTOM.anchor_size(window.center_bottom() - vec2(0.0, 40.0), words.size());
                ui.painter().rect_filled(place.expand2(vec2(16.0, 10.0)), 10.0, Color32::from_black_alpha((190.0 * strength) as u8));
                ui.painter().galley(place.min, words, Color32::WHITE);
                ctx.request_repaint_after(Duration::from_millis(if left > 1.0 { 200 } else { 30 }));
            }
            // 切屏或文件同步时的短暂浮层提示
            if let Some((words, until)) = &view.notice {
                let remain = until.saturating_duration_since(Instant::now()).as_secs_f32();
                if remain > 0.0 {
                    let strength = (remain * 2.0).min(1.0);
                    let galley = ui.painter().layout_no_wrap(words.clone(), FontId::proportional(14.0), Color32::WHITE.gamma_multiply(strength));
                    let spot = Align2::CENTER_TOP.anchor_size(window.center_top() + vec2(0.0, 46.0), galley.size());
                    ui.painter().rect_filled(spot.expand2(vec2(16.0, 8.0)), 10.0, Color32::from_black_alpha((190.0 * strength) as u8));
                    ui.painter().galley(spot.min, galley, Color32::WHITE);
                    ctx.request_repaint_after(Duration::from_millis(if remain > 0.5 { 120 } else { 30 }));
                } else {
                    view.notice = None;
                }
            }
            // 拖动边框时别一直请求
            let size = wanted(pixels(&ctx), self.settings.height);
            if size == view.asked || view.drawn < 2 || view.relocating > 0 {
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
            // 窗口真正建好并完成全屏/跨屏搬移后主动拉取焦点（修复 open_view 在窗口未创建前发 Focus 被丢弃的问题）
            if view.drawn >= 2 && view.relocating == 0 && view.need_focus > 0 {
                if focused {
                    view.need_focus = 0;
                } else {
                    view.need_focus -= 1;
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
            }
            if let Some(place) = place {
                let live = stream_state == State::Live;
                if live && !over_overlay && !file_hover && (focused || view.full) {
                    ctx.set_cursor_icon(cursor_icon(view.stream.cursor_shape()));
                }
                if view.mouse(&ctx, place, focused, over_overlay, file_hover, live) {
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    view.need_focus = view.need_focus.max(2);
                }
            }
            if focused != view.captured {
                view.captured = focused;
                self.capture(focused.then_some(&view));
                if !focused {
                    view.pressed_buttons = 0;
                    view.stream.remote().send(json!({"release": true}));
                }
            }
        });
        if cancel_xfer {
            view.stream.cancel_transfer();
            self.transfer = None;
        }
        if view.stream.state() == State::Closed {
            let text = tf("{}：远程画面已断开", &[&self.settings.name(&view.side)]);
            self.bar.hint(&text);
            self.say(text);
        }
        self.view = Some(view);
        if toggle_full {
            let next = !self.is_view_full();
            self.set_full(next);
        }
        if toggle_audio {
            self.set_audio(!self.settings.audio);
        }
        if switch_screen {
            self.next_screen(ctx);
        }
        if !keep {
            self.close_view();
            ctx.request_repaint();
        }
    }
}
