//! 更新窗口：参考 ShibaFont 的 UpdateDialog 布局，顶部展示 16:9 广告位，下方依次呈现版本对比卡片、可滚动更新日志、进度条与操作按钮。
use super::*;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{CursorIcon, FontFamily, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, ViewportCommand, pos2};
use shibaflip::update::{self, Release, VERSION};
use shibaflip::update_ad::{self, AD_CONTACT_WECHAT, UPDATE_DIALOG_AD, UpdateAdSlotConfig};
use std::time::{Duration, Instant};

#[derive(Default)]
enum Stage {
    #[default]
    Asking,
    Loading(f32),
    Failed(String),
}

#[derive(Default)]
enum BannerState {
    #[default]
    Idle,
    Fetching,
    Ready(TextureHandle),
    Failed,
}

#[derive(Default)]
pub struct Updates {
    found: Option<Release>,
    stage: Stage,
    since: Option<Instant>,
    banner: BannerState,
    contact_copied: Option<Instant>,
}

impl Updates {
    pub fn progress(&mut self, share: f32) {
        if let Stage::Loading(now) = &mut self.stage {
            *now = share;
        }
    }

    fn busy(&self) -> bool {
        matches!(self.stage, Stage::Loading(_))
    }
}

fn id() -> ViewportId {
    ViewportId::from_hash_of("update")
}

fn border_color() -> Color32 {
    shade(0xE4, 0x32)
}

impl App {
    /// asked：是用户自己点的，没有新版本时也要说一声。
    pub fn check_update(&mut self, asked: bool) {
        if self.updates.busy() {
            return;
        }
        if asked {
            self.note(t("正在检查更新…").into());
        }
        let notify = self.notify.clone();
        thread::spawn(move || notify(Event::Update(update::check(), asked)));
    }

    pub fn update_checked(&mut self, result: Result<Option<Release>, String>, asked: bool) {
        match result {
            Ok(Some(release)) if asked || release.version != self.settings.skip => {
                if !self.updates.busy() {
                    let existing_banner = match std::mem::take(&mut self.updates.banner) {
                        BannerState::Ready(tex) => BannerState::Ready(tex),
                        _ => BannerState::Idle,
                    };
                    self.updates = Updates { found: Some(release), banner: existing_banner, ..Default::default() };
                    self.ensure_ad_banner();
                }
                if asked {
                    self.note(String::new());
                }
            }
            Ok(None) if asked => self.note(t("已经是最新版本").into()),
            Err(error) if asked => self.note(tf("没有检查成功：{}", &[&error])),
            _ => {} // 自动检查时不打扰
        }
    }

    fn ensure_ad_banner(&mut self) {
        if !matches!(self.updates.banner, BannerState::Idle) {
            return;
        }
        let Some(url) = UPDATE_DIALOG_AD.image_url() else { return };
        self.updates.banner = BannerState::Fetching;
        let url = url.to_string();
        let notify = self.notify.clone();
        thread::spawn(move || notify(Event::AdBanner(update_ad::fetch_banner_bytes(&url))));
    }

    pub fn ad_banner_loaded(&mut self, result: Result<Vec<u8>, String>, ctx: &Context) {
        let Ok(bytes) = result else {
            self.updates.banner = BannerState::Failed;
            return;
        };
        let decoded = decode_banner_image(&bytes);
        match decoded {
            Some(image) => {
                let tex = ctx.load_texture("update_ad_banner", image, TextureOptions::LINEAR);
                self.updates.banner = BannerState::Ready(tex);
            }
            None => self.updates.banner = BannerState::Failed,
        }
    }

