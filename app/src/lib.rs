//! ShibaFlip：在局域网里快速切换和操作多台电脑。
pub mod code;
pub mod control;
pub mod desktop;
pub mod device;
pub mod geometry;
pub mod host;
pub mod keyboard;
pub mod lan;
pub mod lang;
pub mod link;
pub mod monitors;
pub mod pair;
pub mod picture;
pub mod settings;
pub mod switcher;
pub mod update;
pub mod viewer;

/// 后台线程告诉界面的事情。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Peers(usize),
    /// 别的电脑：代号 -> 地址和名字。
    Sides(std::collections::BTreeMap<String, lan::Peer>),
    /// 有另一台电脑和本机用了同一个代号，该本机换一个。
    Clash,
    /// 有电脑的时钟和本机差得太多，消息不能采用。
    WrongClock,
    Paired(Result<pair::Outcome, String>),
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
    /// 设置窗口里点出来的结果，也要显示在那里。
    Note(String),
    /// 到时间了，该看看有没有新版本。
    UpdateDue,
    /// 检查的结果，以及是不是用户自己点的。
    Update(Result<Option<update::Release>, String>, bool),
    Progress(f32),
    /// 更新好了，重新打开这个程序。
    Installed(Result<std::path::PathBuf, String>),
    /// 导入了一种语言。
    Language(Result<String, String>),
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
