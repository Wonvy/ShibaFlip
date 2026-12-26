//! 拖动排序：拖着的跟着鼠标走，其他的滑开让位，松手后滑到新位置。
use super::*;
use eframe::egui::{Response, Vec2};
use std::collections::HashMap;

/// 平滑地靠近目标，先快后慢。到了就不再重画。
pub fn glide(ctx: &Context, at: &mut Vec2, target: Vec2) {
    let left = target - *at;
    if left.length() < 0.3 {
        *at = target;
        return;
    }
    let time = ctx.input(|i| i.stable_dt).min(0.03);
    *at += left * (1.0 - (-time * 18.0).exp());
    ctx.request_repaint();
}

#[derive(Default)]
pub struct Sort {
    /// 正在拖的是哪一个，以及鼠标抓在它的什么位置。
    held: Option<(String, Vec2)>,
    at: HashMap<String, Vec2>,
}

impl Sort {
    pub fn holds(&self, key: &str) -> bool {
        self.held.as_ref().is_some_and(|(held, _)| held == key)
    }

    /// 拖着的最后画，才会在最上面。
    pub fn top_last(&self, keys: &[String]) -> Vec<String> {
        let mut keys = keys.to_vec();
        keys.sort_by_key(|k| self.holds(k));
        keys
    }

    /// 这一项现在该画在哪里，slot 是它最终的位置。
    pub fn step(&mut self, ctx: &Context, key: &str, slot: Vec2) -> Vec2 {
        let held = self.holds(key);
        let at = self.at.entry(key.to_string()).or_insert(slot);
        if !held {
            glide(ctx, at, slot);
        }
        *at
    }

    /// 处理拖动，随时更新 order。松手时返回 true。at 是这一项画的位置。
    pub fn drag(&mut self, response: &Response, key: &str, at: Vec2, slot: impl Fn(usize) -> Vec2, order: &mut Vec<String>) -> bool {
        let pointer = response.interact_pointer_pos().map(|p| p.to_vec2());
        if let (true, Some(pointer)) = (response.drag_started(), pointer) {
            self.held = Some((key.to_string(), pointer - at));
        }
        if !self.holds(key) {
            return false;
        }
        let grip = self.held.as_ref().map_or(Vec2::ZERO, |h| h.1);
        if let Some(pointer) = pointer {
            self.at.insert(key.to_string(), pointer - grip);
        }
        let now = self.at[key];
        let near = (0..order.len()).min_by(|a, b| (slot(*a) - now).length().total_cmp(&(slot(*b) - now).length()));
        if let (Some(from), Some(to)) = (order.iter().position(|k| k == key), near) {
            let item = order.remove(from);
            order.insert(to, item);
        }
        let done = !response.dragged();
        if done {
            self.held = None;
            response.ctx.request_repaint();
        }
        done
    }
}
