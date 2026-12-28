//! 悬浮条：极小的一条，点一下切换，拖动换位置，停在上面显示那台电脑的画面。
use super::*;
use eframe::egui::{Align2, Rect, Sense, ViewportCommand, pos2};
use remote::Screen;
use shibaflip::geometry::{from_ratio, to_ratio};
use shibaflip::settings::{HEIGHTS, now};
use shibaflip::viewer::State;
use std::time::{Duration, Instant};

const BAR: &str = "ShibaFlip-bar";
const PER_ROW: usize = 12;
const CELL: egui::Vec2 = vec2(30.0, 26.0);
/// 开启“自动隐藏”后收起时的极细边条高度（保留足够命中高度，鼠标划过即可秒展开）。
const PEEK_HEIGHT: f32 = 8.0;
const PREVIEW: egui::Vec2 = vec2(320.0, 180.0);
const MENU_WIDTH: f32 = 216.0;
const GAP: f32 = 4.0;
/// 弹出时从下面这么远滑上来。
const SLIDE: f32 = 8.0;

pub fn builder() -> egui::ViewportBuilder {
    // Mac 用第一个标题当软件的名字，所以稍后再改成悬浮条自己的；不留透明外框，避免 Windows DWM 画出底框或红块
    floating(if cfg!(target_os = "macos") { "ShibaFlip" } else { BAR }).with_active(false)
}

struct Preview {
    side: String,
    screen: Result<(Stream, Screen), &'static str>,
    since: Instant,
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
    /// 深色的那一格现在画在哪里。
    block: Option<egui::Vec2>,
    /// 拖着文件悬停在悬浮条某一格上时的计时，满 300ms 自动切到对方画面以便无缝落点。
    file_drag: Option<(String, Instant)>,
    /// 滚轮切换累计量（适配触控板平滑滚动）与防连跳冷却。
    wheel_acc: f32,
    wheel_at: Option<Instant>,
    /// 自动贴边隐藏：离开计时、当前是否收起、展开时刻（用于柔和淡入）。
    idle_since: Option<Instant>,
    collapsed: bool,
    expanded_at: Option<Instant>,
    /// 上一次记录的显示器工作区列表与自检时间，用于分辨率变更/插拔屏/休眠唤醒后自动把越界悬浮条拉回屏幕内。
    last_screens: Vec<Area>,
    last_guard: Option<Instant>,
    last_topmost: Option<Instant>,
    preview_protected: Option<bool>,
    menu_protected: Option<bool>,
}

#[derive(Default)]
struct Menu {
    focused: bool,
    since: Option<Instant>,
}

impl Bar {
    pub fn settle(&mut self) {
        self.settling = 8;
    }

    pub fn force_show_state(&mut self) {
        self.visible = None;
        self.collapsed = false;
        self.idle_since = None;
        self.settling = 8;
    }

    pub fn mark_hidden(&mut self) {
        self.visible = Some(false);
        self.collapsed = false;
        self.idle_since = None;
        self.quiet();
    }

    /// 主窗口没打开时，也要让人看到为什么没切过去。
    pub fn hint(&mut self, text: &str) {
        (self.preview, self.timer) = (None, None);
        self.hint = Some((text.to_string(), Instant::now() + Duration::from_millis(4000)));
    }

    fn wait(&mut self, ctx: &Context, delay: u64, side: Option<String>) {
        let delay = Duration::from_millis(delay);
        self.timer = Some((Instant::now() + delay, side));
        ctx.request_repaint_after(delay);
    }

    fn quiet(&mut self) {
        (self.pointed, self.timer, self.preview, self.hint) = (None, None, None, None);
        self.menu = None;
    }
}

impl App {
    fn bar_size(&self) -> egui::Vec2 {
        let count = self.settings.ordered().len().max(1);
        let h = if self.bar.collapsed { PEEK_HEIGHT } else { count.div_ceil(PER_ROW) as f32 * CELL.y };
        vec2(count.min(PER_ROW) as f32 * CELL.x, h)
    }

    pub fn bar_pixel_size(&self, ctx: &Context) -> (i32, i32) {
        let scale = unit(ctx);
        let size = self.bar_size() * scale;
        (size.x.round().max(30.0) as i32, size.y.round().max(8.0) as i32)
    }

    /// 获取悬浮条在桌面上的实际物理像素矩形（Windows 直接查 Win32 GetWindowRect，零 DPI 偏差）。
    fn current_bar_rect(&self, ctx: &Context) -> Option<(i32, i32, i32, i32)> {
        #[cfg(windows)]
        if let Some(r) = win_bar_rect() {
            return Some(r);
        }
        let scale = unit(ctx);
        let r = ctx.input_for(ViewportId::ROOT, |i| i.viewport().outer_rect)?;
        Some((
            (r.min.x * scale).round() as i32,
            (r.min.y * scale).round() as i32,
            (r.max.x * scale).round() as i32,
            (r.max.y * scale).round() as i32,
        ))
    }

    /// 悬浮条当前是否处于“找不到”的状态（已隐藏、自动收起、最小化、或坐标漂移到了所有活动屏幕之外）。
    pub fn is_bar_lost(&self, ctx: &Context) -> bool {
        if !self.settings.bar_shown || self.bar.collapsed {
            return true;
        }
        #[cfg(windows)]
        if !win_bar_visible() {
            return true;
        }
        let areas = desktop::work_screens();
        if areas.is_empty() {
            return false;
        }
        if let Some(rect) = self.current_bar_rect(ctx) {
            return !rect_is_visible_on(rect, &areas);
        }
        false
    }