    pub fn update_installed(&mut self, result: Result<PathBuf, String>, ctx: &Context) {
        match result.and_then(|path| update::restart(&path).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.close_view();
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            }
            Err(error) => self.updates.stage = Stage::Failed(error),
        }
    }

    pub fn update_window(&mut self, ctx: &Context) {
        // 正在看远程画面时先不打扰
        let Some(release) = self.updates.found.clone().filter(|_| self.view.is_none()) else { return };
        let builder = egui::ViewportBuilder::default()
            .with_icon(ICON.clone())
            .with_title(t("发现新版本"))
            .with_transparent(false)
            .with_inner_size(vec2(456.0, 568.0))
            .with_resizable(false)
            .with_maximize_button(false);
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            let shown = appear(&ctx, *self.updates.since.get_or_insert_with(Instant::now));
            ui.set_opacity(shown);
            egui::Frame::new().inner_margin(20).show(ui, |ui| self.update_ui(ui, &release));
            if ctx.input(|i| i.viewport().close_requested()) && !self.updates.busy() {
                self.updates.found = None;
            }
        });
    }

    fn update_ui(&mut self, ui: &mut Ui, release: &Release) {
        // 顶部标题栏
        ui.horizontal(|ui| {
            draw_download_icon(ui, 15.0, ink());
            ui.label(RichText::new(t("发现新版本")).size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("ShibaFlip").size(11.5).color(muted()));
            });
        });
        ui.add_space(10.0);

        // 16:9 广告位横幅（默认显示「广告位招租 16:9」占位卡片，配置图片后自动展示推广图）
        self.draw_ad_slot(ui, UPDATE_DIALOG_AD);
        ui.add_space(10.0);

        // 版本对比卡片（当前 vX → 最新 vY + 发布日期）
        egui::Frame::new()
            .fill(soft())
            .stroke((1.0, border_color()))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tf("当前 v{} → 最新 v{}", &[&VERSION, &release.version]))
                            .monospace()
                            .size(12.5)
                            .color(ink()),
                    );
                    if let Some(date) = &release.published_at {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(tf("发布于 {}", &[date])).size(11.5).color(muted()));
                        });
                    }
                });
            });
        ui.add_space(10.0);

        // 为下方进度/报错区域和底部按钮栏预留精确高度
        let status_reserve = match &self.updates.stage {
            Stage::Loading(_) => 40.0,
            Stage::Failed(_) => 48.0,
            Stage::Asking => 10.0,
        };
        let notes_outer = (ui.available_height() - status_reserve - 32.0).max(96.0);
        let notes_inner = (notes_outer - 20.0).max(76.0);

        // 可滚动更新日志卡片
        egui::Frame::new()
            .fill(shade(0xFA, 0x16))
            .stroke((1.0, border_color()))
            .corner_radius(8.0)
            .inner_margin(egui::Margin { left: 12, right: 8, top: 10, bottom: 10 })
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(notes_inner)
                    .min_scrolled_height(notes_inner)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // 右侧留出 6px，确保细圆角浮动滚动条不遮挡日志正文
                        egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 6, top: 0, bottom: 0 }).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            show_notes(ui, update::notes(&release.notes, lang::chinese()));
                        });
                    });
            });

        // 下载进度条 / 失败提示
        match &self.updates.stage {
            Stage::Loading(share) => {
                ui.add_space(8.0);
                let pct = (share * 100.0).round().clamp(0.0, 100.0) as u32;
                let phase = if *share >= 0.995 { t("正在安装更新…") } else { t("正在下载更新…") };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(phase).size(12.0).color(muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{pct}%")).monospace().size(12.0).color(muted()));
                    });
                });
                ui.add_space(4.0);
                let (track, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(track, 3.0, soft());
                let fill_w = (track.width() * share.clamp(0.0, 1.0)).max(if *share > 0.0 { 6.0 } else { 0.0 });
                if fill_w > 0.0 {
                    let filled = Rect::from_min_size(track.min, vec2(fill_w, track.height()));
                    painter.rect_filled(filled, 3.0, ink());
                }
                ui.add_space(8.0);
            }
            Stage::Failed(error) => {
                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(ALERT.gamma_multiply(0.10))
                    .stroke((1.0, ALERT.gamma_multiply(0.38)))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(error).size(12.0).color(ALERT)).wrap());
                    });
                ui.add_space(8.0);
            }
            Stage::Asking => {
                ui.add_space(10.0);
            }
        }

        // 底部操作按钮行
        let busy = self.updates.busy();
        ui.horizontal(|ui| {
            let skip_btn = egui::Button::new(RichText::new(t("跳过此版本")).size(12.5).color(muted()))
                .frame_when_inactive(false)
                .min_size(vec2(0.0, 28.0));
            if ui.add_enabled(!busy, skip_btn).clicked() {
                self.settings.skip = release.version.clone();
                self.updates.found = None;
                self.save();
            }
            if matches!(self.updates.stage, Stage::Failed(_))
                && ui.add(egui::Button::new(RichText::new(t("前往发布页下载")).size(12.5)).min_size(vec2(0.0, 28.0))).clicked()
            {
                update::open_page();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let primary_label = RichText::new(if busy { t("正在更新…") } else { t("下载并安装") }).size(12.5).color(paper());
                let primary_btn = egui::Button::new(primary_label).fill(ink()).corner_radius(6.0).min_size(vec2(0.0, 28.0));
                if ui.add_enabled(!busy, primary_btn).clicked() {
                    self.updates.stage = Stage::Loading(0.0);
                    let (release, notify) = (release.clone(), self.notify.clone());
                    thread::spawn(move || {
                        let result = update::install(&release, |share| notify(Event::Progress(share)));
                        notify(Event::Installed(result));
                    });
                }
                let later_btn = egui::Button::new(RichText::new(t("暂不更新")).size(12.5))
                    .frame_when_inactive(false)
                    .min_size(vec2(0.0, 28.0));
                if ui.add_enabled(!busy, later_btn).clicked() {
                    self.updates.found = None;
                }
            });
        });
    }

    /// 16:9 广告位卡片（支持自定义图片 + 外链跳转，以及默认极简「广告位招租 16:9」虚线占位）。
    fn draw_ad_slot(&mut self, ui: &mut Ui, ad: UpdateAdSlotConfig) {
        let width = ui.available_width();
        let height = (width * 9.0 / 16.0).round();
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        let hovered = response.hovered();
        let link = ad.link_url();
        let clickable = link.is_some();

        if let BannerState::Ready(tex) = &self.updates.banner {
            let uv = cover_uv(tex.resolution_vec2(), rect.size());
            egui::Image::new(tex).uv(uv).corner_radius(10.0).paint_at(ui, rect);
            let painter = ui.painter();
            let stroke_color = if clickable && hovered { ink().gamma_multiply(0.55) } else { border_color() };
            painter.rect_stroke(rect.shrink(0.5), 10.0, (1.0, stroke_color), egui::StrokeKind::Inside);

            // 左上角「推广」角标
            draw_overlay_pill(painter, rect.min + vec2(8.0, 8.0), false, t("推广"), Color32::from_black_alpha(150), Color32::from_white_alpha(235), None);
            // 右下角「前往查看」角标
            if clickable {
                let visit = format!("↗ {}", t("前往查看"));
                draw_overlay_pill(
                    painter,
                    pos2(rect.max.x - 8.0, rect.max.y - 8.0),
                    true,
                    &visit,
                    Color32::from_black_alpha(160),
                    Color32::WHITE,
                    None,
                );
            }
            let tip = ad.title().or(link).unwrap_or(t("推广"));
            let response = if clickable { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
            let response = response.on_hover_text(tip);
            if clickable && response.clicked() && let Some(url) = link {
                update::open_url(url);
            }
            return;
        }

        // 默认占位态：柔和底色 + 虚线圆角描边 + 居中「广告位招租 16:9」与邮箱
        let bg = if hovered { shade(0xEE, 0x2C) } else { shade(0xF6, 0x23) };
        let dash_color = if hovered { shade(0xB4, 0x50) } else { shade(0xCE, 0x3E) };
        let painter = ui.painter();
        painter.rect_filled(rect, 10.0, bg);
        draw_dashed_rounded_rect(painter, rect.shrink(0.75), 10.0, 5.5, 4.0, Stroke::new(1.1, dash_color));

        // 第一行：广告位招租 + 16:9 胶囊标签
        let title_galley = painter.layout_no_wrap(t("广告位招租").into(), FontId::proportional(14.5), ink());
        let ratio_galley = painter.layout_no_wrap("16:9".into(), FontId::monospace(10.5), muted());
        let badge_pad = vec2(6.0, 2.5);
        let badge_size = ratio_galley.size() + badge_pad * 2.0;
        let row1_gap = 7.0;
        let row1_w = title_galley.size().x + row1_gap + badge_size.x;
        let row1_y = rect.center().y - 12.0;
        let row1_x = rect.center().x - row1_w * 0.5;
        painter.galley(pos2(row1_x, row1_y - title_galley.size().y * 0.5), title_galley.clone(), ink());
        let badge_rect = Rect::from_min_size(pos2(row1_x + title_galley.size().x + row1_gap, row1_y - badge_size.y * 0.5), badge_size);
        painter.rect_filled(badge_rect, 4.0, shade(0xFF, 0x1D));
        painter.rect_stroke(badge_rect, 4.0, (1.0, border_color()), egui::StrokeKind::Inside);
        painter.galley(badge_rect.min + badge_pad, ratio_galley, muted());

        // 第二行：微信气泡矢量图标 + 微信号（或点击复制后的短暂反馈）
        let copied_recently = self.updates.contact_copied.is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        if copied_recently {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        let contact_text = if copied_recently {
            t("已复制微信号").to_string()
        } else {
            tf("微信号：{}", &[&AD_CONTACT_WECHAT])
        };
        let contact_color = if copied_recently { ink() } else { muted() };
        let contact_galley = painter.layout_no_wrap(contact_text, FontId::monospace(12.0), contact_color);
        let icon_size = vec2(15.0, 12.0);
        let row2_gap = 6.0;
        let row2_w = icon_size.x + row2_gap + contact_galley.size().x;
        let row2_y = rect.center().y + 14.0;
        let row2_x = rect.center().x - row2_w * 0.5;
        let icon_rect = Rect::from_min_size(pos2(row2_x, row2_y - icon_size.y * 0.5), icon_size);
        draw_wechat_icon(painter, icon_rect, contact_color, bg);
        painter.galley(pos2(row2_x + icon_size.x + row2_gap, row2_y - contact_galley.size().y * 0.5), contact_galley, contact_color);

        if clickable {
            let visit = format!("↗ {}", t("前往查看"));
            draw_overlay_pill(
                painter,
                pos2(rect.max.x - 8.0, rect.max.y - 8.0),
                true,
                &visit,
                paper().gamma_multiply(0.92),
                muted(),
                Some(border_color()),
            );
        }

        let tip = if clickable { ad.title().or(link).unwrap_or(t("前往查看")) } else { t("点击复制微信号") };
        let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip);
        if response.clicked() {
            if let Some(url) = link {
                update::open_url(url);
            } else {
                ui.ctx().copy_text(AD_CONTACT_WECHAT.to_string());
                self.updates.contact_copied = Some(Instant::now());
            }
        }
    }
}

