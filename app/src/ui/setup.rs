//! 设置窗口：分组卡片式布局（电脑与显示器、局域网与远程、偏好设置），整齐直观。
use super::*;
use eframe::egui::{Rect, RichText, Sense, ViewportCommand};
use shibaflip::monitors::{COMMON, input_name};
use shibaflip::settings::arrange;
use shibaflip::update::VERSION;
use std::collections::BTreeSet;

const KEEP: &str = "不切换";
const HEAD: f32 = 24.0;
const ROW: f32 = 34.0;
/// 本机、名称、可选公网远程地址、窗口模式与行尾删除按钮五列的宽度。
const FIXED: f32 = 486.0;
const COLUMN: f32 = 168.0;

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
        if let Some(target) = self.values.sides().into_iter().rev().find(|s| *s != self.values.this_pc) {
            self.values.remove_side(&target);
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

/// 统一的分组卡片容器：卡片内部控件采用浅底色，和卡片底色拉开清晰层次。
fn section_card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(title).size(12.0).color(muted()));
    ui.add_space(2.0);
    egui::Frame::new()
        .fill(soft())
        .stroke((1.0, shade(0xE6, 0x35)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let ctrl_bg = shade(0xFF, 0x20);
            let ctrl_hover = shade(0xF0, 0x32);
            let ctrl_active = shade(0xE4, 0x3E);
            ui.style_mut().visuals.extreme_bg_color = ctrl_bg;
            ui.style_mut().visuals.widgets.inactive.bg_fill = ctrl_bg;
            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = ctrl_bg;
            ui.style_mut().visuals.widgets.hovered.bg_fill = ctrl_hover;
            ui.style_mut().visuals.widgets.hovered.weak_bg_fill = ctrl_hover;
            ui.style_mut().visuals.widgets.active.bg_fill = ctrl_active;
            ui.style_mut().visuals.widgets.active.weak_bg_fill = ctrl_active;
            ui.style_mut().visuals.widgets.open.bg_fill = ctrl_hover;
            ui.style_mut().visuals.widgets.open.weak_bg_fill = ctrl_hover;
            body(ui);
        });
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
        let table = draft.values.sides().len().clamp(1, 6) as f32 * ROW + HEAD;
        let width = (FIXED + usable.len() as f32 * COLUMN + 72.0).clamp(660.0, 1160.0);
        let height = (486.0 + table).clamp(570.0, 790.0);
        let builder = egui::ViewportBuilder::default()
            .with_icon(ICON.clone())
            .with_title(t("设置"))
            .with_transparent(false)
            .with_inner_size(vec2(width, height))
            .with_maximize_button(false);
        let mut keep = true;
        let mut open_guide = false;
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, paper());
            egui::Frame::new().inner_margin(20).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                keep = self.setup_ui(ui, &mut draft, &usable, table, &mut open_guide);
            });
            keep &= !ui.input(|i| i.viewport().close_requested());
        });
        if keep {
            self.draft = Some(draft);
        } else {
            ctx.request_repaint();
        }
        if open_guide {
            self.open_guide(ctx);
        }
    }

    fn setup_ui(
        &mut self,
        ui: &mut Ui,
        draft: &mut Draft,
        usable: &[Monitor],
        table: f32,
        open_guide: &mut bool,
    ) -> bool {
        let grey = |text: &str| RichText::new(text).color(muted());

        // 1. 电脑与显示器卡片
        section_card(ui, t("电脑与显示器"), |ui| {
            self.table(ui, draft, usable, table);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new("＋").min_size(vec2(30.0, 26.0))).clicked() {
                    draft.values.add_side();
                }
                if ui.add_enabled(draft.values.sides().len() > 1, egui::Button::new("－").min_size(vec2(30.0, 26.0))).clicked() {
                    draft.shrink();
                }
                let hidden = self.scanned.len() - usable.len();
                let mon_note = if usable.is_empty() && cfg!(target_os = "macos") {
                    Some(t("要切换显示器接口，请先安装 m1ddc").to_string())
                } else if usable.is_empty() {
                    Some(t("没有可切换接口的显示器（可以打开它菜单里的 DDC/CI）").to_string())
                } else if hidden > 0 {
                    Some(tf("另有 {} 台显示器没有打开 DDC/CI", &[&hidden]))
                } else {
                    None
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(t("刷新显示器")).min_size(vec2(0.0, 26.0))).clicked() {
                        self.scan();
                    }
                    if let Some(note) = mon_note {
                        ui.add(egui::Label::new(grey(&note).size(11.5)).truncate());
                    }
                });
            });
        });

        ui.add_space(6.0);

        // 2. 局域网与远程卡片（局域网默认直连；支持云中继 + cloudflared 隧道跨公网）
        section_card(ui, t("局域网与远程"), |ui| {
            ui.horizontal(|ui| {
                ui.add_sized([68.0, 24.0], egui::Label::new(t("配对码")));
                let input_w = (ui.available_width() - 224.0).max(160.0);
                ui.add_sized([input_w, 26.0], egui::TextEdit::singleline(&mut draft.values.lan_code));
                if ui.add_enabled(!draft.values.lan_code.is_empty(), egui::Button::new(t("复制")).min_size(vec2(58.0, 26.0))).clicked() {
                    ui.copy_text(draft.values.lan_code.clone());
                    draft.hint = t("配对码已复制").into();
                }
                if ui.add(egui::Button::new(t("生成")).min_size(vec2(58.0, 26.0))).clicked() {
                    draft.values.lan_code = code::generate();
                }
                if ui.add_enabled(!draft.values.lan_code.is_empty(), egui::Button::new(t("断开配对")).min_size(vec2(72.0, 26.0))).clicked() {
                    draft.values.lan_code.clear();
                    draft.values.remote = false;
                    draft.values.hidden.clear();
                    draft.hint = t("已断开配对").into();
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut draft.values.remote, t("允许配对的电脑看到并操作本机"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(t("新手引导")).min_size(vec2(0.0, 26.0))).clicked() {
                        *open_guide = true;
                    }
                });
            });
            if draft.values.remote
                && let Some(missing) = desktop::missing_permission()
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(tf("要让别的电脑操作这台 Mac，请允许“{}”，再重新打开 ShibaFlip", &[&missing]))
                            .size(11.5)
                            .color(ALERT),
                    );
                    if ui.add(egui::Button::new(t("打开系统设置")).min_size(vec2(0.0, 24.0))).clicked() {
                        desktop::ask_permission();
                    }
                });
            }
            ui.separator();
            // 类 RustDesk 云中继（Cloudflare Workers）：填同一地址即可跨公网自动发现并连接，同局域网仍默认直连
            ui.horizontal(|ui| {
                ui.add_sized([68.0, 24.0], egui::Label::new(t("中继服务器")));
                let status_w = 56.0;
                let input_w = (ui.available_width() - 78.0 - status_w).max(160.0);
                ui.add_sized(
                    [input_w, 26.0],
                    egui::TextEdit::singleline(&mut draft.values.relay)
                        .hint_text("https://shibaflip-relay.xxx.workers.dev"),
                );
                if ui.add_enabled(!draft.values.relay.trim().is_empty(), egui::Button::new(t("测试")).min_size(vec2(56.0, 26.0))).clicked() {
                    draft.hint = t("正在测试中继…").into();
                    self.probe_relay(draft.values.relay.clone());
                }
                let (st_text, st_col) = match &self.relay_status {
                    relay::RelayStatus::Connected => (t("已连接"), Color32::from_rgb(0x22, 0xC5, 0x5E)),
                    relay::RelayStatus::Connecting => (t("连接中"), Color32::from_rgb(0xF5, 0x9E, 0x0B)),
                    relay::RelayStatus::Error(_) => (t("异常"), ALERT),
                    relay::RelayStatus::Off => ("", muted()),
                };
                if !st_text.is_empty() {
                    ui.label(RichText::new(st_text).size(11.5).color(st_col));
                }
            });
            // 内置 cloudflared 临时隧道：无需账号与中继，一键生成 https://xxx.trycloudflare.com
            ui.horizontal(|ui| {
                ui.checkbox(&mut draft.values.tunnel, t("自动开启 cloudflared 临时隧道"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &self.tunnel_state {
                        tunnel::TunnelState::Ready(url) => {
                            let url = url.clone();
                            if ui.add(egui::Button::new(t("停止隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                self.stop_tunnel();
                            }
                            if ui.add(egui::Button::new(t("复制")).min_size(vec2(52.0, 26.0))).clicked() {
                                ui.copy_text(url.clone());
                                draft.hint = t("隧道地址已复制").into();
                            }
                            ui.add(egui::Label::new(RichText::new(url).size(11.5).color(Color32::from_rgb(0x25, 0x63, 0xEB))).truncate());
                        }
                        tunnel::TunnelState::Starting => {
                            if ui.add(egui::Button::new(t("停止隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                self.stop_tunnel();
                            }
                            ui.label(grey(t("隧道启动中…")).size(11.5));
                        }
                        tunnel::TunnelState::Error(err) => {
                            let msg = err.clone();
                            if ui.add_enabled(self.host.is_some(), egui::Button::new(t("开启隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                self.start_tunnel();
                            }
                            ui.add(egui::Label::new(RichText::new(msg).size(11.0).color(ALERT)).truncate());
                        }
                        tunnel::TunnelState::Off => {
                            if tunnel::find_binary().is_some() {
                                if ui.add_enabled(self.host.is_some(), egui::Button::new(t("开启隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                    self.start_tunnel();
                                }
                            } else {
                                ui.label(grey(t("未检测到 cloudflared")).size(11.5));
                            }
                        }
                    }
                });
            });
        });

        ui.add_space(6.0);

        // 3. 偏好设置（外观、语言、更新与日志）
        section_card(ui, t("偏好设置"), |ui| {
            self.look_rows(ui);
        });

        // 底部保存栏
        ui.add_space(8.0);
        let mut keep = true;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = RichText::new(t("保存")).color(paper());
                if ui.add(egui::Button::new(text).fill(ink()).min_size(vec2(86.0, 30.0))).clicked() {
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
                    ui.add(egui::Label::new(grey(&draft.hint).size(12.0)).truncate());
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
                put(ui, place, &mut |ui| drop(ui.add(egui::Label::new(RichText::new(text).size(12.0).color(muted())).selectable(false).truncate())));
            };
            title(ui, cell(0.0, 0, 52.0), t("本机"));
            title(ui, cell(56.0, 0, 134.0), t("名称"));
            title(ui, cell(196.0, 0, 208.0), t("远程地址"));
            title(ui, cell(408.0, 0, 42.0), t("窗口"));
            let mut to_remove: Option<String> = None;
            for (n, side) in sides.iter().enumerate() {
                put(ui, cell(0.0, n + 1, 52.0), &mut |ui| drop(ui.radio_value(&mut draft.values.this_pc, side.clone(), side)));
                let name = draft.values.names.entry(side.clone()).or_default();
                let hint = tf("电脑 {}", &[side]);
                put(ui, cell(56.0, n + 1, 134.0), &mut |ui| {
                    drop(ui.add_sized([128.0, 24.0], egui::TextEdit::singleline(name).hint_text(&hint)));
                });
                if *side == draft.values.this_pc {
                    let local_hint = match &self.tunnel_state {
                        tunnel::TunnelState::Ready(url) => url.as_str(),
                        _ => t("本机"),
                    };
                    put(ui, cell(196.0, n + 1, 208.0), &mut |ui| {
                        ui.add(egui::Label::new(RichText::new(local_hint).size(11.5).color(muted())).truncate());
                    });
                } else {
                    let ep = draft.values.endpoints.entry(side.clone()).or_default();
                    let is_rdp = shibaflip::rdp::parse(ep).is_some();
                    let ep_hint = t("https://...、rdp://地址 或 IP:端口");
                    put(ui, cell(196.0, n + 1, 208.0), &mut |ui| {
                        drop(ui.add_sized([200.0, 24.0], egui::TextEdit::singleline(ep).hint_text(ep_hint)));
                    });
                    let mut win_mode = !draft.values.prefers_full(side, is_rdp);
                    put(ui, cell(414.0, n + 1, 32.0), &mut |ui| {
                        if ui.checkbox(&mut win_mode, "").on_hover_text(t("窗口模式")).changed() {
                            draft.values.set_windowed(side, win_mode);
                        }
                    });
                    put(ui, cell(450.0, n + 1, 30.0), &mut |ui| {
                        let btn = egui::Button::new(RichText::new("×").color(muted())).frame_when_inactive(false).min_size(vec2(24.0, 24.0));
                        if ui.add(btn).on_hover_text(t("删除")).clicked() {
                            to_remove = Some(side.clone());
                        }
                    });
                }
            }
            if let Some(gone) = to_remove {
                draft.values.remove_side(&gone);
            }
            let mut order: Vec<String> = usable.iter().map(|m| m.key.clone()).collect();
            let slot = |n: usize| vec2(FIXED + n as f32 * COLUMN, 0.0);
            for key in self.columns.top_last(&order) {
                let Some(monitor) = usable.iter().find(|m| m.key == key) else { continue };
                let n = order.iter().position(|k| *k == key).unwrap_or(0);
                let mut at = self.columns.step(ui.ctx(), &key, slot(n));
                at.y = 0.0;
                let held = self.columns.holds(&key);
                let whole = Rect::from_min_size(start + at, vec2(COLUMN - 6.0, HEAD + sides.len() as f32 * ROW));
                if held {
                    ui.painter().rect_filled(whole, 8.0, paper());
                    ui.painter().rect_stroke(whole, 8.0, (1.0, muted()), egui::StrokeKind::Inside);
                }
                let head = cell(at.x, 0, COLUMN - 6.0);
                let grip = ui.interact(head, ui.scope_id().with(("column", &key)), Sense::drag());
                let grip = grip.on_hover_cursor(egui::CursorIcon::Grab);
                title(ui, head.translate(vec2(6.0, 0.0)).with_max_x(head.max.x - 4.0), &tf("{} 接口", &[&monitor.name]));
                for (n, side) in sides.iter().enumerate() {
                    put(ui, cell(at.x + 2.0, n + 1, COLUMN - 10.0), &mut |ui| choose_input(ui, draft, monitor, side));
                }
                if self.columns.drag(&grip, &key, at, slot, &mut order) || held {
                    let missing: Vec<_> = self.settings.monitor_order.iter().filter(|k| !order.contains(k)).cloned().collect();
                    self.settings.monitor_order = order.iter().cloned().chain(missing).collect();
                    if !self.columns.holds(&key) {
                        self.save();
                    }
                }
            }
        });
    }

    /// 外观、语言、更新与日志。选了马上生效，不用按保存。
    fn look_rows(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_sized([38.0, 24.0], egui::Label::new(t("外观")));
            let themes = [(Theme::Auto, t("跟随系统")), (Theme::Light, t("浅色")), (Theme::Dark, t("深色"))];
            let mut theme = self.settings.theme;
            let now = themes.iter().find(|(value, _)| *value == theme).map_or("", |v| v.1);
            egui::ComboBox::from_id_salt("theme").selected_text(now).width(98.0).show_ui(ui, |ui| {
                for (value, text) in themes {
                    ui.selectable_value(&mut theme, value, text);
                }
            });
            if theme != self.settings.theme {
                self.settings.theme = theme;
                self.show_theme(ui.ctx());
                self.save();
            }
            ui.add_space(12.0);
            ui.add_sized([38.0, 24.0], egui::Label::new(t("语言")));
            let mut choice = self.settings.language.clone();
            let built_in = [("", t("跟随系统")), ("zh", "中文"), ("en", "English")];
            let now = built_in.iter().find(|(value, _)| *value == choice).map_or(choice.clone(), |v| v.1.to_string());
            egui::ComboBox::from_id_salt("language").selected_text(now).width(98.0).show_ui(ui, |ui| {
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(t("导入")).min_size(vec2(56.0, 26.0))).clicked() {
                    self.import_language();
                }
                if ui.add(egui::Button::new(t("导出")).min_size(vec2(56.0, 26.0))).clicked() {
                    self.export_language();
                }
            });
        });
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.settings.auto_update, t("自动检查更新")).changed() {
                self.save();
            }
            ui.add_space(6.0);
            if ui.add(egui::Button::new(t("检查更新")).min_size(vec2(0.0, 26.0))).clicked() {
                self.check_update(true);
            }
            if ui.add(egui::Button::new(t("日志")).min_size(vec2(56.0, 26.0))).clicked() {
                log::open();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(tf("版本 {}", &[&VERSION])).size(12.0).color(muted()));
            });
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
        // 如果某台显示器原本没配过切屏，而且用户只留了 Draft::fill 自动填的本机一项（没给别的电脑选接口），不保存它，
        // 避免只是打开设置保存了一下就意外触发 DDC/CI 切屏而阻断局域网远程
        let inputs = new
            .inputs
            .into_iter()
            .filter(|(key, sides)| {
                old.inputs.contains_key(key)
                    || sides.len() > 1
                    || sides.keys().any(|side| side != &new.this_pc)
            })
            .collect();
        (self.settings.this_pc, self.settings.count, self.settings.inputs) = (new.this_pc, new.count, inputs);
        (self.settings.lan_code, self.settings.remote) = (new.lan_code, new.remote);
        self.settings.hidden = new.hidden;
        self.settings.hidden.remove(&self.settings.this_pc);
        self.settings.windowed = new.windowed;
        self.settings.full_sides = new.full_sides;
        self.settings.relay = new.relay.trim().to_string();
        self.settings.tunnel = new.tunnel;
        self.settings.endpoints = new
            .endpoints
            .into_iter()
            .filter(|(s, _)| *s != self.settings.this_pc && !self.settings.hidden.contains(s))
            .map(|(s, v)| (s, v.trim().to_string()))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        for gone in self.settings.hidden.clone() {
            if self.view.as_ref().is_some_and(|v| v.side == gone) {
                self.close_view();
            }
            self.places.remove(&gone);
            self.relay_peers.remove(&gone);
            self.previews.drop_remote(&gone);
        }
        self.say(t("设置已保存"));
        self.save();
        let now = &self.settings;
        if (&old.lan_code, old.remote, &old.this_pc, &old.relay, old.tunnel)
            != (&now.lan_code, now.remote, &now.this_pc, &now.relay, now.tunnel)
        {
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
    egui::ComboBox::from_id_salt((&monitor.key, side)).selected_text(text).width(148.0).show_ui(ui, |ui| {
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
