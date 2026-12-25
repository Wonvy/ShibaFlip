//! 设置窗口：每行一台电脑，每列一台显示器。
use super::*;
use eframe::egui::ViewportCommand;
use shibaflip::monitors::{COMMON, input_name};
use std::collections::BTreeSet;

const KEEP: &str = "不切换";

fn id() -> ViewportId {
    ViewportId::from_hash_of("setup")
}

/// 还没有保存的内容。
pub struct Draft {
    values: Settings,
    hint: &'static str,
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
            Some("配对码至少要 6 位")
        } else if self.values.remote && !code::is_strong(code) {
            Some("允许远程时，配对码要用“生成”的")
        } else if self.values.remote && desktop::current().is_none() {
            Some("新版还不支持远程操作这种系统")
        } else {
            None
        }
    }
}

impl App {
    pub fn open_setup(&mut self, ctx: &Context) {
        if self.draft.is_none() {
            let mut draft = Draft { values: self.settings.clone(), hint: "在一台上生成，抄到其他电脑" };
            draft.fill(&self.scanned);
            self.draft = Some(draft);
        }
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    pub fn setup_window(&mut self, ctx: &Context) {
        let Some(mut draft) = self.draft.take() else { return };
        let usable: Vec<Monitor> = self.scanned.iter().filter(|m| m.current.is_some()).cloned().collect();
        let rows = draft.values.count.min(9) as f32;
        let size = vec2((260.0 + usable.len() as f32 * 190.0).max(470.0), 236.0 + rows * 36.0);
        let builder =
            egui::ViewportBuilder::default().with_icon(ICON.clone()).with_title("设置").with_inner_size(size).with_maximize_button(false);
        let mut keep = true;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, PAPER);
            egui::Frame::new().inner_margin(24).show(ui, |ui| {
                keep = self.setup_ui(ui, &mut draft, &usable, rows * 36.0 + 24.0);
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
        let grey = |text: &str| egui::RichText::new(text).color(MUTED);
        egui::ScrollArea::both().max_height(table).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("computers").num_columns(2 + usable.len()).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
                ui.label(grey("本机"));
                ui.label(grey("名称"));
                for monitor in usable {
                    ui.label(grey(&format!("{} 接口", monitor.name)));
                }
                ui.end_row();
                for side in draft.values.sides() {
                    ui.radio_value(&mut draft.values.this_pc, side.clone(), &side);
                    let name = draft.values.names.entry(side.clone()).or_default();
                    ui.add(egui::TextEdit::singleline(name).hint_text(format!("电脑 {side}")).desired_width(130.0));
                    for monitor in usable {
                        choose_input(ui, draft, monitor, &side);
                    }
                    ui.end_row();
                }
            });
        });
        ui.horizontal(|ui| {
            if ui.button("＋").clicked() && draft.values.count < 1000 {
                draft.values.count += 1;
            }
            if ui.add_enabled(draft.values.count > 2, egui::Button::new("－")).clicked() {
                draft.shrink();
            }
            if ui.button("刷新显示器").clicked() {
                self.scan();
            }
        });
        let hidden = self.scanned.len() - usable.len();
        if usable.is_empty() {
            ui.label(grey("没有可切换接口的显示器（可以打开它菜单里的 DDC/CI）"));
        } else if hidden > 0 {
            ui.label(grey(&format!("另有 {hidden} 台显示器没有打开 DDC/CI")));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("配对码");
            ui.add(egui::TextEdit::singleline(&mut draft.values.lan_code).desired_width(230.0));
            if ui.button("生成").clicked() {
                draft.values.lan_code = code::generate();
            }
        });
        ui.checkbox(&mut draft.values.remote, "允许配对的电脑看到并操作本机");
        let mut keep = true;
        ui.horizontal(|ui| {
            ui.label(grey(draft.hint));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = egui::RichText::new("保存").color(PAPER);
                if ui.add(egui::Button::new(text).fill(INK)).clicked() {
                    draft.values.lan_code = code::tidy(&draft.values.lan_code);
                    match draft.problem() {
                        Some(problem) => draft.hint = problem,
                        None => {
                            self.apply(draft);
                            keep = false;
                        }
                    }
                }
            });
        });
        keep
    }

    fn apply(&mut self, draft: &Draft) {
        // 只取设置窗口里有的几项，其余的可能已经在别处改过
        let (new, old) = (draft.values.clone(), self.settings.clone());
        self.settings.names = new.names.into_iter().map(|(s, n)| (s, n.trim().to_string())).filter(|(_, n)| !n.is_empty()).collect();
        (self.settings.this_pc, self.settings.count, self.settings.inputs) = (new.this_pc, new.count, new.inputs);
        (self.settings.lan_code, self.settings.remote) = (new.lan_code, new.remote);
        self.say("设置已保存");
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
    let text = chosen.map_or(KEEP.to_string(), input_name);
    egui::ComboBox::from_id_salt((&monitor.key, side)).selected_text(text).width(150.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut chosen, None, KEEP);
        for value in options {
            ui.selectable_value(&mut chosen, Some(value), input_name(value));
        }
    });
    match chosen {
        Some(value) => sides.insert(side.to_string(), value),
        None => sides.remove(side),
    };
}