fn decode_banner_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    if let Ok(icon) = eframe::icon_data::from_png_bytes(bytes) {
        return Some(egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba));
    }
    let pixels = update_ad::decode_jpeg_rgba(bytes).ok()?;
    Some(egui::ColorImage::from_rgba_unmultiplied([pixels.width, pixels.height], &pixels.rgba))
}

/// 等比铺满裁切（CSS object-cover），返回 UV 裁切区域。
fn cover_uv(image: egui::Vec2, target: egui::Vec2) -> Rect {
    if image.x <= 0.0 || image.y <= 0.0 || target.x <= 0.0 || target.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let image_aspect = image.x / image.y;
    let target_aspect = target.x / target.y;
    if image_aspect > target_aspect {
        let keep = target_aspect / image_aspect;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        let keep = image_aspect / target_aspect;
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
    }
}

fn draw_overlay_pill(
    painter: &egui::Painter,
    anchor: Pos2,
    bottom_right: bool,
    text: &str,
    fill: Color32,
    fg: Color32,
    stroke: Option<Color32>,
) {
    let galley = painter.layout_no_wrap(text.into(), FontId::proportional(10.5), fg);
    let pad = vec2(6.5, 2.5);
    let size = galley.size() + pad * 2.0;
    let min = if bottom_right { anchor - size } else { anchor };
    let pill = Rect::from_min_size(min, size);
    painter.rect_filled(pill, 4.5, fill);
    if let Some(color) = stroke {
        painter.rect_stroke(pill, 4.5, (1.0, color), egui::StrokeKind::Inside);
    }
    painter.galley(pill.min + pad, galley, fg);
}

