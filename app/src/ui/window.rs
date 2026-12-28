//! 主窗口：每台电脑一张带实时屏幕预览的卡片，支持拖动排序与一键切换。
use super::*;
use eframe::egui::{Align2, CornerRadius, Rect, Sense, TextureHandle, TextureOptions, ViewportCommand, pos2};
use shibaflip::viewer::State;
use std::time::{Duration, Instant};

const GAP: f32 = 14.0;
const MARGIN: f32 = 22.0;
const FOOTER: f32 = 40.0;
const ONLINE: Color32 = Color32::from_rgb(0x22, 0xC5, 0x5E);
const OFFLINE: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
const REMOTE_ONLINE: Color32 = Color32::from_rgb(0x38, 0xBD, 0xF8);
const REMOTE_PILL: Color32 = Color32::from_rgb(0x25, 0x63, 0xEB);
const RDP_PILL: Color32 = Color32::from_rgb(0x7C, 0x3A, 0xED);

fn id() -> ViewportId {
    ViewportId::from_hash_of("main")
}

/// 主窗口里各台电脑的实时缩略图缓存；主窗口关闭时自动释放，不占带宽与 CPU。
#[derive(Default)]
pub struct Previews {
    remotes: BTreeMap<String, (SocketAddr, Stream, remote::Screen)>,
    local_tex: Option<TextureHandle>,
    local_pending: Arc<Mutex<Option<egui::ColorImage>>>,
    local_busy: Arc<AtomicBool>,
    local_last: Option<Instant>,
}

impl Previews {
    pub fn clear(&mut self) {
        self.remotes.clear();
        self.local_tex = None;
        self.local_last = None;
    }

    pub fn drop_remote(&mut self, side: &str) {
        self.remotes.remove(side);
    }

