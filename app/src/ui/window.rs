//! 主窗口：每台电脑一张卡片。
use super::*;
use eframe::egui::{Align2, Rect, Sense, ViewportCommand};

const GAP: f32 = 12.0;
const MARGIN: f32 = 24.0;

fn id() -> ViewportId {
    ViewportId::from_hash_of("main")
}

impl App {
    pub fn show_main(&mut self, ctx: &Context) {
        self.main_open = true;
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(id(), ViewportCommand::Focus);
    }

    pub fn main_window(&mut self, ctx: &Context) {
        if !self.main_open {
            return;
        }
        // 每行最多四张卡片；超过三行时可以滚动
        let columns = self.settings.count.min(4);
        let rows = self.settings.count.div_ceil(columns);
        let card = vec2([180.0, 150.0, 130.0][columns - 2], if rows == 1 { 130.0 } else { 116.0 });
        let height = rows.min(3) as f32 * (card.y + GAP) - GAP;
        let width = columns as f32 * (card.x + GAP) - GAP + 2.0 * MARGIN;
        let builder = egui::ViewportBuilder::default()
            .with_title("ShibaFlip")
            .with_icon(ICON.clone())
            .with_inner_size(vec2(width, height + 104.0))
            .with_resizable(false)
            .with_maximize_button(false);
        ctx.show_viewport_immediate(id(), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            ui.painter().rect_filled(ui.max_rect(), 0.0, PAPER);
            for number in 0..self.settings.count.min(9) {
                let key = egui::Key::from_name(&(number + 1).to_string());
                if key.is_some_and(|key| ctx.input(|i| i.key_pressed(key))) {
                    self.go(&side_id(number), &ctx);
                }
            }
            egui::Frame::new().inner_margin(egui::Margin { left: 24, right: 24, top: 10, bottom: 0 }).show(ui, |ui| {
                let header = vec2(ui.available_width(), 32.0);
                ui.allocate_ui_with_layout(header, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let link = |ui: &mut Ui, text: &str| {
                        let text = egui::RichText::new(text).color(MUTED);
                        ui.add(egui::Button::new(text).frame_when_inactive(false)).clicked()
                    };
                    if link(ui, "设置") {
                        self.open_setup(&ctx);
                    }
                    if link(ui, "悬浮条") {
                        self.show_bar(!self.settings.bar_shown);
                    }
                });
                egui::ScrollArea::vertical().max_height(height).auto_shrink(false).show(ui, |ui| self.cards(ui, columns, card));
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(&self.status).color(MUTED).size(12.0));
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
    }

    fn cards(&mut self, ui: &mut Ui, columns: usize, card: egui::Vec2) {
        let sides = self.settings.sides();
        let rows = sides.len().div_ceil(columns);
        let whole = vec2(ui.available_width(), rows as f32 * (card.y + GAP) - GAP);
        let start = ui.allocate_exact_size(whole, Sense::hover()).0.min;
        for (n, side) in sides.iter().enumerate() {
            let at = vec2((n % columns) as f32 * (card.x + GAP), (n / columns) as f32 * (card.y + GAP));
            let place = Rect::from_min_size(start + at, card);
            let response = ui.interact(place, ui.scope_id().with(side), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let active = *side == self.settings.this_pc;
            let fill = if active { INK } else { SOFT };
            ui.painter().rect_filled(place, 18.0, if response.hovered() && !active { Color32::from_gray(0xEA) } else { fill });
            let (big, small) = if active { (PAPER, PAPER) } else { (INK, MUTED) };
            let middle = |down: f32| place.min + vec2(card.x / 2.0, card.y * down);
            ui.painter().text(middle(0.4), Align2::CENTER_CENTER, side, FontId::proportional(34.0), big);
            let name = ui.painter().layout(self.settings.name(side), FontId::proportional(13.0), small, card.x - 16.0);
            ui.painter().galley(middle(0.73) - name.size() / 2.0, name, small);
            if response.clicked() {
                self.go(side, ui.ctx());
            }
        }
    }
}
