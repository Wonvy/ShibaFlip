//! ShibaFlip：在局域网里快速切换和操作多台电脑。
pub mod audio;
pub mod autostart;
pub mod clipboard;
pub mod code;
pub mod control;
pub mod desktop;
pub mod device;
pub mod display;
pub mod geometry;
pub mod host;
pub mod keyboard;
pub mod lan;
pub mod lang;
pub mod link;
pub mod log;
pub mod monitors;
pub mod pair;
pub mod picture;
pub mod rdp;
pub mod relay;
pub mod settings;
pub mod switcher;
pub mod tray;
pub mod tunnel;
pub mod update;
pub mod update_ad;
pub mod viewer;
pub mod ws;

/// 后台线程告诉界面的事情。
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Peers(usize),
    /// 别的电脑：代号 -> 地址和名字。
    Sides(std::collections::BTreeMap<String, lan::Peer>),
    /// 中继服务器上的在线电脑：代号 -> 名称和是否允许远程。
    RelayPeers(std::collections::BTreeMap<String, relay::RelayPeer>),
    /// 中继服务器连接状态。
    RelayStatus(relay::RelayStatus),
    /// 设置里手动测试中继服务器的结果。
    RelayProbe(Result<(), String>),
    /// 本机 cloudflared 隧道状态。
    Tunnel(tunnel::TunnelState),
    /// 有另一台电脑和本机用了同一个代号，该本机换一个。
    Clash,
    /// 有电脑的时钟和本机差得太多，消息不能采用。
    WrongClock,
    Paired(Result<pair::Outcome, String>),
    LanFlip(String),
    Place([f64; 3]),
    /// 正在操作本机的人数、所有在看的人数。
    Viewers(usize, usize),
    /// 有配对电脑开始远程操作本机（带对方 IP 或代号，用于自动断开反向远程窗口，防止无限嵌套）。
    Operating(Option<std::net::IpAddr>, Option<String>),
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
    /// 更新弹窗 16:9 广告图下载结果。
    AdBanner(Result<Vec<u8>, String>),
    /// 导入了一种语言。
    Language(Result<String, String>),
    /// 画面有更新，重画即可。
    Redraw,
    /// 远程窗口或悬浮条上的短暂提示（如文件同步进度）。
    Toast(String),
    /// 系统托盘菜单点击或左键唤起动作。
    Tray(tray::TrayAction),
    /// RDP 节点后台 TCP 在线探测结果（代号 -> 是否可达）。
    RdpStatus(std::collections::BTreeMap<String, bool>),
    /// 文件拖拽/剪贴板传输实时进度。
    Transfer(clipboard::TransferProgress),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shortcut {
    /// 0 显示或隐藏悬浮条，1 到 9 切换电脑。
    Number(u8),
    Full,
    /// Ctrl+Alt+← / → 切换对方屏幕（或把单屏远程窗口移到本机另一块屏幕）。
    NextScreen,
}

/// 可以从任何线程发事件，并顺便唤醒界面。
pub type Notify = std::sync::Arc<dyn Fn(Event) + Send + Sync>;