    /// 计算保证完全落在可见显示器工作区内的安全桌面像素坐标。
    pub fn safe_bar_pos(&self, ctx: &Context, prefer_cursor_if_lost: bool) -> (i32, i32) {
        let areas = desktop::work_screens();
        let size = self.bar_pixel_size(ctx);
        let place = self.settings.place.unwrap_or([0.5, 0.0, 0.0]);
        let area = if !areas.is_empty() {
            let saved = self.settings.bar_at.filter(|&(x, y)| {
                areas.iter().any(|a| (a.x..a.x + a.width).contains(&x) && (a.y..a.y + a.height).contains(&y))
            });
            if let Some((x, y)) = saved {
                containing(&areas, x, y).unwrap_or(areas[0])
            } else if prefer_cursor_if_lost
                && let Some((cx, cy)) = desktop::cursor()
            {
                containing(&areas, cx, cy).unwrap_or(areas[0])
            } else {
                let (x, y) = self.settings.bar_at.unwrap_or_default();
                containing(&areas, x, y).unwrap_or(areas[0])
            }
        } else {
            self.bar_area(ctx)
        };
        from_ratio(area, size, place[0], place[1])
    }

    /// 强制把悬浮条显示出来、解除收起、拉回可见屏幕内并置顶（不抢当前窗口焦点）。
    pub fn reveal_bar(&mut self, ctx: &Context) {
        let lost = self.is_bar_lost(ctx);
        self.settings.bar_shown = true;
        self.bar.force_show_state();
        let (x, y) = self.safe_bar_pos(ctx, lost);
        let size = self.bar_size();
        let scale = unit(ctx);
        self.settings.bar_at = Some((x, y));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::OuterPosition(pos2(x as f32, y as f32) / scale));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint_of(ViewportId::ROOT);
        #[cfg(windows)]
        {
            let (pw, ph) = self.bar_pixel_size(ctx);
            win_raise_bar(Some((x, y, pw, ph)));
        }
        #[cfg(target_os = "macos")]
        desktop::mac::raise_bar();
        log::info("bar", format!("revealed floating bar at ({x}, {y}), size={}x{}", size.x, size.y));
        self.save();
    }

    fn update_autohide(&mut self, ctx: &Context) {
        if !self.settings.bar_autohide {
            if self.bar.collapsed {
                self.bar.collapsed = false;
                self.bar.settle();
            }
            self.bar.idle_since = None;
            return;
        }
        let has_files = ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
        // 收起后直接用系统桌面光标 + 8px 容差检测悬停，防止窗口失焦或快速划过收起边条时收不到 WM_MOUSEMOVE
        let near_cursor = self.current_bar_rect(ctx).zip(desktop::cursor()).is_some_and(|((l, t, r, b), (cx, cy))| {
            let pad = if self.bar.collapsed { 8 } else { 2 };
            cx >= l - pad && cx <= r + pad && cy >= t - pad && cy <= b + pad
        });
        let engaged = mouse(ctx).is_some()
            || near_cursor
            || has_files
            || self.bar.held.is_some()
            || self.bar.menu.is_some()
            || self.bar.preview.is_some()
            || self.bar.hint.is_some()
            || self.bar.pointed.is_some();
        if engaged {
            self.bar.idle_since = None;
            if self.bar.collapsed {
                self.bar.collapsed = false;
                self.bar.expanded_at = Some(Instant::now());
                self.bar.settle();
                ctx.request_repaint();
            }
        } else if !self.bar.collapsed {
            let since = *self.bar.idle_since.get_or_insert_with(Instant::now);
            let delay = Duration::from_millis(750);
            if since.elapsed() >= delay {
                self.bar.collapsed = true;
                self.bar.settle();
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(delay - since.elapsed());
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    /// 定期及显示器变更时自检：一旦分辨率变化、拔掉副屏或坐标漂到屏幕外，立刻拉回可见工作区并维持置顶。
    fn guard_bar_visibility(&mut self, ctx: &Context) {
        if self.bar.held.is_some() {
            return;
        }
        let display_changed = take_display_changed();
        let due = display_changed || self.bar.last_guard.is_none_or(|t| t.elapsed() >= Duration::from_millis(1500));
        if due {
            self.bar.last_guard = Some(Instant::now());
            let screens = desktop::work_screens();
            if !screens.is_empty() {
                let topology_changed = !self.bar.last_screens.is_empty() && self.bar.last_screens != screens;
                self.bar.last_screens = screens.clone();
                let offscreen = self.current_bar_rect(ctx).is_some_and(|r| !rect_is_visible_on(r, &screens));
                if display_changed || topology_changed || offscreen {
                    let (x, y) = self.safe_bar_pos(ctx, offscreen);
                    self.settings.bar_at = Some((x, y));
                    log::info(
                        "bar",
                        format!(
                            "rescued floating bar to ({x}, {y}) (display_changed={display_changed} topology_changed={topology_changed} offscreen={offscreen})"
                        ),
                    );
                    put_at(ctx, x, y);
                    #[cfg(windows)]
                    {
                        let (pw, ph) = self.bar_pixel_size(ctx);
                        win_raise_bar(Some((x, y, pw, ph)));
                    }
                    self.bar.settle();
                }
            }
        }
        if self.bar.menu.is_none() && self.bar.last_topmost.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
            self.bar.last_topmost = Some(Instant::now());
            #[cfg(windows)]
            win_keep_topmost();
        }
        ctx.request_repaint_after(Duration::from_millis(1500));
    }

    pub fn bar_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(windows)]
        record_bar_hwnd(frame);
        if self.bar.visible.is_none() {
            ctx.send_viewport_cmd(ViewportCommand::Title(BAR.into()));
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
        #[cfg(target_os = "macos")]
        {
            desktop::mac::float_everywhere();
            // 有小画面时，连它一起看着
            let bar = ctx.input(|i| i.viewport().outer_rect).unwrap_or(Rect::ZERO);
            let more = if self.bar.preview.is_some() { PREVIEW + vec2(40.0, 40.0) } else { egui::Vec2::ZERO };
            let area = bar.expand2(more);
            let (corner, size) = (area.min.round(), area.size().round());
            desktop::mac::watch_area(Area::new(corner.x as i32, corner.y as i32, size.x as i32, size.y as i32));
        }
        self.update_autohide(&ctx);
        let size = self.bar_size();
        if ctx.input(|i| (i.viewport_rect().size() - size).abs().max_elem() > 0.6) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
        self.guard_bar_visibility(&ctx);
        self.place_bar(&ctx);
        self.draw_bar(ui);
        if !self.bar.collapsed {
            self.bar_mouse(ui);
        }
        self.bar_timer(&ctx);
        if self.bar.hint.as_ref().is_some_and(|(_, end)| Instant::now() >= *end) {
            self.bar.hint = None;
        }
        self.preview_window(&ctx);
        self.menu_window(&ctx);
    }

    /// 留在原来那台显示器上，位置按共用的比例算；拔掉显示器或改分辨率后会回到看得见的地方。
    fn place_bar(&mut self, ctx: &Context) {
        if self.bar.settling == 0 || self.bar.held.is_some() {
            return;
        }
        self.bar.settling -= 1;
        let (x, y) = self.safe_bar_pos(ctx, false);
        self.settings.bar_at = Some((x, y));
        put_at(ctx, x, y);
        #[cfg(windows)]
        {
            let (pw, ph) = self.bar_pixel_size(ctx);
            win_raise_bar(Some((x, y, pw, ph)));
        }
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    fn cells(&self) -> Vec<(Rect, String)> {
        let cell = |(n, side)| {
            let corner = pos2((n % PER_ROW) as f32 * CELL.x, (n / PER_ROW) as f32 * CELL.y);
            (Rect::from_min_size(corner, CELL), side)
        };
        self.settings.ordered().into_iter().enumerate().map(cell).collect()
    }

    fn draw_bar(&mut self, ui: &mut Ui) {
        let whole = ui.max_rect();
        if self.bar.collapsed {
            let painter = ui.painter();
            painter.rect_filled(whole, 0.0, paper());
            painter.rect_stroke(whole.shrink(0.5), 3.0, (1.0, shade(0xD0, 0x3D)), egui::StrokeKind::Inside);
            // 收起态：极简微光把手，鼠标划过立即展开
            let grip = Rect::from_center_size(whole.center(), vec2((whole.width() * 0.42).clamp(20.0, 48.0), 2.5));
            painter.rect_filled(grip, 1.25, ink().gamma_multiply(0.55));
            return;
        }
        if let Some(since) = self.bar.expanded_at {
            let alpha = appear(ui.ctx(), since);
            ui.set_opacity(alpha);
            if alpha >= 1.0 {
                self.bar.expanded_at = None;
            }
        }
        let painter = ui.painter();
        painter.rect_filled(whole, 0.0, paper());
        let cells = self.cells();
        let hovered = if self.bar.held.is_some() || self.bar.menu.is_some() {
            None
        } else if let Some((side, _)) = &self.bar.file_drag {
            Some(side.clone())
        } else {
            self.side_at(mouse(ui.ctx())).or_else(|| {
                self.bar
                    .pointed
                    .as_deref()
                    .filter(|s| s.is_empty())
                    .and_then(|_| self.bar.preview.as_ref().map(|p| p.side.clone()))
            })
        };
        // 非当前格底色：断开/离线显示红色提示，悬停时卡片与字母一起从中心明显放大并浮在上方
        let dark = ui.ctx().theme() == egui::Theme::Dark;
        let off_fill = if dark {
            Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, 78)
        } else {
            Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, 38)
        };
        let off_hover = if dark {
            Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 180)
        } else {
            Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, 86)
        };
        let off_stroke = if dark { Color32::from_rgb(0xF8, 0x71, 0x71) } else { Color32::from_rgb(0xEF, 0x44, 0x44) };
        let off_text = if dark { Color32::from_rgb(0xF8, 0x71, 0x71) } else { Color32::from_rgb(0xDC, 0x26, 0x26) };
        let hover_fill = if dark { Color32::from_rgb(0x3D, 0x3D, 0x44) } else { Color32::from_rgb(0xE4, 0xE4, 0xEA) };
        let hover_stroke = if dark { Color32::from_rgb(0x62, 0x62, 0x6E) } else { Color32::from_rgb(0xC2, 0xC2, 0xCC) };
        let shown = self.shown();
        let active_origin = cells.iter().find(|(_, side)| *side == shown).map(|(cell, _)| {
            let at = *self.bar.block.get_or_insert(cell.min.to_vec2());
            let mut next = at;
            sort::glide(ui.ctx(), &mut next, cell.min.to_vec2());
            self.bar.block = Some(next);
            next.to_pos2()
        });
        struct Item {
            cell: Rect,
            side: String,
            lit: f32,
            active: bool,
            offline: bool,
        }
        let mut items: Vec<Item> = cells
            .into_iter()
            .map(|(cell, side)| {
                let active = side == shown;
                let offline = !active && !self.is_side_online(&side);
                let lit = ui.ctx().animate_bool_with_time_and_easing(
                    egui::Id::unique(("bar-hover", &side)),
                    hovered.as_deref() == Some(side.as_str()),
                    0.13,
                    egui::emath::easing::cubic_out,
                );
                Item { cell, side, lit, active, offline }
            })
            .collect();
        // 先画静止的格子，再画正在放大的悬停格，保证中心放大时浮在相邻格上方且不被遮挡
        items.sort_by(|a, b| a.lit.total_cmp(&b.lit).then_with(|| a.active.cmp(&b.active)));
        let bounds = whole.shrink(1.0);
        let clamp_card = |center: Pos2, size: egui::Vec2| {
            let size = vec2(size.x.min(bounds.width()), size.y.min(bounds.height()));
            let mut rect = Rect::from_center_size(center, size);
            if rect.min.x < bounds.min.x {
                rect = rect.translate(vec2(bounds.min.x - rect.min.x, 0.0));
            } else if rect.max.x > bounds.max.x {
                rect = rect.translate(vec2(bounds.max.x - rect.max.x, 0.0));
            }
            if rect.min.y < bounds.min.y {
                rect = rect.translate(vec2(0.0, bounds.min.y - rect.min.y));
            } else if rect.max.y > bounds.max.y {
                rect = rect.translate(vec2(0.0, bounds.max.y - rect.max.y));
            }
            rect
        };
        for item in &items {
            let center = if item.active {
                active_origin.map_or(item.cell.center(), |o| o + CELL * 0.5)
            } else {
                item.cell.center()
            };
            let radius = 5.0 + 0.5 * item.lit;
            let (card, font_size, text_col) = if item.active {
                let size = vec2(24.0 + 8.0 * item.lit, 19.0 + 5.0 * item.lit);
                let card = clamp_card(center, size);
                painter.rect_filled(card, radius, ink());
                (card, 12.0 + 6.5 * item.lit, paper())
            } else if item.offline {
                let size = vec2(22.0 + 10.0 * item.lit, 18.0 + 6.0 * item.lit);
                let card = clamp_card(center, size);
                painter.rect_filled(card, radius, off_fill.lerp_to_gamma(off_hover, item.lit));
                if item.lit > 0.01 {
                    painter.rect_stroke(card, radius, (1.0, off_stroke.gamma_multiply(item.lit)), egui::StrokeKind::Inside);
                }
                let col = if dark { off_text.lerp_to_gamma(Color32::WHITE, item.lit) } else { off_text };
                (card, 11.5 + 7.0 * item.lit, col)
            } else {
                let size = vec2(22.0 + 10.0 * item.lit, 18.0 + 6.0 * item.lit);
                let card = clamp_card(center, size);
                if item.lit > 0.01 {
                    painter.rect_filled(card, radius, hover_fill.gamma_multiply(item.lit));
                    painter.rect_stroke(card, radius, (1.0, hover_stroke.gamma_multiply(item.lit)), egui::StrokeKind::Inside);
                }
                (card, 11.5 + 7.0 * item.lit, ink())
            };
            painter.text(card.center(), Align2::CENTER_CENTER, &item.side, FontId::proportional(font_size), text_col);
        }
    }

    fn side_at(&self, spot: Option<Pos2>) -> Option<String> {
        self.cells().into_iter().find(|(cell, _)| spot.is_some_and(|p| cell.contains(p))).map(|(_, side)| side)
    }

    fn bar_mouse(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let response = ui.interact(ui.max_rect(), ui.scope_id().with("bar"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let (scale, spot) = (unit(&ctx), mouse(&ctx));
        let corner = ctx.input(|i| i.viewport().outer_rect.map_or(Pos2::ZERO, |r| r.min));
        let whole = |p: Pos2| ((p.x * scale).round() as i32, (p.y * scale).round() as i32);
        let corner_at = whole(corner);
        let cursor = || desktop::cursor().unwrap_or_else(|| whole(corner + spot.unwrap_or_default().to_vec2()));

        // 跨屏文件拖拽：拖着文件悬停到悬浮条某台电脑上时，自动切到对方画面；直接松手则立即发送文件
        let (has_hovered_files, dropped_paths): (bool, Vec<PathBuf>) = ctx.input(|i| {
            let dropped = i
                .raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect();
            (!i.raw.hovered_files.is_empty(), dropped)
        });
        let drag_side = if has_hovered_files || !dropped_paths.is_empty() {
            let local_spot = desktop::cursor()
                .map(|(cx, cy)| pos2(cx as f32 / scale - corner.x, cy as f32 / scale - corner.y))
                .or(spot);
            self.side_at(local_spot)
        } else {
            None
        };
        if !dropped_paths.is_empty() {
            self.bar.file_drag = None;
            if let Some(side) = drag_side.filter(|s| *s != self.settings.this_pc) {
                log::info("ui", format!("files dropped on bar cell {side} ({} item(s))", dropped_paths.len()));
                self.look(&side, &ctx);
                if let Some(view) = &self.view {
                    view.drop_files(dropped_paths, None);
                }
            }
            return;
        }
        if has_hovered_files {
            if let Some(side) = drag_side {
                let shown = self.shown();
                if side != shown {
                    let trigger = match &self.bar.file_drag {
                        Some((prev, since)) if *prev == side => since.elapsed() >= Duration::from_millis(280),
                        _ => {
                            self.bar.file_drag = Some((side.clone(), Instant::now()));
                            false
                        }
                    };
                    if trigger {
                        log::info("ui", format!("file drag hover on bar -> switching to {side}"));
                        self.bar.quiet();
                        if side == self.settings.this_pc {
                            self.close_view();
                        } else {
                            self.look(&side, &ctx);
                        }
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(50));
                    }
                } else if self.bar.file_drag.as_ref().map(|(s, _)| s) != Some(&side) {
                    self.bar.file_drag = Some((side, Instant::now()));
                }
            } else {
                self.bar.file_drag = None;
            }
            return;
        }
        self.bar.file_drag = None;
        if response.secondary_clicked() {
            self.bar.quiet();
            self.refresh_displays();
            // 多屏时默认定位到悬浮条当前所在的那块显示器
            if self.displays.len() > 1
                && let Some((l, t, r, b)) = self.current_bar_rect(&ctx)
            {
                let (cx, cy) = ((l + r) / 2, (t + b) / 2);
                if let Some(idx) = self.displays.iter().position(|d| {
                    (d.area.x..d.area.x + d.area.width).contains(&cx)
                        && (d.area.y..d.area.y + d.area.height).contains(&cy)
                }) {
                    self.display_pick = idx;
                }
            }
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
        // 悬停滚轮切换：鼠标停在悬浮条上滚动滚轮，在在线电脑间平滑循环切换（自动跳过离线节点）
        if (spot.is_some() || response.contains_pointer()) && self.bar.menu.is_none() {
            let mut step: i32 = 0;
            ctx.input(|i| {
                for event in &i.events {
                    let egui::Event::MouseWheel { unit, delta, source, .. } = event else { continue };
                    if *source == egui::MouseWheelSource::Momentum {
                        continue;
                    }
                    let raw = if delta.y.abs() >= delta.x.abs() { -delta.y } else { -delta.x };
                    if raw.abs() < 1e-4 {
                        continue;
                    }
                    match unit {
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                            step = if raw > 0.0 { 1 } else { -1 };
                            self.bar.wheel_acc = 0.0;
                        }
                        egui::MouseWheelUnit::Point => {
                            if self.bar.wheel_acc != 0.0 && self.bar.wheel_acc.signum() != raw.signum() {
                                self.bar.wheel_acc = 0.0;
                            }
                            self.bar.wheel_acc += raw;
                            if self.bar.wheel_acc.abs() >= 28.0 {
                                step = if self.bar.wheel_acc > 0.0 { 1 } else { -1 };
                                self.bar.wheel_acc = 0.0;
                            }
                        }
                    }
                }
            });
            if step != 0 {
                let cooling = self.bar.wheel_at.is_some_and(|t| t.elapsed() < Duration::from_millis(160));
                if !cooling {
                    self.bar.wheel_at = Some(Instant::now());
                    self.wheel_switch(step, &ctx);
                    return;
                }
            }
        }
        let pointed = self.side_at(spot.filter(|_| cfg!(target_os = "macos") || response.contains_pointer()));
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

    fn wheel_switch(&mut self, step: i32, ctx: &Context) {
        let shown = self.shown();
        let ordered = self.settings.ordered();
        let Some(target) = next_in_ring(&ordered, &shown, |s| self.is_side_online(s), step) else {
            return;
        };
        log::info("ui", format!("bar wheel switch: {shown} -> {target} (step={step})"));
        self.bar.quiet();
        self.go(&target, ctx);
    }

    fn bar_dropped(&mut self, ctx: &Context, x: i32, y: i32) {
        let size = self.bar_pixel_size(ctx);
        let areas = desktop::work_screens();
        let area = containing(&areas, x + size.0 / 2, y + size.1 / 2).unwrap_or_else(|| self.bar_area(ctx));
        let (across, down) = to_ratio(area, size, x, y);
        let (cx, cy) = from_ratio(area, size, across, down);
        self.settings.bar_at = Some((cx, cy));
        self.settings.move_place(across, down, now());
        self.save();
        if let Some(lan) = &self.lan {
            let place = self.settings.place;
            lan.update(|info| info.place = place);
        }
        if let (Some(relay), Some(place)) = (&self.relay, self.settings.place) {
            relay.send_place(place);
        }
        self.bar.settle(); // 拖出屏幕的部分收回来，和其他电脑保持一致
    }

    fn bar_timer(&mut self, ctx: &Context) {
        let Some((time, side)) = self.bar.timer.clone() else { return };
        if Instant::now() < time {
            return ctx.request_repaint_after(time - Instant::now());
        }
        self.bar.timer = None;
        let shown = self.shown();
        let Some(side) = side.filter(|s| *s != shown) else {
            self.bar.preview = None; // 离开了，或眼前就是它
            return;
        };
        if self.bar.preview.as_ref().is_some_and(|p| p.side == side) {
            return;
        }
        self.bar.hint = None;
        let screen = if side == self.settings.this_pc {
            Err(t("本机"))
        } else {
            let scale = ctx.pixels_per_point();
            self.peek(&side, ((PREVIEW.x * scale) as u32, (PREVIEW.y * scale) as u32)).map(|s| (s, Screen::default()))
        };
        let since = self.bar.preview.as_ref().map_or_else(Instant::now, |p| p.since); // 只是换一台时不用重新弹出
        self.bar.preview = Some(Preview { side, screen, since });
    }

    /// 放在悬浮条下面，下面放不下就放上面，并留在同一台显示器里。
    fn beside_bar(&self, ctx: &Context, size: egui::Vec2) -> (i32, i32) {
        let (scale, bar) = (unit(ctx), ctx.input(|i| i.viewport().outer_rect.unwrap_or(Rect::ZERO)));
        let area = self.bar_area(ctx);
        // 去掉四周透明边距，让小画面和菜单紧贴悬浮条实体
        let bar = bar * scale;
        let size = size * scale;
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
        let size = match &hint {
            // 话有长有短，窗口跟着文字走
            Some((text, _)) => {
                let font = FontId::proportional(12.0);
                let width = ctx.fonts_mut(|f| f.layout_no_wrap(text.clone(), font, ink()).size().x);
                vec2((width + 28.0).ceil().min(620.0), 34.0)
            }
            None => PREVIEW,
        };
        let (x, y) = self.beside_bar(ctx, size);
        let corner = Pos2::new(x as f32, y as f32) / unit(ctx);
        let builder = floating("ShibaFlip-preview").with_inner_size(size).with_position(corner).with_active(false);
        let protected = self.watching > 0;
        let id = ViewportId::from_hash_of(("preview", hint.is_some()));
        let mut prev_prot = self.bar.preview_protected;
        ctx.show_viewport_immediate(id, builder, |ui, _| {
            let ctx = ui.ctx().clone();
            let shown = self.bar.preview.as_ref().map_or(1.0, |p| appear(&ctx, p.since));
            put_at(&ctx, x, y + ((1.0 - shown) * SLIDE * unit(&ctx)) as i32);
            if prev_prot != Some(protected) {
                prev_prot = Some(protected);
                ctx.send_viewport_cmd(ViewportCommand::ContentProtected(protected));
            }
            let area = ui.max_rect();
            ui.painter().rect_filled(area, 0.0, Color32::BLACK);
            ui.set_opacity(shown);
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
                        State::Connecting | State::Reconnecting => text("…"),
                        State::Blocked => text(t(remote::NO_PICTURE)),
                        State::Closed => text(t("连接不上")),
                    }
                }
            }
            let side = preview.side.clone();
            let response = ui.interact(area, ui.scope_id().with("preview"), Sense::click());
            let inside = if cfg!(target_os = "macos") { mouse(&ctx).is_some() } else { response.contains_pointer() };
            if inside && self.bar.pointed.is_none() {
                self.bar.timer = None;
                self.bar.pointed = Some(String::new()); // 鼠标在小画面上，先别收起
            } else if !inside && self.bar.pointed.as_deref() == Some("") {
                self.bar.pointed = None;
                self.bar.wait(&ctx, 200, None);
            }
            if response.clicked() {
                self.bar.quiet();
                self.look(&side, &ctx);
            }
        });
        self.bar.preview_protected = prev_prot;
    }

    fn menu_size(&self) -> egui::Vec2 {
        let mode_rows = self
            .displays
            .get(self.display_pick)
            .map(|d| display::quick_modes(d).len().div_ceil(2))
            .unwrap_or(0);
        let res_extra = if mode_rows > 0 { 30.0 + mode_rows as f32 * 26.0 } else { 0.0 };
        vec2(MENU_WIDTH, 290.0 + res_extra)
    }

    fn menu_window(&mut self, ctx: &Context) {
        if self.bar.menu.is_none() {
            return;
        }
        let menu_size = self.menu_size();
        let (x, y) = self.beside_bar(ctx, menu_size);
        let corner = Pos2::new(x as f32, y as f32) / unit(ctx);
        let builder = floating("ShibaFlip-menu").with_inner_size(menu_size).with_position(corner);
        let protected = self.watching > 0;
        let mut menu_prot = self.bar.menu_protected;
        let mut close = false;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("menu"), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            if menu_prot != Some(protected) {
                menu_prot = Some(protected);
                ctx.send_viewport_cmd(ViewportCommand::ContentProtected(protected));
            }
            let since = self.bar.menu.as_mut().map(|m| *m.since.get_or_insert_with(Instant::now));
            let shown = since.map_or(1.0, |since| appear(&ctx, since));
            put_at(&ctx, x, y + ((1.0 - shown) * SLIDE * unit(&ctx)) as i32);
            ui.set_opacity(shown);
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            if cfg!(target_os = "macos") && self.bar.menu.as_ref().is_some_and(|m| !m.focused) {
                ctx.send_viewport_cmd(ViewportCommand::Focus); // 从没有激活的悬浮条里打开时，系统不会自动激活菜单
            }
            #[cfg(target_os = "macos")]
            {
                // 菜单没拿到焦点时，也要在点别处时收起。点悬浮条由它自己处理
                let inside = |r: Option<Rect>| r.zip(desktop::cursor()).is_some_and(|(r, (x, y))| r.contains(pos2(x as f32, y as f32)));
                let bar = ctx.input(|i| i.raw.viewports.get(&ViewportId::ROOT).and_then(|v| v.outer_rect));
                let menu = Rect::from_min_size(corner, menu_size).expand(SLIDE);
                close |= desktop::mac::pressing() && !inside(Some(menu)) && !inside(bar);
                ctx.request_repaint_after(Duration::from_millis(40));
            }
            if let Some(menu) = &mut self.bar.menu {
                let focused = ctx.input(|i| i.viewport().focused) == Some(true);
                close |= menu.focused && !focused; // 点了别的地方
                menu.focused |= focused;
            }
            close |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
            egui::Frame::new().fill(paper()).stroke((1.0, soft())).inner_margin(6).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                close |= self.menu_rows(ui);
            });
        });
        self.bar.menu_protected = menu_prot;
        if close {
            self.bar.menu = None;
            self.bar.menu_protected = None;
            if let Some(view) = &self.view {
                ctx.send_viewport_cmd_to(view.viewport_id(), ViewportCommand::Focus);
            }
        }
    }

    fn menu_rows(&mut self, ui: &mut Ui) -> bool {
        let ctx = ui.ctx().clone();
        let row = |ui: &mut Ui, text: &str| {
            let button = egui::Button::new(text).frame_when_inactive(false).min_size(vec2(ui.available_width(), 26.0));
            ui.add(button.right_text("")).clicked()
        };
        let full_now = self.is_view_full();
        if row(ui, if full_now { t("✔ 全屏") } else { t("全屏") }) {
            self.set_full(!full_now);
            return true;
        }
        if row(ui, if self.settings.audio { t("✔ 声音") } else { t("声音") }) {
            self.set_audio(!self.settings.audio);
            return true;
        }
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(t("远程画质")).size(11.0).color(muted()));
        });
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(3.0, 5.0);
            for height in HEIGHTS {
                let text = if height == 0 { t("自动").to_string() } else { height.to_string() };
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
        // 本机显示器分辨率快速切换（2 列紧凑胶囊，方便录屏一键切 1080p / 原分辨率）
        if let Some(disp) = self.displays.get(self.display_pick).cloned() {
            let quick = display::quick_modes(&disp);
            if !quick.is_empty() {
                let sep = ui.allocate_space(vec2(ui.available_width(), 6.0)).1;
                ui.painter().line_segment(
                    [pos2(sep.min.x + 4.0, sep.center().y), pos2(sep.max.x - 4.0, sep.center().y)],
                    (1.0, soft()),
                );
                let total_disp = self.displays.len();
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(t("本机分辨率")).size(11.0).color(muted()));
                    if total_disp > 1 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let tag = format!("{} {}/{}", disp.label, self.display_pick + 1, total_disp);
                            let btn = egui::Button::new(egui::RichText::new(tag).size(10.5).color(muted()))
                                .frame_when_inactive(false)
                                .min_size(vec2(0.0, 18.0));
                            if ui.add(btn).clicked() {
                                self.display_pick = (self.display_pick + 1) % total_disp;
                            }
                        });
                    }
                });
                let cell_w = ((ui.available_width() - 4.0) / 2.0).floor();
                let mut picked_mode: Option<(u32, u32)> = None;
                for pair in quick.chunks(2) {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for mode in pair {
                            let active = mode.width == disp.current.width && mode.height == disp.current.height;
                            let btn = egui::Button::new(
                                egui::RichText::new(mode.label())
                                    .size(11.5)
                                    .color(if active { paper() } else { ink() }),
                            )
                            .fill(if active { ink() } else { soft() })
                            .corner_radius(5.0)
                            .min_size(vec2(cell_w, 24.0));
                            if ui.add(btn).clicked() && !active {
                                picked_mode = Some((mode.width, mode.height));
                            }
                        }
                    });
                }
                let sep2 = ui.allocate_space(vec2(ui.available_width(), 6.0)).1;
                ui.painter().line_segment(
                    [pos2(sep2.min.x + 4.0, sep2.center().y), pos2(sep2.max.x - 4.0, sep2.center().y)],
                    (1.0, soft()),
                );
                if let Some((w, h)) = picked_mode {
                    self.switch_display_mode(&disp.id, w, h, &ctx);
                    return true;
                }
            }
        }
        let screen_label = match &self.view {
            Some(view) => {
                let (screen, count) = view.screen_info();
                if count > 1 {
                    format!("{} ({}/{})", t("下一个屏幕"), screen + 1, count)
                } else if desktop::screens().len() > 1 {
                    t("移到另一个屏幕").to_string()
                } else {
                    t("下一个屏幕").to_string()
                }
            }
            None => t("下一个屏幕").to_string(),
        };
        if row(ui, &screen_label) {
            self.next_screen(&ctx);
            return true;
        }
        if row(ui, t("主窗口")) {
            self.show_main(&ctx);
            return true;
        }
        if row(ui, t("连接电脑")) {
            self.open_guide(&ctx);
            return true;
        }
        if row(ui, t("设置")) {
            self.open_setup(&ctx);
            return true;
        }
        if row(ui, if self.settings.bar_autohide { t("✔ 自动隐藏") } else { t("自动隐藏") }) {
            self.settings.bar_autohide = !self.settings.bar_autohide;
            self.save();
            return true;
        }
        if row(ui, t("隐藏")) {
            self.show_bar(false, &ctx);
            return true;
        }
        if row(ui, t("退出")) {
            self.close_view();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            return true;
        }
        false
    }
}