/// 极简下载箭头图标（参考 Lucide ArrowDownToLine）。
fn draw_download_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    let s = Stroke::new(1.5, color);
    let cx = rect.center().x;
    let top = rect.min.y + 1.5;
    let tip_y = rect.max.y - 4.8;
    let tray_y = rect.max.y - 1.6;
    p.line_segment([pos2(cx, top), pos2(cx, tip_y)], s);
    p.line_segment([pos2(cx - 3.6, tip_y - 3.5), pos2(cx, tip_y)], s);
    p.line_segment([pos2(cx + 3.6, tip_y - 3.5), pos2(cx, tip_y)], s);
    p.line_segment([pos2(rect.min.x + 2.0, tray_y), pos2(rect.max.x - 2.0, tray_y)], s);
}

/// 极简微信双气泡图标。
fn draw_wechat_icon(painter: &egui::Painter, rect: Rect, color: Color32, fill_bg: Color32) {
    let stroke = Stroke::new(1.15, color);
    let back = Rect::from_min_size(rect.min, vec2(rect.width() * 0.68, rect.height() * 0.70));
    let front = Rect::from_min_size(
        pos2(rect.min.x + rect.width() * 0.34, rect.min.y + rect.height() * 0.30),
        vec2(rect.width() * 0.66, rect.height() * 0.68),
    );
    painter.rect_stroke(back, 3.5, stroke, egui::StrokeKind::Inside);
    painter.rect_filled(front, 3.0, fill_bg);
    painter.rect_stroke(front, 3.0, stroke, egui::StrokeKind::Inside);
    let dot_y = front.center().y;
    painter.circle_filled(pos2(front.center().x - 1.8, dot_y), 0.9, color);
    painter.circle_filled(pos2(front.center().x + 1.8, dot_y), 0.9, color);
}

