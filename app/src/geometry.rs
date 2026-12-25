//! 位置和尺寸的换算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }
}

/// (x, y) 所在的显示器；都不在里面时取中心最近的一台。
pub fn containing(areas: &[Area], x: i32, y: i32) -> Option<Area> {
    let inside = |a: &&Area| (a.x..a.x + a.width).contains(&x) && (a.y..a.y + a.height).contains(&y);
    let distance = |a: &&Area| {
        let (dx, dy) = ((a.x + a.width / 2 - x) as i64, (a.y + a.height / 2 - y) as i64);
        dx * dx + dy * dy
    };
    areas.iter().find(inside).or_else(|| areas.iter().min_by_key(distance)).copied()
}

/// 左上角换成 0 到 1 的比例：0 贴左（上）边，1 贴右（下）边。
pub fn to_ratio(area: Area, size: (i32, i32), x: i32, y: i32) -> (f64, f64) {
    let one = |start: i32, length: i32, bar: i32, at: i32| {
        ((at - start) as f64 / (length - bar).max(1) as f64).clamp(0.0, 1.0)
    };
    (one(area.x, area.width, size.0, x), one(area.y, area.height, size.1, y))
}

pub fn from_ratio(area: Area, size: (i32, i32), x: f64, y: f64) -> (i32, i32) {
    let one = |start: i32, length: i32, bar: i32, at: f64| start + (at * (length - bar).max(0) as f64).round() as i32;
    (one(area.x, area.width, size.0, x), one(area.y, area.height, size.1, y))
}

/// 等比例缩小到 limit 以内，不放大。
pub fn fit(size: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    let scale = (limit.0 as f64 / size.0 as f64).min(limit.1 as f64 / size.1 as f64).min(1.0);
    (((size.0 as f64 * scale).round() as u32).max(1), ((size.1 as f64 * scale).round() as u32).max(1))
}

/// 向对方要多大的画面。height 为 0 时跟着窗口走。
pub fn wanted(window: (u32, u32), height: u32) -> (u32, u32) {
    if height == 0 { window } else { ((height * 16).div_ceil(9), height) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_place_on_different_screens() {
        let (big, small, bar) = (Area::new(1920, 0, 3840, 2160), Area::new(0, 0, 1920, 1080), (400, 60));
        for (at, expected) in [((1920, 0), (0, 0)), ((1920 + 3440, 2100), (1520, 1020))] {
            let ratio = to_ratio(big, bar, at.0, at.1);
            assert_eq!(from_ratio(small, bar, ratio.0, ratio.1), expected);
        }
        assert_eq!(to_ratio(small, bar, -50, 5000), (0.0, 1.0));
        assert_eq!(containing(&[small, big], 2000, 10), Some(big));
        assert_eq!(containing(&[small, big], 9000, 10), Some(big));
        assert_eq!(containing(&[], 0, 0), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(fit((3840, 2160), (1920, 1200)), (1920, 1080));
        assert_eq!(fit((800, 600), (1920, 1080)), (800, 600));
        assert_eq!((wanted((1000, 700), 0), wanted((1000, 700), 1080)), ((1000, 700), (1920, 1080)));
    }
}
