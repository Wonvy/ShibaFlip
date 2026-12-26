//! 截屏和模拟键鼠。各系统的做法放在各自的文件里。
use crate::geometry::Area;
use crate::picture::Image;

#[cfg(test)]
pub mod fake;
#[cfg(any(target_os = "linux", test))]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod windows;

pub trait Desktop: Send + Sync {
    fn screens(&self) -> Vec<Area>;
    /// 在哪个线程创建，就只在哪个线程用。fast 是远程操作用的，否则是小画面。
    fn grabber(&self, fast: bool) -> Box<dyn Grabber>;
    fn injector(&self) -> Box<dyn Injector>;
}

pub trait Grabber {
    /// 画面没有变化时可以返回 Ok(None)，除非 must 为真。锁屏等情况返回错误。
    fn grab(&mut self, area: Area, must: bool) -> Result<Option<Image>, String>;
}

/// 键码统一用 Windows 的。
pub trait Injector: Send {
    fn move_to(&mut self, x: i32, y: i32);
    /// 1 左键，2 中键，3 右键，4 和 5 是侧键。
    fn button(&mut self, number: u8, down: bool);
    /// 一格是 120。
    fn wheel(&mut self, dx: i32, dy: i32);
    fn key(&mut self, code: u8, down: bool);
    fn release_all(&mut self);
}

/// 这台电脑能不能被远程；还不支持的系统返回 None。
pub fn current() -> Option<std::sync::Arc<dyn Desktop>> {
    #[cfg(windows)]
    return Some(std::sync::Arc::new(windows::WindowsDesktop));
    #[cfg(target_os = "macos")]
    return Some(std::sync::Arc::new(mac::MacDesktop));
    #[cfg(target_os = "linux")]
    return linux::LinuxDesktop::available().then(|| std::sync::Arc::new(linux::LinuxDesktop) as std::sync::Arc<dyn Desktop>);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    None
}

/// 还缺什么系统权限，别人才能操作这台电脑。只有 Mac 需要。
pub fn missing_permission() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    return mac::missing_permission();
    #[cfg(not(target_os = "macos"))]
    None
}

/// 请系统询问用户，并打开设置里对应的页面。
pub fn ask_permission() {
    #[cfg(target_os = "macos")]
    mac::ask_permission();
}

/// 各台显示器的范围，主屏幕在最前。不知道时为空。
pub fn screens() -> Vec<Area> {
    #[cfg(windows)]
    return windows::screens();
    #[cfg(target_os = "macos")]
    return mac::screens();
    #[cfg(target_os = "linux")]
    return linux::screens();
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    vec![]
}

/// 鼠标在整个桌面上的位置。
pub fn cursor() -> Option<(i32, i32)> {
    #[cfg(windows)]
    return Some(windows::cursor());
    #[cfg(target_os = "macos")]
    return mac::cursor();
    #[cfg(target_os = "linux")]
    return linux::cursor();
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    None
}
