//! 更新窗口：说明新版本改了什么，可以更新、以后再说，或跳过这个版本。
use super::*;
use eframe::egui::{RichText, ViewportCommand};
use shibaflip::update::{self, Release, VERSION};
use std::time::Instant;

#[derive(Default)]
enum Stage {
    #[default]
    Asking,
    Loading(f32),
    Failed(String),
}

#[derive(Default)]
pub struct Updates {
    found: Option<Release>,
    stage: Stage,
    since: Option<Instant>,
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
                    self.updates = Updates { found: Some(release), ..Default::default() };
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
            .with_title(t("有新版本"))
            .with_transparent(false)
            .with_inner_size(vec2(440.0, 380.0))
            .with_resizable(false)
            .with_maximize_button(false);
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            let shown = appear(&ctx, *self.updates.since.get_or_insert_with(Instant::now));
            ui.set_opacity(shown);
            egui::Frame::new().inner_margin(24).show(ui, |ui| self.update_ui(ui, &release));
            if ctx.input(|i| i.viewport().close_requested()) && !self.updates.busy() {
                self.updates.found = None;
            }
        });
    }

    fn update_ui(&mut self, ui: &mut Ui, release: &Release) {
        ui.label(RichText::new(format!("ShibaFlip {}", release.version)).size(20.0));
        ui.label(RichText::new(tf("现在用的是 {}", &[&VERSION])).color(muted()));
        ui.add_space(4.0);
        let height = ui.available_height() - 76.0;
        egui::Frame::new().fill(soft()).corner_radius(10).inner_margin(14).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(height - 28.0).min_scrolled_height(height - 28.0).auto_shrink(false).show(ui, |ui| {
                show_notes(ui, update::notes(&release.notes, lang::chinese()));
            });
        });
        // 占住一行，按钮才不会随着状态上下跳
        ui.allocate_ui(vec2(ui.available_width(), 18.0), |ui| match &self.updates.stage {
            Stage::Loading(share) => {
                ui.add(egui::ProgressBar::new(*share).desired_height(6.0).fill(ink()));
            }
            Stage::Failed(error) => {
                ui.add(egui::Label::new(RichText::new(error).color(ALERT)).truncate());
            }
            Stage::Asking => {
                ui.label("");
            }
        });
        let busy = self.updates.busy();
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new(t("跳过这个版本"))).clicked() {
                self.settings.skip = release.version.clone();
                self.updates.found = None;
                self.save();
            }
            if matches!(self.updates.stage, Stage::Failed(_)) && ui.button(t("打开下载页")).clicked() {
                update::open_page();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = RichText::new(if busy { t("正在更新…") } else { t("更新") }).color(paper());
                if ui.add_enabled(!busy, egui::Button::new(text).fill(ink())).clicked() {
                    self.updates.stage = Stage::Loading(0.0);
                    let (release, notify) = (release.clone(), self.notify.clone());
                    thread::spawn(move || {
                        let result = update::install(&release, |share| notify(Event::Progress(share)));
                        notify(Event::Installed(result));
                    });
                }
                if ui.add_enabled(!busy, egui::Button::new(t("以后再说"))).clicked() {
                    self.updates.found = None;
                }
            });
        });
    }
}

/// 发布说明只用到几种简单的格式：标题、粗体小标题和列表。
fn show_notes(ui: &mut Ui, notes: &str) {
    for line in notes.lines().map(str::trim_end) {
        let plain = line.replace("**", "").replace('`', "");
        let trimmed = plain.trim_start();
        if trimmed.is_empty() {
            ui.add_space(2.0);
        } else if line.starts_with('#') || line.starts_with("**") {
            ui.label(RichText::new(trimmed.trim_start_matches('#').trim()).size(14.0).strong());
        } else if let Some(item) = trimmed.strip_prefix("- ") {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new("·").color(muted()));
                ui.add(egui::Label::new(item).wrap());
            });
        } else {
            ui.add(egui::Label::new(trimmed).wrap());
        }
    }
}