#[cfg(windows)]
static ORIG_BAR_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static BAR_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static DISPLAY_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn take_display_changed() -> bool {
    DISPLAY_CHANGED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

#[cfg(windows)]
fn record_bar_hwnd(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = frame.window_handle()
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        BAR_HWND.store(handle.hwnd.get() as isize, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(windows)]
fn win_bar_hwnd() -> Option<windows::Win32::Foundation::HWND> {
    let raw = BAR_HWND.load(std::sync::atomic::Ordering::Acquire);
    (raw != 0).then_some(windows::Win32::Foundation::HWND(raw as *mut _))
}

#[cfg(windows)]
fn win_bar_rect() -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let hwnd = win_bar_hwnd()?;
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r).ok()? };
    Some((r.left, r.top, r.right, r.bottom))
}

#[cfg(windows)]
fn win_bar_visible() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
    let Some(hwnd) = win_bar_hwnd() else { return true };
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}

#[cfg(windows)]
fn win_raise_bar(pos_size: Option<(i32, i32, i32, i32)>) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
        ShowWindow,
    };
    let Some(hwnd) = win_bar_hwnd() else { return };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        match pos_size {
            Some((x, y, w, h)) => {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            None => {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }
}

#[cfg(windows)]
fn win_keep_topmost() {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };
    let Some(hwnd) = win_bar_hwnd() else { return };
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

#[cfg(windows)]
unsafe extern "system" fn bar_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCCALCSIZE, WM_NCPAINT,
        WM_SETTINGCHANGE,
    };
    match msg {
        // winit 在无边框窗口默认开启 MARKER_UNDECORATED_SHADOW，会在 WM_NCCALCSIZE 里强行
        // 执行 rgrc[0].top += 1 / bottom += 1，导致顶部永远残留一道 1px 白/黑横线。
        // 直接返回 0 且不改动矩形，让客户区严丝合缝铺满整个窗口。
        WM_NCCALCSIZE => return LRESULT(0),
        WM_NCPAINT => return LRESULT(0),
        WM_ERASEBKGND => return LRESULT(1),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
            DISPLAY_CHANGED.store(true, std::sync::atomic::Ordering::Release);
        }
        _ => {}
    }
    let orig = ORIG_BAR_PROC.load(std::sync::atomic::Ordering::Acquire);
    if orig != 0 {
        let proc_fn: unsafe extern "system" fn(
            windows::Win32::Foundation::HWND,
            u32,
            windows::Win32::Foundation::WPARAM,
            windows::Win32::Foundation::LPARAM,
        ) -> LRESULT = unsafe { std::mem::transmute(orig) };
        unsafe { CallWindowProcW(Some(proc_fn), hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

/// 极简无边框圆角悬浮条：拦截 WM_NCCALCSIZE 彻底去除顶部 1px 横线，剥离 Win32 标题栏/系统按钮/外框，用 Windows 11 原生小圆角裁切，不抢焦点、不进任务栏。
#[cfg(windows)]
fn keep_out_of_the_way(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
        DwmSetWindowAttribute,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let window = HWND(handle.hwnd.get() as *mut _);
    BAR_HWND.store(window.0 as isize, std::sync::atomic::Ordering::Release);
    unsafe {
        let hook = bar_wnd_proc as *const () as isize;
        let cur_proc = GetWindowLongPtrW(window, GWLP_WNDPROC);
        let mut changed = false;
        if cur_proc != hook && cur_proc != 0 {
            ORIG_BAR_PROC.store(cur_proc, std::sync::atomic::Ordering::Release);
            SetWindowLongPtrW(window, GWLP_WNDPROC, hook);
            changed = true;
        }
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        let strip = (WS_CAPTION | WS_BORDER | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0 as isize;
        let want_style = (style & !strip) | (WS_POPUP.0 as isize);
        let ex = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let strip_ex = (WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE | WS_EX_APPWINDOW).0 as isize;
        let want_ex = (ex & !strip_ex) | (WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
        if style != want_style || ex != want_ex {
            SetWindowLongPtrW(window, GWL_STYLE, want_style);
            SetWindowLongPtrW(window, GWL_EXSTYLE, want_ex);
            changed = true;
        }
        if changed {
            let round = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of::<u32>() as u32);
            let none = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, (&raw const none).cast(), size_of::<u32>() as u32);
            let _ = SetWindowPos(
                window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// 判断给定窗口矩形是否至少有一半面积落在任一活动显示器工作区内。
fn rect_is_visible_on(rect: (i32, i32, i32, i32), areas: &[Area]) -> bool {
    let (l, t, r, b) = rect;
    let w = (r - l).max(1);
    let h = (b - t).max(1);
    areas.iter().any(|a| {
        let ox = (r.min(a.x + a.width) - l.max(a.x)).max(0);
        let oy = (b.min(a.y + a.height) - t.max(a.y)).max(0);
        ox * 2 >= w && oy * 2 >= h
    })
}

/// 在线电脑环形滚轮切换：自动跳过离线节点，首尾循环。
fn next_in_ring(ordered: &[String], shown: &str, online: impl Fn(&str) -> bool, step: i32) -> Option<String> {
    if step == 0 {
        return None;
    }
    let ring: Vec<&String> = ordered.iter().filter(|s| s.as_str() == shown || online(s)).collect();
    if ring.len() <= 1 {
        return None;
    }
    let cur = ring.iter().position(|s| s.as_str() == shown).unwrap_or(0);
    let next = (cur as isize + step as isize).rem_euclid(ring.len() as isize) as usize;
    let target = ring[next];
    (target != shown).then(|| target.clone())
}

#[cfg(test)]
mod tests {
    use super::{next_in_ring, rect_is_visible_on};
    use shibaflip::geometry::Area;

    #[test]
    fn wheel_cycles_online_computers_and_skips_offline() {
        let sides: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        let online = |s: &str| s != "C";
        assert_eq!(next_in_ring(&sides, "B", online, 1).as_deref(), Some("D"));
        assert_eq!(next_in_ring(&sides, "D", online, 1).as_deref(), Some("A"));
        assert_eq!(next_in_ring(&sides, "A", online, -1).as_deref(), Some("D"));
        assert_eq!(next_in_ring(&sides, "D", online, -1).as_deref(), Some("B"));
        assert_eq!(next_in_ring(&sides, "B", |s| s == "B", 1), None);
    }

    #[test]
    fn detects_offscreen_bar_after_resolution_shrink() {
        let work = [Area::new(0, 0, 1827, 1080)];
        // 原 2560 宽屏坐标 (1942, 985) 在 1920 屏幕下完全越界，必须被判定不可见并自动拉回
        assert!(!rect_is_visible_on((1942, 985, 2032, 1011), &work));
        // 落在任务栏/侧边栏外侧时也判定越界
        assert!(!rect_is_visible_on((1810, 500, 1900, 526), &work));
        // 正常落在工作区内判定可见
        assert!(rect_is_visible_on((900, 12, 990, 38), &work));
    }
}