    fn refresh_local(&mut self, ctx: &Context, notify: &Notify) {
        if let Some(image) = self.local_pending.lock().unwrap().take() {
            let options = TextureOptions::LINEAR;
            match &mut self.local_tex {
                Some(tex) if tex.resolution() == image.resolution() => tex.set(image, options),
                slot => *slot = Some(ctx.load_texture("main-local", image, options)),
            }
        }
        let due = self.local_last.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if due && !self.local_busy.swap(true, Ordering::SeqCst) {
            self.local_last = Some(Instant::now());
            let (pending, busy, notify) = (self.local_pending.clone(), self.local_busy.clone(), notify.clone());
            thread::spawn(move || {
                if let Some(desk) = desktop::current()
                    && let Some(area) = desk.screens().into_iter().next()
                    && let Ok(Some(img)) = desk.grabber(false).grab(area, true)
                {
                    let small = img.shrink((320, 180));
                    let mut rgba = Vec::with_capacity(small.data.len());
                    for px in small.data.chunks_exact(4) {
                        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                    }
                    let color = egui::ColorImage::from_rgba_unmultiplied([small.width, small.height], &rgba);
                    *pending.lock().unwrap() = Some(color);
                    notify(Event::Redraw);
                }
                busy.store(false, Ordering::SeqCst);
            });
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }
}

enum MainAction {
    Go(String),
    Disconnect(String),
    ToggleWindowed(String),
    Remove(String),
    UnpairAll,
    Setup,
    Guide,
    ToggleBar,
}

impl App {
    pub fn show_main(&mut self, ctx: &Context) {
        self.main_open = true;
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    fn sync_main_previews(&mut self, ctx: &Context) {
        self.previews.refresh_local(ctx, &self.notify);
        let strong = code::is_strong(&self.settings.lan_code);
        let wanted: BTreeMap<String, SocketAddr> = if strong {
            self.settings
                .ordered()
                .into_iter()
                .filter(|s| *s != self.settings.this_pc)
                .filter_map(|s| {
                    let peer = self.places.get(&s)?;
                    (peer.address.port() != 0).then_some((s, peer.address))
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        self.previews.remotes.retain(|side, (addr, _, _)| wanted.get(side) == Some(addr));
        for (side, addr) in wanted {
            if !self.previews.remotes.contains_key(&side) {
                let stream = Stream::start(addr, &self.settings.lan_code, "peek", (320, 180), 3.0, self.notify.clone());
                self.previews.remotes.insert(side, (addr, stream, remote::Screen::default()));
            }
        }
    }

    pub fn main_window(&mut self, ctx: &Context) {
        if !self.main_open {
            if !self.previews.remotes.is_empty() || self.previews.local_tex.is_some() {
                self.previews.clear();
            }
            return;
        }
        self.sync_main_previews(ctx);
        // 每行最多四张卡片；超过两行时可以滚动
        let shown_count = self.settings.ordered().len().max(1);
        let columns = shown_count.clamp(2, 4);
        let rows = shown_count.div_ceil(columns);
        let card = if columns <= 3 { vec2(236.0, 174.0) } else { vec2(198.0, 150.0) };
        let height = rows.min(2) as f32 * (card.y + GAP) - GAP;
        let width = columns as f32 * (card.x + GAP) - GAP + 2.0 * MARGIN;
        let builder = egui::ViewportBuilder::default()
            .with_title("ShibaFlip")
            .with_icon(ICON.clone())
            .with_transparent(false)
            .with_inner_size(vec2(width, height + 96.0))
            .with_resizable(false)
            .with_maximize_button(false);
        let mut action: Option<MainAction> = None;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            for number in 0..self.settings.count.min(9) {
                let key = egui::Key::from_name(&(number + 1).to_string());
                if key.is_some_and(|key| ctx.input(|i| i.key_pressed(key)))
                    && let Some(side) = self.settings.ordered().get(number).cloned()
                {
                    action = Some(MainAction::Go(side));
                }
            }
            egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 22, top: 10, bottom: 10 }).show(ui, |ui| {
                let header = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(header, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let link = |ui: &mut Ui, text: &str| {
                        let text = egui::RichText::new(text).color(muted());
                        ui.add(egui::Button::new(text).frame_when_inactive(false)).clicked()
                    };
                    if link(ui, t("设置")) {
                        action = Some(MainAction::Setup);
                    }
                    if link(ui, t("连接电脑")) {
                        action = Some(MainAction::Guide);
                    }
                    let bar_label = if self.is_bar_lost(&ctx) { t("显示悬浮条") } else { t("悬浮条") };
                    if link(ui, bar_label) {
                        action = Some(MainAction::ToggleBar);
                    }
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(height).auto_shrink(false).show(ui, |ui| {
                    if let Some(act) = self.cards(ui, columns, card) {
                        action = Some(act);
                    }
                });
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    let alone = !code::is_strong(&self.settings.lan_code) && self.settings.inputs.is_empty();
                    let text = if alone && self.status.is_empty() { t("还没有连接电脑，点一下开始") } else { &self.status };
                    let text = egui::Label::new(egui::RichText::new(text).color(muted()).size(12.0)).sense(Sense::click());
                    if ui.add(text).clicked() && alone {
                        action = Some(MainAction::Guide);
                    }
                });
            });
            if ctx.input(|i| i.viewport().close_requested()) {
                self.main_open = false;
                if !self.settings.bar_shown {
                    self.close_view();
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                }
            }
        });
        // 在主窗口 viewport 闭合之外执行跨窗口跳转，避免在 show_viewport_immediate 内重入操作兄弟窗口
        if let Some(act) = action {
            match act {
                MainAction::Go(side) => self.go(&side, ctx),
                MainAction::Disconnect(side) => self.disconnect_side(&side),
                MainAction::ToggleWindowed(side) => self.toggle_windowed(&side),
                MainAction::Remove(side) => self.remove_side(&side),
                MainAction::UnpairAll => self.unpair_all(),
                MainAction::Setup => self.open_setup(ctx),
                MainAction::Guide => self.open_guide(ctx),
                MainAction::ToggleBar => self.toggle_or_rescue_bar(ctx),
            }
        }
    }