/// 绘制圆角虚线边框，使占位卡片视觉与 ShibaFont 的 `border-dashed rounded-lg` 保持一致。
fn draw_dashed_rounded_rect(painter: &egui::Painter, rect: Rect, radius: f32, dash: f32, gap: f32, stroke: Stroke) {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut pts = Vec::with_capacity(32);
    let arc_steps = 6;
    let corners = [
        (pos2(rect.max.x - r, rect.min.y + r), -std::f32::consts::FRAC_PI_2, 0.0),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0, std::f32::consts::FRAC_PI_2),
        (pos2(rect.min.x + r, rect.max.y - r), std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (pos2(rect.min.x + r, rect.min.y + r), std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    for (center, start, end) in corners {
        for i in 0..=arc_steps {
            let a = start + (end - start) * (i as f32 / arc_steps as f32);
            pts.push(pos2(center.x + r * a.cos(), center.y + r * a.sin()));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    let cycle = (dash + gap).max(1.0);
    let mut acc = 0.0f32;
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let seg_len = a.distance(b);
        if seg_len <= 1e-4 {
            continue;
        }
        let dir = (b - a) / seg_len;
        let mut cursor = 0.0f32;
        while cursor < seg_len {
            let phase = (acc + cursor) % cycle;
            if phase < dash {
                let take = (dash - phase).min(seg_len - cursor);
                painter.line_segment([a + dir * cursor, a + dir * (cursor + take)], stroke);
                cursor += take;
            } else {
                cursor += (cycle - phase).min(seg_len - cursor);
            }
        }
        acc += seg_len;
    }
}

/// 轻量 Markdown 更新日志渲染（支持标题、分割线、列表、**加粗** 与 `行内代码`）。
fn show_notes(ui: &mut Ui, notes: &str) {
    let trimmed = notes.trim();
    if trimmed.is_empty() {
        ui.label(RichText::new(t("暂无详细更新说明。")).size(12.0).color(muted()));
        return;
    }
    let body_color = shade(0x34, 0xD4);
    let code_bg = shade(0xEB, 0x2C);
    ui.spacing_mut().item_spacing.y = 5.0;
    for raw in trimmed.lines() {
        let line = raw.trim();
        if line.is_empty() {
            ui.add_space(3.0);
        } else if line == "---" || line == "***" {
            let rect = ui.allocate_space(vec2(ui.available_width(), 8.0)).1;
            let y = rect.center().y;
            ui.painter().line_segment([pos2(rect.min.x, y), pos2(rect.max.x, y)], (1.0, border_color()));
        } else if let Some(rest) = line.strip_prefix("### ") {
            ui.add_space(2.0);
            ui.add(egui::Label::new(inline_markdown(rest, 12.5, ink(), code_bg)).wrap());
        } else if line.starts_with("## ") || line.starts_with("# ") {
            let rest = line.trim_start_matches('#').trim();
            ui.add_space(3.0);
            ui.add(egui::Label::new(inline_markdown(rest, 13.0, ink(), code_bg)).wrap());
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(vec2(6.0, 15.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 2.0, muted());
                ui.add(egui::Label::new(inline_markdown(item, 12.0, body_color, code_bg)).wrap());
            });
        } else {
            ui.add(egui::Label::new(inline_markdown(line, 12.0, body_color, code_bg)).wrap());
        }
    }
}

fn inline_markdown(text: &str, size: f32, base: Color32, code_bg: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = TextFormat { font_id: FontId::new(size, FontFamily::Proportional), color: base, ..Default::default() };
    let strong = TextFormat { font_id: FontId::new(size, FontFamily::Proportional), color: ink(), ..Default::default() };
    let code = TextFormat {
        font_id: FontId::new((size - 0.5).max(10.5), FontFamily::Monospace),
        color: ink(),
        background: code_bg,
        ..Default::default()
    };
    let mut rest = text;
    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');
        let next = match (next_bold, next_code) {
            (Some(b), Some(c)) => Some(if b <= c { (b, true) } else { (c, false) }),
            (Some(b), None) => Some((b, true)),
            (None, Some(c)) => Some((c, false)),
            (None, None) => None,
        };
        let Some((idx, is_bold)) = next else {
            job.append(rest, 0.0, normal.clone());
            break;
        };
        if idx > 0 {
            job.append(&rest[..idx], 0.0, normal.clone());
        }
        if is_bold {
            let after = &rest[idx + 2..];
            if let Some(end) = after.find("**")
                && end > 0
            {
                job.append(&after[..end], 0.0, strong.clone());
                rest = &after[end + 2..];
            } else {
                job.append("**", 0.0, normal.clone());
                rest = after;
            }
        } else {
            let after = &rest[idx + 1..];
            if let Some(end) = after.find('`')
                && end > 0
            {
                job.append(&format!(" {} ", &after[..end]), 0.0, code.clone());
                rest = &after[end + 1..];
            } else {
                job.append("`", 0.0, normal.clone());
                rest = after;
            }
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_uv_crops_wider_and_taller_images_from_center() {
        let wide = cover_uv(vec2(3200.0, 900.0), vec2(1600.0, 900.0));
        assert!((wide.min.x - 0.25).abs() < 1e-4 && (wide.max.x - 0.75).abs() < 1e-4);
        assert_eq!((wide.min.y, wide.max.y), (0.0, 1.0));

        let tall = cover_uv(vec2(1600.0, 1800.0), vec2(1600.0, 900.0));
        assert_eq!((tall.min.x, tall.max.x), (0.0, 1.0));
        assert!((tall.min.y - 0.25).abs() < 1e-4 && (tall.max.y - 0.75).abs() < 1e-4);
    }
}
