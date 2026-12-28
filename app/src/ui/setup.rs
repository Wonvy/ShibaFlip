//! 设置窗口：极简分段标签式布局（电脑 / 连接 / 通用），清爽留白、单屏聚焦。
use super::*;
use eframe::egui::{Rect, RichText, Sense, ViewportCommand};
use shibaflip::monitors::{COMMON, input_name};
use shibaflip::settings::{ShortcutMod, arrange};
use shibaflip::update::VERSION;
use std::collections::BTreeSet;

const KEEP: &str = "不切换";
const HEAD: f32 = 24.0;
const ROW: f32 = 34.0;
/// 本机、名称、远程地址、窗口与行尾删除五列总宽（无 DDC/CI 显示器时刚好一屏无横向滚动条）。
const FIXED: f32 = 468.0;
const COLUMN: f32 = 160.0;

fn id() -> ViewportId {
    ViewportId::from_hash_of("setup")
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Devices,
    Connection,
    General,
}

/// 还没有保存的内容。
pub struct Draft {
    values: Settings,
    pub hint: String,
    error: bool,
    tab: Tab,
}

impl Draft {
    pub fn set_note(&mut self, text: String) {
        self.hint = text;
        self.error = false;
    }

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

/// 极简轻质分组容器：微弱圆角与细描边，内部控件用干净底色自然融入。
fn group(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(soft())
        .stroke((1.0, shade(0xEA, 0x2E)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let ctrl_bg = shade(0xFF, 0x1E);
            let ctrl_hover = shade(0xF0, 0x30);
            let ctrl_active = shade(0xE4, 0x3C);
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

fn hairline(ui: &mut Ui) {
    let rect = ui.allocate_space(vec2(ui.available_width(), 9.0)).1;
    let y = rect.center().y;
    ui.painter().line_segment([egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y)], (1.0, shade(0xE8, 0x30)));
}

impl App {
    pub fn open_setup(&mut self, ctx: &Context) {
        self.refresh_displays();
        if self.draft.is_none() {
            let mut draft = Draft { values: self.settings.clone(), hint: String::new(), error: false, tab: Tab::Devices };
            draft.fill(&self.scanned);
            self.draft = Some(draft);
        }
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    pub fn setup_window(&mut self, ctx: &Context) {
        let Some(mut draft) = self.draft.take() else { return };
        let usable: Vec<Monitor> = self.scanned.iter().filter(|m| m.current.is_some()).cloned().collect();
        let usable = arrange(usable, &self.settings.monitor_order, |m| &m.key);
        let rows = draft.values.sides().len().clamp(1, 6);
        let table = rows as f32 * ROW + HEAD;
        let width = (FIXED + usable.len() as f32 * COLUMN + 68.0).clamp(540.0, 980.0);
        let height = (232.0 + table).clamp(496.0, 580.0);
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
            egui::Frame::new().inner_margin(egui::Margin::symmetric(20, 16)).show(ui, |ui| {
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
        // 顶部极简分段导航 + 版本号
        ui.horizontal(|ui| {
            egui::Frame::new().fill(soft()).corner_radius(8.0).inner_margin(3).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                let tabs = [(Tab::Devices, t("电脑")), (Tab::Connection, t("连接")), (Tab::General, t("通用"))];
                for (tab, label) in tabs {
                    let active = draft.tab == tab;
                    let bg = if active { paper() } else { Color32::TRANSPARENT };
                    let stroke = if active { (1.0, shade(0xE2, 0x38)) } else { (0.0, Color32::TRANSPARENT) };
                    let col = if active { ink() } else { muted() };
                    let btn = egui::Button::new(RichText::new(label).size(12.5).color(col))
                        .fill(bg)
                        .stroke(stroke)
                        .corner_radius(6.0)
                        .min_size(vec2(66.0, 26.0));
                    if ui.add(btn).clicked() {
                        draft.tab = tab;
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(tf("版本 {}", &[&VERSION])).size(11.5).color(muted()));
            });
        });

        ui.add_space(6.0);

        // 主内容区（占满底部按钮栏上方空间，切页高度稳定不抖动）
        let footer_h = 46.0;
        let body_h = (ui.available_height() - footer_h).max(160.0);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), body_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| match draft.tab {
                Tab::Devices => self.devices_tab(ui, draft, usable, table),
                Tab::Connection => self.connection_tab(ui, draft, open_guide),
                Tab::General => self.general_tab(ui),
            },
        );

        // 底部极简操作栏
        hairline(ui);
        let mut keep = true;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save_btn = egui::Button::new(RichText::new(t("保存")).color(paper()))
                    .fill(ink())
                    .corner_radius(6.0)
                    .min_size(vec2(76.0, 28.0));
                if ui.add(save_btn).clicked() {
                    draft.values.lan_code = code::tidy(&draft.values.lan_code);
                    match draft.problem() {
                        Some(problem) => {
                            draft.hint = problem.into();
                            draft.error = true;
                            draft.tab = Tab::Connection;
                        }
                        None => {
                            self.apply(draft);
                            keep = false;
                        }
                    }
                }
                let cancel_btn = egui::Button::new(RichText::new(t("取消")).color(muted()))
                    .frame_when_inactive(false)
                    .min_size(vec2(58.0, 28.0));
                if ui.add(cancel_btn).clicked() {
                    keep = false;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if !draft.hint.is_empty() {
                        let col = if draft.error { ALERT } else { muted() };
                        ui.add(egui::Label::new(RichText::new(&draft.hint).size(12.0).color(col)).truncate());
                    }
                });
            });
        });
        keep
    }

    /// 标签 1：电脑列表与可选 DDC/CI 显示器接口。
    fn devices_tab(&mut self, ui: &mut Ui, draft: &mut Draft, usable: &[Monitor], table: f32) {
        group(ui, |ui| {
            self.table(ui, draft, usable, table);
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.add(egui::Button::new(format!("+ {}", t("添加"))).min_size(vec2(0.0, 26.0))).clicked() {
                draft.values.add_side();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hidden = self.scanned.len() - usable.len();
                let tip = if usable.is_empty() && cfg!(target_os = "macos") {
                    Some(t("要切换显示器接口，请先安装 m1ddc").to_string())
                } else if usable.is_empty() {
                    Some(t("没有可切换接口的显示器（可以打开它菜单里的 DDC/CI）").to_string())
                } else if hidden > 0 {
                    Some(tf("另有 {} 台显示器没有打开 DDC/CI", &[&hidden]))
                } else {
                    None
                };
                let refresh = ui.add(
                    egui::Button::new(RichText::new(t("刷新显示器")).size(12.0).color(muted()))
                        .frame_when_inactive(false)
                        .min_size(vec2(0.0, 26.0)),
                );
                if refresh.clicked() {
                    self.scan();
                }
                if let Some(tip) = tip {
                    refresh.on_hover_text(tip);
                }
            });
        });
    }

    /// 标签 2：局域网配对与公网远程（云中继 / cloudflared 隧道）。
    fn connection_tab(&mut self, ui: &mut Ui, draft: &mut Draft, open_guide: &mut bool) {
        ui.label(RichText::new(t("局域网")).size(11.5).color(muted()));
        group(ui, |ui| {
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
                ui.add_space(2.0);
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
            hairline(ui);
            ui.horizontal(|ui| {
                ui.add_sized([52.0, 24.0], egui::Label::new(RichText::new(t("配对码")).color(muted())));
                let has_code = !draft.values.lan_code.is_empty();
                let extra = if has_code { 196.0 } else { 126.0 };
                let input_w = (ui.available_width() - extra).max(120.0);
                ui.add_sized([input_w, 26.0], egui::TextEdit::singleline(&mut draft.values.lan_code));
                if ui.add_enabled(has_code, egui::Button::new(t("复制")).min_size(vec2(52.0, 26.0))).clicked() {
                    ui.copy_text(draft.values.lan_code.clone());
                    (draft.hint, draft.error) = (t("配对码已复制").into(), false);
                }
                if ui.add(egui::Button::new(t("生成")).min_size(vec2(52.0, 26.0))).clicked() {
                    draft.values.lan_code = code::generate();
                    draft.error = false;
                }
                if has_code {
                    let unpair = egui::Button::new(RichText::new(t("断开配对")).size(12.0).color(ALERT))
                        .frame_when_inactive(false)
                        .min_size(vec2(62.0, 26.0));
                    if ui.add(unpair).clicked() {
                        draft.values.lan_code.clear();
                        draft.values.remote = false;
                        draft.values.hidden.clear();
                        (draft.hint, draft.error) = (t("已断开配对").into(), false);
                    }
                }
            });
        });

        ui.add_space(6.0);
        ui.label(RichText::new(t("公网远程")).size(11.5).color(muted()));
        group(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_sized([52.0, 24.0], egui::Label::new(RichText::new(t("中继")).color(muted())));
                let (st_text, st_col) = match &self.relay_status {
                    relay::RelayStatus::Connected => (t("已连接"), Color32::from_rgb(0x22, 0xC5, 0x5E)),
                    relay::RelayStatus::Connecting => (t("连接中"), Color32::from_rgb(0xF5, 0x9E, 0x0B)),
                    relay::RelayStatus::Error(_) => (t("异常"), ALERT),
                    relay::RelayStatus::Off => ("", muted()),
                };
                let reserve = if st_text.is_empty() { 70.0 } else { 126.0 };
                let input_w = (ui.available_width() - reserve).max(140.0);
                ui.add_sized(
                    [input_w, 26.0],
                    egui::TextEdit::singleline(&mut draft.values.relay).hint_text("https://...workers.dev"),
                );
                if ui.add_enabled(!draft.values.relay.trim().is_empty(), egui::Button::new(t("测试")).min_size(vec2(52.0, 26.0))).clicked() {
                    (draft.hint, draft.error) = (t("正在测试中继…").into(), false);
                    self.probe_relay(draft.values.relay.clone());
                }
                if !st_text.is_empty() {
                    ui.label(RichText::new(st_text).size(11.5).color(st_col));
                }
            });
            hairline(ui);
            ui.horizontal(|ui| {
                ui.checkbox(&mut draft.values.tunnel, t("cloudflared 隧道"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &self.tunnel_state {
                        tunnel::TunnelState::Ready(url) => {
                            let url = url.clone();
                            if ui.add(egui::Button::new(t("停止隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                self.stop_tunnel();
                            }
                            if ui.add(egui::Button::new(t("复制")).min_size(vec2(48.0, 26.0))).clicked() {
                                ui.copy_text(url.clone());
                                (draft.hint, draft.error) = (t("隧道地址已复制").into(), false);
                            }
                            ui.add(egui::Label::new(RichText::new(url).size(11.5).color(Color32::from_rgb(0x25, 0x63, 0xEB))).truncate());
                        }
                        tunnel::TunnelState::Starting => {
                            if ui.add(egui::Button::new(t("停止隧道")).min_size(vec2(0.0, 26.0))).clicked() {
                                self.stop_tunnel();
                            }
                            ui.label(RichText::new(t("隧道启动中…")).size(11.5).color(muted()));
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
                                ui.label(RichText::new(t("未检测到 cloudflared")).size(11.5).color(muted()));
                            }
                        }
                    }
                });
            });
        });
    }

    /// 标签 3：通用偏好（外观、语言、更新与日志；选了马上生效）。
    fn general_tab(&mut self, ui: &mut Ui) {
        group(ui, |ui| {
            // 外观：极简三段切换
            ui.horizontal(|ui| {
                ui.label(t("外观"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let themes = [(Theme::Dark, t("深色")), (Theme::Light, t("浅色")), (Theme::Auto, t("跟随系统"))];
                    let mut theme = self.settings.theme;
                    for (value, label) in themes {
                        let active = theme == value;
                        let btn = egui::Button::new(RichText::new(label).size(12.0).color(if active { paper() } else { ink() }))
                            .fill(if active { ink() } else { paper() })
                            .corner_radius(6.0)
                            .min_size(vec2(0.0, 26.0));
                        if ui.add(btn).clicked() {
                            theme = value;
                        }
                    }
                    if theme != self.settings.theme {
                        self.settings.theme = theme;
                        self.show_theme(ui.ctx());
                        self.save();
                    }
                });
            });
            hairline(ui);
            // 语言
            ui.horizontal(|ui| {
                ui.label(t("语言"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("导入")).size(12.0).color(muted())).frame_when_inactive(false).min_size(vec2(44.0, 26.0))).clicked() {
                        self.import_language();
                    }
                    if ui.add(egui::Button::new(RichText::new(t("导出")).size(12.0).color(muted())).frame_when_inactive(false).min_size(vec2(44.0, 26.0))).clicked() {
                        self.export_language();
                    }
                    let mut choice = self.settings.language.clone();
                    let built_in = [("", t("跟随系统")), ("zh", "中文"), ("en", "English")];
                    let now = built_in.iter().find(|(value, _)| *value == choice).map_or(choice.clone(), |v| v.1.to_string());
                    egui::ComboBox::from_id_salt("language").selected_text(now).width(106.0).show_ui(ui, |ui| {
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
                });
            });
            hairline(ui);
            // 本机显示器分辨率快速切换（支持完整硬件分辨率列表与多屏选择）
            if !self.displays.is_empty() {
                let mut switch_to: Option<(String, u32, u32)> = None;
                let count = self.displays.len();
                let pick = self.display_pick.min(count - 1);
                let disp = self.displays[pick].clone();
                ui.horizontal(|ui| {
                    ui.label(t("显示器分辨率"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut selected = (disp.current.width, disp.current.height);
                        egui::ComboBox::from_id_salt("display_mode")
                            .selected_text(disp.current.detail())
                            .width(156.0)
                            .show_ui(ui, |ui| {
                                for m in &disp.modes {
                                    ui.selectable_value(&mut selected, (m.width, m.height), m.detail());
                                }
                            });
                        if selected != (disp.current.width, disp.current.height) {
                            switch_to = Some((disp.id.clone(), selected.0, selected.1));
                        }
                        if count > 1 {
                            let mut idx = pick;
                            egui::ComboBox::from_id_salt("display_pick")
                                .selected_text(&disp.label)
                                .width(92.0)
                                .show_ui(ui, |ui| {
                                    for (i, d) in self.displays.iter().enumerate() {
                                        ui.selectable_value(&mut idx, i, &d.label);
                                    }
                                });
                            self.display_pick = idx;
                        }
                    });
                });
                if let Some((id, w, h)) = switch_to {
                    let ctx = ui.ctx().clone();
                    self.switch_display_mode(&id, w, h, &ctx);
                }
                hairline(ui);
            }
            // 快捷键前缀修饰键
            ui.horizontal(|ui| {
                ui.label(t("快捷键"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut chosen = self.settings.shortcut_mod;
                    egui::ComboBox::from_id_salt("shortcut_mod")
                        .selected_text(chosen.display_name())
                        .width(126.0)
                        .show_ui(ui, |ui| {
                            for m in ShortcutMod::ALL {
                                ui.selectable_value(&mut chosen, m, m.display_name());
                            }
                        });
                    if chosen != self.settings.shortcut_mod {
                        self.set_shortcut_mod(chosen);
                    }
                });
            });
            hairline(ui);
            // 悬浮条自动隐藏与开机自启
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.settings.bar_autohide, t("悬浮条自动隐藏")).changed() {
                    self.save();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut auto_start = self.autostart;
                    if ui.checkbox(&mut auto_start, t("开机自启动")).changed() {
                        match shibaflip::autostart::set_enabled(auto_start) {
                            Ok(()) => self.autostart = auto_start,
                            Err(err) => self.say(tf("设置保存失败：{}", &[&err])),
                        }
                    }
                });
            });
            hairline(ui);
            // 更新
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.settings.auto_update, t("自动检查更新")).changed() {
                    self.save();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(t("检查更新")).min_size(vec2(0.0, 26.0))).clicked() {
                        self.check_update(true);
                    }
                });
            });
            hairline(ui);
            // 日志
            ui.horizontal(|ui| {
                ui.label(t("日志"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new(t("打开日志")).min_size(vec2(0.0, 26.0))).clicked() {
                        log::open();
                    }
                });
            });
        });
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
                put(ui, place, &mut |ui| {
                    drop(ui.add(egui::Label::new(RichText::new(text).size(11.5).color(muted())).selectable(false).truncate()));
                });
            };
            title(ui, cell(0.0, 0, 48.0), t("本机"));
            title(ui, cell(52.0, 0, 122.0), t("名称"));
            title(ui, cell(180.0, 0, 214.0), t("远程地址"));
            title(ui, cell(398.0, 0, 38.0), t("窗口"));
            // 表头下方极细分隔线
            let header_y = start.y + HEAD;
            ui.painter().line_segment(
                [egui::pos2(start.x, header_y), egui::pos2(start.x + whole.x, header_y)],
                (1.0, shade(0xE8, 0x30)),
            );
            let mut to_remove: Option<String> = None;
            for (n, side) in sides.iter().enumerate() {
                if n > 0 {
                    let row_y = start.y + HEAD + n as f32 * ROW;
                    ui.painter().line_segment(
                        [egui::pos2(start.x, row_y), egui::pos2(start.x + whole.x, row_y)],
                        (1.0, shade(0xEE, 0x2A)),
                    );
                }
                put(ui, cell(0.0, n + 1, 48.0), &mut |ui| drop(ui.radio_value(&mut draft.values.this_pc, side.clone(), side)));
                let name = draft.values.names.entry(side.clone()).or_default();
                let hint = tf("电脑 {}", &[side]);
                put(ui, cell(52.0, n + 1, 122.0), &mut |ui| {
                    drop(ui.add_sized([116.0, 24.0], egui::TextEdit::singleline(name).hint_text(&hint)));
                });
                if *side == draft.values.this_pc {
                    let local_hint = match &self.tunnel_state {
                        tunnel::TunnelState::Ready(url) => url.as_str(),
                        _ => t("本机"),
                    };
                    put(ui, cell(180.0, n + 1, 214.0), &mut |ui| {
                        ui.add(egui::Label::new(RichText::new(local_hint).size(11.5).color(muted())).truncate());
                    });
                } else {
                    let ep = draft.values.endpoints.entry(side.clone()).or_default();
                    let is_rdp = shibaflip::rdp::parse(ep).is_some();
                    put(ui, cell(180.0, n + 1, 214.0), &mut |ui| {
                        drop(ui.add_sized([206.0, 24.0], egui::TextEdit::singleline(ep).hint_text("https://... / rdp://...")));
                    });
                    let mut win_mode = !draft.values.prefers_full(side, is_rdp);
                    put(ui, cell(404.0, n + 1, 30.0), &mut |ui| {
                        if ui.checkbox(&mut win_mode, "").on_hover_text(t("窗口模式")).changed() {
                            draft.values.set_windowed(side, win_mode);
                        }
                    });
                    put(ui, cell(438.0, n + 1, 28.0), &mut |ui| {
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
    egui::ComboBox::from_id_salt((&monitor.key, side)).selected_text(text).width(142.0).show_ui(ui, |ui| {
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
