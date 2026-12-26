//! 设置窗口：每行一台电脑，每列一台显示器。
use super::*;
use eframe::egui::ViewportCommand;
use eframe::egui::{Rect, Sense};
use shibaflip::monitors::{COMMON, input_name};
use shibaflip::settings::{arrange, side_id};
use shibaflip::update::VERSION;
use std::collections::BTreeSet;

const KEEP: &str = "不切换";
const HEAD: f32 = 26.0;
const ROW: f32 = 36.0;
/// 本机和名称两列的宽度。
const FIXED: f32 = 192.0;
const COLUMN: f32 = 172.0;

fn id() -> ViewportId {
    ViewportId::from_hash_of("setup")
}

/// 还没有保存的内容。
pub struct Draft {
    values: Settings,
    pub hint: String,
}

impl Draft {
    /// 还没设置过的显示器，先把它现在的接口算作本机的。
    pub fn fill(&mut self, monitors: &[Monitor]) {
        for monitor in monitors {
            let sides = self.values.inputs.entry(monitor.key.clone()).or_default();
            if let (Some(current), true) = (monitor.current, sides.is_empty()) {
                sides.insert(self.values.this_pc.clone(), current);
            }
        }
        self.values.inputs.retain(|_, sides| !sides.is_empty());
    }

    fn shrink(&mut self) {
        self.values.count -= 1;
        let gone = side_id(self.values.count);
        self.values.names.remove(&gone);
        for sides in self.values.inputs.values_mut() {
            sides.remove(&gone);
        }
        if self.values.this_pc == gone {
            self.values.this_pc = "A".into();
        }
    }

    /// 不能保存的原因。
    fn problem(&self) -> Option<&'static str> {
        let code = &self.values.lan_code;
        if !code.is_empty() && code.chars().count() < code::MIN_LENGTH {
            Some(t("配对码至少要 6 位"))
        } else if self.values.remote && !code::is_strong(code) {
            Some(t("允许远程时，配对码要用“生成”的"))
        } else if self.values.remote && desktop::current().is_none() {
            Some(t("新版还不支持远程操作这种系统"))
        } else {
            None
        }
    }
}

