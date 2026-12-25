//! 截屏和模拟键鼠。各系统的做法放在各自的文件里。
use crate::geometry::Area;
use crate::picture::Image;

#[cfg(test)]
pub mod fake;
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
    #[cfg(not(windows))]
    None
}

/// 各台显示器的范围，主屏幕在最前。不知道时为空。
pub fn screens() -> Vec<Area> {
    #[cfg(windows)]
    return windows::screens();
    #[cfg(not(windows))]
    vec![]
}

/// 鼠标在整个桌面上的位置。
pub fn cursor() -> Option<(i32, i32)> {
    #[cfg(windows)]
    return Some(windows::cursor());
    #[cfg(not(windows))]
    None
}
