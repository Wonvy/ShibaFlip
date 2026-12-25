//! ShibaFlip：在局域网里快速切换和操作多台电脑。
pub mod code;
pub mod control;
pub mod desktop;
pub mod device;
pub mod geometry;
pub mod host;
pub mod keyboard;
pub mod lan;
pub mod link;
pub mod monitors;
pub mod picture;
pub mod settings;
pub mod switcher;
pub mod viewer;

/// 后台线程告诉界面的事情。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Peers(usize),
    /// 别的电脑：代号 -> 地址。端口 0 表示它不允许远程。
    Sides(std::collections::BTreeMap<String, std::net::SocketAddr>),
    LanFlip(String),
    Place([f64; 3]),
    /// 正在操作本机的人数、所有在看的人数。
    Viewers(usize, usize),
    Shortcut(Shortcut),
    Flip(String),
    Show,
    Box(device::BoxEvent),
    Monitors(Result<Vec<monitors::Monitor>, String>),
    Done(String),
    Say(String),
    /// 画面有更新，重画即可。
    Redraw,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shortcut {
    /// 0 显示或隐藏悬浮条，1 到 9 切换电脑。
    Number(u8),
    Full,
}

/// 可以从任何线程发事件，并顺便唤醒界面。
pub type Notify = std::sync::Arc<dyn Fn(Event) + Send + Sync>;