    fn cards(&mut self, ui: &mut Ui, columns: usize, card: egui::Vec2) -> Option<MainAction> {
        let mut sides = self.settings.ordered();
        let rows = sides.len().div_ceil(columns);
        let whole = vec2(ui.available_width(), rows as f32 * (card.y + GAP) - GAP);
        let start = ui.allocate_exact_size(whole, Sense::hover()).0.min;
        let slot = |n: usize| vec2((n % columns) as f32 * (card.x + GAP), (n / columns) as f32 * (card.y + GAP));
        let mut chosen = None;
        for side in self.cards.top_last(&sides) {
            let n = sides.iter().position(|s| *s == side).unwrap_or(0);
            let place = Rect::from_min_size(start + self.cards.step(ui.ctx(), &side, slot(n)), card);
            let response = ui.interact(place, ui.scope_id().with(&side), Sense::click_and_drag());
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            if self.cards.drag(&response, &side, place.min - start, slot, &mut sides) {
                self.settings.order = sides.clone();
                self.save();
            }
            let active = side == self.settings.this_pc;
            let lit = ui.ctx().animate_bool(response.id.with("lit"), response.hovered());
            let card_bg = soft().lerp_to_gamma(shade(0xEA, 0x33), lit);
            let radius = 14.0;
            ui.painter().rect_filled(place, radius, card_bg);

            // 上半部分：实时屏幕预览区
            let preview_rect = Rect::from_min_max(place.min + vec2(6.0, 6.0), pos2(place.max.x - 6.0, place.max.y - FOOTER));
            ui.painter().rect_filled(preview_rect, 9.0, Color32::from_gray(0x11));
            let lan_online = active || self.places.contains_key(&side);
            let side_online = self.is_side_online(&side);
            let rdp_target = (!lan_online).then(|| self.rdp_target(&side)).flatten();
            let remote_kind = if rdp_target.is_some() { None } else { self.remote_only_kind(&side) };
            let rdp_open = rdp_target.is_some() && self.rdp.is_open(&side);
            let is_viewing = self.view.as_ref().is_some_and(|v| v.side == side) || rdp_open;
            if active {
                if let Some(tex) = &self.previews.local_tex {
                    draw_thumbnail(ui, tex, preview_rect);
                } else {
                    ui.painter().text(preview_rect.center(), Align2::CENTER_CENTER, t("本机"), FontId::proportional(13.0), Color32::from_gray(0x88));
                }
                // 左上角“本机”小标签
                let tag = ui.painter().layout_no_wrap(t("本机").into(), FontId::proportional(10.5), Color32::WHITE);
                let pill = Rect::from_min_size(preview_rect.min + vec2(6.0, 6.0), tag.size() + vec2(10.0, 4.0));
                ui.painter().rect_filled(pill, 5.0, Color32::from_black_alpha(165));
                ui.painter().galley(pill.min + vec2(5.0, 2.0), tag, Color32::WHITE);
            } else if let Some((_, stream, screen)) = self.previews.remotes.get_mut(&side) {
                screen.update_named(&format!("main-{side}"), stream, ui.ctx());
                match stream.state() {
                    State::Live => {
                        let _ = screen.draw(ui, preview_rect.shrink(1.0));
                        let tag = ui.painter().layout_no_wrap(t("局域网").into(), FontId::proportional(10.0), Color32::WHITE);
                        let pill = Rect::from_min_size(preview_rect.min + vec2(6.0, 6.0), tag.size() + vec2(10.0, 4.0));
                        ui.painter().rect_filled(pill, 5.0, Color32::from_black_alpha(150));
                        ui.painter().galley(pill.min + vec2(5.0, 2.0), tag, Color32::WHITE);
                    }
                    State::Connecting | State::Reconnecting => {
                        ui.painter().text(preview_rect.center(), Align2::CENTER_CENTER, t("正在连接…"), FontId::proportional(12.0), Color32::from_gray(0x90));
                    }
                    State::Blocked => {
                        ui.painter().text(preview_rect.center(), Align2::CENTER_CENTER, t("已锁屏"), FontId::proportional(12.0), Color32::from_gray(0x90));
                    }
                    State::Closed => {
                        ui.painter().text(preview_rect.center(), Align2::CENTER_CENTER, t("连接不上"), FontId::proportional(12.0), Color32::from_gray(0x90));
                    }
                }
            } else if let Some(rdp) = &rdp_target {
                let tag = ui.painter().layout_no_wrap("RDP".into(), FontId::proportional(10.0), Color32::WHITE);
                let pill = Rect::from_min_size(preview_rect.min + vec2(6.0, 6.0), tag.size() + vec2(10.0, 4.0));
                let badge_col = if side_online { RDP_PILL.gamma_multiply(0.92) } else { OFFLINE.gamma_multiply(0.88) };
                ui.painter().rect_filled(pill, 5.0, badge_col);
                ui.painter().galley(pill.min + vec2(5.0, 2.0), tag, Color32::WHITE);
                let (title_text, title_col) = if side_online {
                    (t("RDP 远程 · 点击连接"), Color32::from_rgb(0xDD, 0xD6, 0xFE))
                } else {
                    (t("离线"), Color32::from_rgb(0xFC, 0xA5, 0xA5))
                };
                ui.painter().text(
                    preview_rect.center() - vec2(0.0, 5.0),
                    Align2::CENTER_CENTER,
                    title_text,
                    FontId::proportional(12.0),
                    title_col,
                );
                ui.painter().text(
                    preview_rect.center() + vec2(0.0, 14.0),
                    Align2::CENTER_CENTER,
                    &rdp.address,
                    FontId::proportional(10.5),
                    Color32::from_gray(0x9A),
                );
            } else if let Some(via_relay) = remote_kind {
                let tag = ui.painter().layout_no_wrap(t("公网远程").into(), FontId::proportional(10.0), Color32::WHITE);
                let pill = Rect::from_min_size(preview_rect.min + vec2(6.0, 6.0), tag.size() + vec2(10.0, 4.0));
                ui.painter().rect_filled(pill, 5.0, REMOTE_PILL.gamma_multiply(0.9));
                ui.painter().galley(pill.min + vec2(5.0, 2.0), tag, Color32::WHITE);
                let label = if via_relay { t("远程在线 · 点击连接") } else { t("远程地址 · 点击连接") };
                ui.painter().text(preview_rect.center() + vec2(0.0, 4.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), Color32::from_rgb(0xBF, 0xDB, 0xFE));
            } else {
                let status_label = match self.places.get(&side) {
                    Some(peer) if peer.address.port() == 0 => t("未开启远程"),
                    _ if self.relay_peers.get(&side).is_some_and(|p| !p.remote) => t("未开启远程"),
                    _ => t("离线"),
                };
                ui.painter().text(preview_rect.center(), Align2::CENTER_CENTER, status_label, FontId::proportional(12.0), Color32::from_rgb(0xF8, 0x71, 0x71));
            }
            ui.painter().rect_stroke(preview_rect, 9.0, (1.0, Color32::from_white_alpha(18)), egui::StrokeKind::Inside);

            // 下半部分：字母徽章 + 电脑名称 + 在线状态点（绿=局域网，蓝=公网，紫=RDP，红=断开/离线）
            let offline = !self.is_side_online(&side);
            let footer_y = place.max.y - FOOTER / 2.0;
            let badge = Rect::from_center_size(pos2(place.min.x + 22.0, footer_y), vec2(22.0, 22.0));
            let badge_fill = if active {
                ink()
            } else if offline {
                Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, 48)
            } else {
                shade(0xDF, 0x3D)
            };
            let badge_text = if active {
                paper()
            } else if offline {
                OFFLINE
            } else {
                ink()
            };
            ui.painter().rect_filled(badge, CornerRadius::same(6), badge_fill);
            ui.painter().text(badge.center(), Align2::CENTER_CENTER, &side, FontId::proportional(12.0), badge_text);
            let name_max_w = (card.x - 62.0).max(40.0);
            let name = ui.painter().layout(self.settings.name(&side), FontId::proportional(13.0), ink(), name_max_w);
            let name_pos = pos2(badge.max.x + 8.0, footer_y - name.size().y / 2.0);
            ui.painter().with_clip_rect(Rect::from_min_max(pos2(badge.max.x + 6.0, place.max.y - FOOTER), pos2(place.max.x - 22.0, place.max.y)))
                .galley(name_pos, name, ink());
            let dot_color = if offline {
                OFFLINE
            } else if lan_online {
                ONLINE
            } else if rdp_target.is_some() {
                RDP_PILL
            } else if remote_kind.is_some() {
                REMOTE_ONLINE
            } else {
                ONLINE
            };
            ui.painter().circle_filled(pos2(place.max.x - 14.0, footer_y), 3.5, dot_color);

            // 卡片描边（当前电脑高对比，断开的卡片带淡红提示框）
            let border = if self.cards.holds(&side) || active {
                (1.5, ink().gamma_multiply(if active { 0.85 } else { 0.6 }))
            } else if offline {
                (1.2, OFFLINE.gamma_multiply(0.55 + 0.3 * lit))
            } else {
                (1.0, shade(0xE0, 0x38).lerp_to_gamma(muted(), lit * 0.65))
            };
            ui.painter().rect_stroke(place, radius, border, egui::StrokeKind::Inside);

            // 右键菜单：支持直接连接、断开连接、打开设置、删除电脑或重置全部配对
            let has_preview = self.previews.remotes.contains_key(&side);
            let has_code = !self.settings.lan_code.is_empty();
            response.context_menu(|ui| {
                ui.set_min_width(136.0);
                if active {
                    if ui.button(t("连接电脑")).clicked() {
                        chosen = Some(MainAction::Guide);
                        ui.close();
                    }
                    if ui.button(t("设置")).clicked() {
                        chosen = Some(MainAction::Setup);
                        ui.close();
                    }
                    if has_code {
                        ui.separator();
                        if ui.button(egui::RichText::new(t("断开配对")).color(ALERT)).clicked() {
                            chosen = Some(MainAction::UnpairAll);
                            ui.close();
                        }
                    }
                } else {
                    if ui.button(t("连接")).clicked() {
                        chosen = Some(MainAction::Go(side.clone()));
                        ui.close();
                    }
                    if ui.add_enabled(is_viewing || has_preview, egui::Button::new(t("断开连接"))).clicked() {
                        chosen = Some(MainAction::Disconnect(side.clone()));
                        ui.close();
                    }
                    let is_win = self.settings.windowed.contains(&side);
                    let win_label = if is_win { t("✔ 窗口模式") } else { t("窗口模式") };
                    if ui.button(win_label).clicked() {
                        chosen = Some(MainAction::ToggleWindowed(side.clone()));
                        ui.close();
                    }
                    if ui.button(t("设置")).clicked() {
                        chosen = Some(MainAction::Setup);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(egui::RichText::new(t("删除")).color(ALERT)).clicked() {
                        chosen = Some(MainAction::Remove(side.clone()));
                        ui.close();
                    }
                    if has_code && ui.button(egui::RichText::new(t("断开配对")).color(ALERT)).clicked() {
                        chosen = Some(MainAction::UnpairAll);
                        ui.close();
                    }
                }
            });

            if response.clicked() {
                chosen = Some(MainAction::Go(side));
            }
        }
        chosen
    }
}

fn draw_thumbnail(ui: &Ui, tex: &TextureHandle, area: Rect) {
    let size = tex.resolution_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let draw_size = size * scale;
    let place = Rect::from_center_size(area.center(), draw_size);
    ui.painter().image(tex.id(), place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}