impl App {
    pub fn open_setup(&mut self, ctx: &Context) {
        if self.draft.is_none() {
            let mut draft = Draft { values: self.settings.clone(), hint: t("用“新手引导”配对最简单，不用抄配对码").into() };
            draft.fill(&self.scanned);
            self.draft = Some(draft);
        }
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    pub fn setup_window(&mut self, ctx: &Context) {
        let Some(mut draft) = self.draft.take() else { return };
        let usable: Vec<Monitor> = self.scanned.iter().filter(|m| m.current.is_some()).cloned().collect();
        let usable = arrange(usable, &self.settings.monitor_order, |m| &m.key);
        let table = draft.values.count.min(9) as f32 * ROW + HEAD;
        let size = vec2((FIXED + usable.len() as f32 * COLUMN + 48.0).clamp(520.0, 1100.0), 372.0 + table);
        let builder =
            egui::ViewportBuilder::default().with_icon(ICON.clone()).with_title(t("设置")).with_inner_size(size).with_maximize_button(false);
        let mut keep = true;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            egui::Frame::new().inner_margin(24).show(ui, |ui| {
                keep = self.setup_ui(ui, &mut draft, &usable, table);
            });
            keep &= !ui.input(|i| i.viewport().close_requested());
        });
        if keep {
            self.draft = Some(draft);
        } else {
            ctx.request_repaint();
        }
    }

    fn setup_ui(&mut self, ui: &mut Ui, draft: &mut Draft, usable: &[Monitor], table: f32) -> bool {
        let grey = |text: &str| egui::RichText::new(text).color(muted());
        self.table(ui, draft, usable, table);
        ui.horizontal(|ui| {
            if ui.button("＋").clicked() && draft.values.count < 1000 {
                draft.values.count += 1;
            }
            if ui.add_enabled(draft.values.count > 2, egui::Button::new("－")).clicked() {
                draft.shrink();
            }
            if ui.button(t("刷新显示器")).clicked() {
                self.scan();
            }
        });
        let hidden = self.scanned.len() - usable.len();
        if usable.is_empty() && cfg!(target_os = "macos") {
            ui.label(grey(t("要切换显示器接口，请先安装 m1ddc")));
        } else if usable.is_empty() {
            ui.label(grey(t("没有可切换接口的显示器（可以打开它菜单里的 DDC/CI）")));
        } else if hidden > 0 {
            ui.label(grey(&tf("另有 {} 台显示器没有打开 DDC/CI", &[&hidden])));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(t("配对码"));
            ui.add(egui::TextEdit::singleline(&mut draft.values.lan_code).desired_width(230.0));
            if ui.add_enabled(!draft.values.lan_code.is_empty(), egui::Button::new(t("复制"))).clicked() {
                ui.copy_text(draft.values.lan_code.clone());
                draft.hint = t("配对码已复制").into();
            }
            if ui.button(t("生成")).clicked() {
                draft.values.lan_code = code::generate();
            }
        });
        ui.checkbox(&mut draft.values.remote, t("允许配对的电脑看到并操作本机"));
        ui.separator();
        self.look_rows(ui);
        let mut keep = true;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = egui::RichText::new(t("保存")).color(paper());
                if ui.add(egui::Button::new(text).fill(ink())).clicked() {
                    draft.values.lan_code = code::tidy(&draft.values.lan_code);
                    match draft.problem() {
                        Some(problem) => draft.hint = problem.into(),
                        None => {
                            self.apply(draft);
                            keep = false;
                        }
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(grey(&draft.hint)).truncate());
                });
            });
        });
        keep
    }

    /// 每行一台电脑，每列一台显示器。按住显示器的名字可以左右拖动。
    fn table(&mut self, ui: &mut Ui, draft: &mut Draft, usable: &[Monitor], height: f32) {
        let sides = draft.values.sides();
        egui::ScrollArea::both().max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            let whole = vec2(FIXED + usable.len() as f32 * COLUMN, HEAD + sides.len() as f32 * ROW);
            let start = ui.allocate_exact_size(whole, Sense::hover()).0.min;
            let cell = |x: f32, row: usize, width: f32| {
                let (y, height) = if row == 0 { (0.0, HEAD) } else { (HEAD + (row - 1) as f32 * ROW, ROW) };
                Rect::from_min_size(start + vec2(x, y), vec2(width, height))
            };
            let put = |ui: &mut Ui, place: Rect, add: &mut dyn FnMut(&mut Ui)| {
                let layout = egui::Layout::left_to_right(egui::Align::Center);
                ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), |ui| add(ui));
            };
            let title = |ui: &mut Ui, place: Rect, text: &str| {
                put(ui, place, &mut |ui| drop(ui.add(egui::Label::new(egui::RichText::new(text).color(muted())).selectable(false).truncate())));
            };
            title(ui, cell(0.0, 0, 52.0), t("本机"));
            title(ui, cell(56.0, 0, 130.0), t("名称"));
            for (n, side) in sides.iter().enumerate() {
                put(ui, cell(0.0, n + 1, 52.0), &mut |ui| drop(ui.radio_value(&mut draft.values.this_pc, side.clone(), side)));
                let name = draft.values.names.entry(side.clone()).or_default();
                let hint = tf("电脑 {}", &[side]);
                put(ui, cell(56.0, n + 1, 130.0), &mut |ui| drop(ui.add(egui::TextEdit::singleline(name).hint_text(&hint).desired_width(122.0))));
            }
            let mut order: Vec<String> = usable.iter().map(|m| m.key.clone()).collect();
            let slot = |n: usize| vec2(FIXED + n as f32 * COLUMN, 0.0);
            for key in self.columns.top_last(&order) {
                let Some(monitor) = usable.iter().find(|m| m.key == key) else { continue };
                let n = order.iter().position(|k| *k == key).unwrap_or(0);
                let mut at = self.columns.step(ui.ctx(), &key, slot(n));
                at.y = 0.0; // 只左右移动
                let held = self.columns.holds(&key);
                let whole = Rect::from_min_size(start + at, vec2(COLUMN - 6.0, HEAD + sides.len() as f32 * ROW));
                if held {
                    ui.painter().rect_filled(whole, 8.0, paper());
                    ui.painter().rect_stroke(whole, 8.0, (1.0, muted()), egui::StrokeKind::Inside);
                }
                let head = cell(at.x, 0, COLUMN - 6.0);
                let grip = ui.interact(head, ui.scope_id().with(("column", &key)), Sense::drag());
                let grip = grip.on_hover_cursor(egui::CursorIcon::Grab);
                title(ui, head.translate(vec2(8.0, 0.0)).with_max_x(head.max.x - 4.0), &tf("{} 接口", &[&monitor.name]));
                for (n, side) in sides.iter().enumerate() {
                    put(ui, cell(at.x + 4.0, n + 1, COLUMN - 14.0), &mut |ui| choose_input(ui, draft, monitor, side));
                }
                if self.columns.drag(&grip, &key, at, slot, &mut order) || held {
                    // 没插着的显示器也留在名单里，插回来时顺序不变
                    let missing: Vec<_> = self.settings.monitor_order.iter().filter(|k| !order.contains(k)).cloned().collect();
                    self.settings.monitor_order = order.iter().cloned().chain(missing).collect();
                    if !self.columns.holds(&key) {
                        self.save();
                    }
                }
            }
        });
    }

    /// 外观、语言和更新。这几项选了马上生效，不用按保存。
    fn look_rows(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(t("外观"));
            let themes = [(Theme::Auto, t("跟随系统")), (Theme::Light, t("浅色")), (Theme::Dark, t("深色"))];
            let mut theme = self.settings.theme;
            let now = themes.iter().find(|(value, _)| *value == theme).map_or("", |v| v.1);
            egui::ComboBox::from_id_salt("theme").selected_text(now).width(100.0).show_ui(ui, |ui| {
                for (value, text) in themes {
                    ui.selectable_value(&mut theme, value, text);
                }
            });
            if theme != self.settings.theme {
                self.settings.theme = theme;
                self.show_theme(ui.ctx());
                self.save();
            }
            ui.add_space(8.0);
            ui.label(t("语言"));
            let mut choice = self.settings.language.clone();
            let built_in = [("", t("跟随系统")), ("zh", "中文"), ("en", "English")];
            let now = built_in.iter().find(|(value, _)| *value == choice).map_or(choice.clone(), |v| v.1.to_string());
            egui::ComboBox::from_id_salt("language").selected_text(now).width(100.0).show_ui(ui, |ui| {
                for (value, text) in built_in {
                    ui.selectable_value(&mut choice, value.to_string(), text);
                }
                for name in &self.languages {
                    ui.selectable_value(&mut choice, name.clone(), name);
                }
            });
            if choice != self.settings.language {
                self.set_language(choice);
            }
            if ui.button(t("导出")).clicked() {
                self.export_language();
            }
            if ui.button(t("导入")).clicked() {
                self.import_language();
            }
        });
        ui.horizontal(|ui| {
            ui.label(tf("版本 {}", &[&VERSION]));
            if ui.button(t("检查更新")).clicked() {
                self.check_update(true);
            }
            if ui.button(t("新手引导")).clicked() {
                self.open_guide(&ui.ctx().clone());
            }
            if ui.checkbox(&mut self.settings.auto_update, t("自动检查更新")).changed() {
                self.save();
            }
        });
    }

    fn export_language(&self) {
        let dialog = rfd::AsyncFileDialog::new().add_filter("JSON", &["json"]).set_file_name("ShibaFlip-language.json").save_file();
        let notify = self.notify.clone();
        thread::spawn(move || {
            let Some(file) = pollster::block_on(dialog) else { return };
            notify(Event::Note(match lang::export(file.path()) {
                Ok(()) => t("已导出。改好译文和 language 里的名字，再导入").into(),
                Err(error) => tf("没有导出：{}", &[&error]),
            }));
        });
    }

    fn import_language(&self) {
        let dialog = rfd::AsyncFileDialog::new().add_filter("JSON", &["json"]).pick_file();
        let notify = self.notify.clone();
        thread::spawn(move || {
            let Some(file) = pollster::block_on(dialog) else { return };
            notify(Event::Language(lang::import(file.path(), &lang::folder())));
        });
    }

    fn apply(&mut self, draft: &Draft) {
        // 只取设置窗口里有的几项，其余的可能已经在别处改过
        let (new, old) = (draft.values.clone(), self.settings.clone());
        self.settings.names = new.names.into_iter().map(|(s, n)| (s, n.trim().to_string())).filter(|(_, n)| !n.is_empty()).collect();
        (self.settings.this_pc, self.settings.count, self.settings.inputs) = (new.this_pc, new.count, new.inputs);
        (self.settings.lan_code, self.settings.remote) = (new.lan_code, new.remote);
        self.say(t("设置已保存"));
        self.save();
        let now = &self.settings;
        if (&old.lan_code, old.remote, &old.this_pc) != (&now.lan_code, now.remote, &now.this_pc) {
            self.start_lan();
        }
        self.bar.settle();
    }
}

fn choose_input(ui: &mut Ui, draft: &mut Draft, monitor: &Monitor, side: &str) {
    let sides = draft.values.inputs.entry(monitor.key.clone()).or_default();
    let known = if monitor.inputs.is_empty() { &COMMON[..] } else { &monitor.inputs };
    let options: BTreeSet<u8> = known.iter().chain(&monitor.current).chain(sides.values()).copied().collect();
    let mut chosen = sides.get(side).copied();
    let text = chosen.map_or(t(KEEP).to_string(), input_name);
    egui::ComboBox::from_id_salt((&monitor.key, side)).selected_text(text).width(150.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut chosen, None, t(KEEP));
        for value in options {
            ui.selectable_value(&mut chosen, Some(value), input_name(value));
        }
    });
    match chosen {
        Some(value) => sides.insert(side.to_string(), value),
        None => sides.remove(side),
    };
}
