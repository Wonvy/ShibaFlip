//! Mac：ScreenCaptureKit 截屏，CGEvent 模拟键鼠。桌面坐标按点计算，左上角是原点。
use super::{Desktop, Grabber, Injector};
use crate::geometry::Area;
use crate::keyboard::mac::{MODIFIERS, code_of};
use crate::lang::t;
use crate::picture::Image;
use crate::{Event, Notify};
use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSScreen, NSWindowCollectionBehavior};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::*;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::*;
use std::collections::BTreeSet;
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
/// 悬浮条、小画面和菜单的窗口标题都这样开头。
const OURS: &str = "ShibaFlip-";

fn displays() -> Vec<(CGDirectDisplayID, Area)> {
    let (mut ids, mut count) = ([0; 16], 0);
    unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
    let area = |id: CGDirectDisplayID| {
        let b = CGDisplayBounds(id);
        Area::new(b.origin.x as i32, b.origin.y as i32, b.size.width as i32, b.size.height as i32)
    };
    let mut list: Vec<_> = ids[..count as usize].iter().map(|id| (*id, area(*id))).collect();
    list.sort_by_key(|(_, a)| (a.x != 0 || a.y != 0, a.x, a.y)); // 主屏幕排第一
    list
}

pub fn screens() -> Vec<Area> {
    displays().into_iter().map(|d| d.1).collect()
}

pub fn cursor() -> Option<(i32, i32)> {
    let at = CGEvent::location(Some(&*CGEvent::new(None)?));
    Some((at.x.floor() as i32, at.y.floor() as i32))
}

// ---- 权限 ----

pub fn missing_permission() -> Option<&'static str> {
    match (CGPreflightScreenCaptureAccess(), CGPreflightPostEventAccess()) {
        (true, true) => None,
        (false, true) => Some(t("屏幕录制")),
        (true, false) => Some(t("辅助功能")),
        (false, false) => Some(t("屏幕录制、辅助功能")),
    }
}

pub fn ask_permission() {
    let (screen, input) = (CGRequestScreenCaptureAccess(), CGRequestPostEventAccess());
    let page = if !screen { "Privacy_ScreenCapture" } else { "Privacy_Accessibility" };
    if !screen || !input {
        let page = format!("x-apple.systempreferences:com.apple.preference.security?{page}");
        let _ = std::process::Command::new("/usr/bin/open").arg(page).spawn();
    }
}

// ---- 悬浮条 ----

/// 让悬浮条在每个桌面、全屏的窗口上面都看得见。界面库建窗口时不会设置这些，所以每次都确认。
pub fn float_everywhere() {
    let Some(main) = MainThreadMarker::new() else { return };
    let wanted = NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary;
    for window in NSApplication::sharedApplication(main).windows().iter() {
        if window.title().to_string().starts_with(OURS) {
            if !window.collectionBehavior().contains(wanted) {
                window.setCollectionBehavior(wanted);
            }
            if window.level() < 101 {
                window.setLevel(101); // NSPopUpMenuWindowLevel：浮于全屏远程窗口与菜单栏之上
                window.setHidesOnDeactivate(false);
            }
        }
    }
}

/// 进入全屏远程画面后，把 Mac 上的悬浮条重新提到最前面（不抢焦点）。
pub fn raise_bar() {
    let Some(main) = MainThreadMarker::new() else { return };
    for window in NSApplication::sharedApplication(main).windows().iter() {
        if window.isVisible() && window.title().to_string() == "ShibaFlip-bar" {
            window.setLevel(101);
            window.orderFrontRegardless();
        }
    }
}

/// 避开 Mac 顶部的系统菜单栏与刘海区域，防止 Windows 同步过来的顶部坐标把悬浮条藏进刘海后面。
pub fn safe_bar_area(area: Area) -> Area {
    let Some(main) = MainThreadMarker::new() else { return area };
    let screens = NSScreen::screens(main);
    let mut top_inset = 0i32;
    for screen in screens.iter() {
        let f = screen.frame();
        if (f.size.width.round() as i32 - area.width).abs() <= 2
            && (f.size.height.round() as i32 - area.height).abs() <= 2
        {
            let v = screen.visibleFrame();
            let top = ((f.origin.y + f.size.height) - (v.origin.y + v.size.height)).round() as i32;
            top_inset = top.clamp(0, 64);
            break;
        }
    }
    if top_inset > 0 && area.height > top_inset + 60 {
        Area::new(area.x, area.y + top_inset, area.width, area.height - top_inset)
    } else {
        area
    }
}

/// 鼠标在这一块里移动时要重画。
static HOT: Mutex<Area> = Mutex::new(Area { x: 0, y: 0, width: 0, height: 0 });

pub fn watch_area(area: Area) {
    *HOT.lock().unwrap() = area;
}

/// 有没有鼠标键正按着。
pub fn pressing() -> bool {
    objc2_app_kit::NSEvent::pressedMouseButtons() != 0
}

/// 系统不告诉没有激活的软件鼠标在哪，悬浮条却需要知道，所以定时看一眼。
pub fn watch_mouse(notify: Notify) {
    std::thread::spawn(move || {
        let (mut last, mut was_inside) = (None, false);
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let now = cursor();
            if now == last {
                continue;
            }
            last = now;
            let area = *HOT.lock().unwrap();
            let inside = now.is_some_and(|(x, y)| (area.x..area.x + area.width).contains(&x) && (area.y..area.y + area.height).contains(&y));
            if inside || was_inside {
                notify(Event::Redraw);
            }
            was_inside = inside;
        }
    });
}

// ---- 截屏 ----

pub struct MacDesktop;

impl Desktop for MacDesktop {
    fn screens(&self) -> Vec<Area> {
        screens()
    }
    fn grabber(&self, fast: bool) -> Box<dyn Grabber> {
        CGMainDisplayID(); // 没有窗口的程序要先连上图形系统，否则截屏会崩溃
        Box::new(MacGrabber { fast, capture: None, retry: Instant::now() })
    }
    fn injector(&self) -> Box<dyn Injector> {
        Box::new(MacInjector::new())
    }
}

/// 系统的对象，可以交给别的线程，只是编译器不知道。
struct Carry<T>(T);
unsafe impl<T> Send for Carry<T> {}

#[derive(Default)]
struct Latest {
    buffer: Option<Carry<CFRetained<CVPixelBuffer>>>,
    fresh: bool,
    dead: bool,
}

type Inbox = Arc<(Mutex<Latest>, Condvar)>;

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = Inbox]
    struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl SCStreamOutput for Receiver {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn output(&self, _stream: &SCStream, sample: &CMSampleBuffer, _kind: SCStreamOutputType) {
            // 画面没有变化时也会来一声，但不带图
            if let Some(buffer) = unsafe { sample.image_buffer() } {
                let (latest, ready) = &**self.ivars();
                let mut latest = latest.lock().unwrap();
                (latest.buffer, latest.fresh) = (Some(Carry(buffer)), true);
                ready.notify_all();
            }
        }
    }

    unsafe impl SCStreamDelegate for Receiver {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stopped(&self, _stream: &SCStream, _error: &NSError) {
            let (latest, ready) = &**self.ivars();
            latest.lock().unwrap().dead = true;
            ready.notify_all();
        }
    }
);

impl Receiver {
    fn new(inbox: Inbox) -> Retained<Self> {
        let this = Self::alloc().set_ivars(inbox);
        unsafe { msg_send![super(this), init] }
    }
}

fn pixels_of(display: CGDirectDisplayID) -> Option<(usize, usize)> {
    let mode = CGDisplayCopyDisplayMode(display)?;
    Some((CGDisplayMode::pixel_width(Some(&mode)), CGDisplayMode::pixel_height(Some(&mode))))
}

struct Capture {
    display: CGDirectDisplayID,
    size: (usize, usize),
    inbox: Inbox,
    stream: Retained<SCStream>,
    _receiver: Retained<Receiver>,
}

impl Capture {
    fn start(display: CGDirectDisplayID, size: (usize, usize), fast: bool) -> Result<Self, String> {
        let failed = || t("现在不能截屏").to_string();
        let (sender, content) = channel();
        let block = RcBlock::new(move |content: *mut SCShareableContent, _error: *mut NSError| {
            let _ = sender.send(unsafe { Retained::retain(content) }.map(Carry));
        });
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
        let content = content.recv_timeout(Duration::from_secs(5)).ok().flatten().ok_or_else(failed)?.0;
        unsafe {
            let found = content.displays().iter().find(|d| d.displayID() == display).ok_or_else(failed)?;
            let me = std::process::id() as i32;
            // 悬浮条不要出现在对方看到的画面里
            let ours = |w: &Retained<SCWindow>| {
                w.owningApplication().is_some_and(|a| a.processID() == me)
                    && w.title().is_some_and(|title| title.to_string().starts_with(OURS))
            };
            let hidden: Vec<Retained<SCWindow>> = content.windows().iter().filter(ours).collect();
            let hidden = NSArray::from_retained_slice(&hidden);
            let filter = SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &found, &hidden);
            let config = SCStreamConfiguration::new();
            config.setWidth(size.0);
            config.setHeight(size.1);
            config.setPixelFormat(BGRA);
            config.setShowsCursor(false);
            config.setQueueDepth(4);
            config.setColorSpaceName(kCGColorSpaceSRGB);
            config.setMinimumFrameInterval(CMTime::new(1, if fast { 60 } else { 10 }));
            let inbox = Inbox::default();
            let receiver = Receiver::new(inbox.clone());
            let delegate = ProtocolObject::from_ref(&*receiver);
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, Some(delegate));
            let output = ProtocolObject::from_ref(&*receiver);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(output, SCStreamOutputType::Screen, None)
                .map_err(|e| e.localizedDescription().to_string())?;
            let started = inbox.clone();
            let block = RcBlock::new(move |error: *mut NSError| {
                if !error.is_null() {
                    started.0.lock().unwrap().dead = true;
                    started.1.notify_all();
                }
            });
            stream.startCaptureWithCompletionHandler(Some(&block));
            Ok(Self { display, size, inbox, stream, _receiver: receiver })
        }
    }

    /// 等新画面；没有变化时返回 None，除非 must 为真。
    fn next(&self, must: bool) -> Result<Option<Image>, String> {
        let (latest, ready) = &*self.inbox;
        let mut latest = latest.lock().unwrap();
        // 第一张要等久一点
        let wait = if latest.buffer.is_none() { Duration::from_secs(3) } else { Duration::from_millis(12) };
        if !latest.fresh && !(must && latest.buffer.is_some()) {
            latest = ready.wait_timeout_while(latest, wait, |l| !l.fresh && !l.dead).unwrap().0;
        }
        if latest.dead || latest.buffer.is_none() {
            return Err(t("现在不能截屏").into());
        }
        if !latest.fresh && !must {
            return Ok(None);
        }
        latest.fresh = false;
        let buffer = latest.buffer.as_ref().map(|b| b.0.clone());
        drop(latest);
        Ok(buffer.and_then(|b| copy(&b)))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

fn copy(buffer: &CVPixelBuffer) -> Option<Image> {
    let reading = CVPixelBufferLockFlags::ReadOnly;
    if unsafe { CVPixelBufferLockBaseAddress(buffer, reading) } != 0 {
        return None;
    }
    let (width, height) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
    let (start, stride) = (CVPixelBufferGetBaseAddress(buffer) as *const u8, CVPixelBufferGetBytesPerRow(buffer));
    let image = (!start.is_null() && stride >= width * 4).then(|| {
        let mut data = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(start.add(y * stride), width * 4) });
        }
        Image { width, height, data }
    });
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, reading) };
    image
}

struct MacGrabber {
    fast: bool,
    capture: Option<Capture>,
    retry: Instant,
}

impl Grabber for MacGrabber {
    fn grab(&mut self, area: Area, must: bool) -> Result<Option<Image>, String> {
        autoreleasepool(|_| {
            let failed = || t("现在不能截屏").to_string();
            let display = displays().into_iter().find(|d| d.1 == area).ok_or_else(failed)?.0;
            let size = pixels_of(display).ok_or_else(failed)?;
            if self.capture.as_ref().is_none_or(|c| (c.display, c.size) != (display, size)) {
                self.capture = None;
                // 没有权限时系统每次都会弹窗，所以先看一眼，也别一直重试
                if !CGPreflightScreenCaptureAccess() || Instant::now() < self.retry {
                    return Err(failed());
                }
                self.retry = Instant::now() + Duration::from_secs(1);
                self.capture = Some(Capture::start(display, size, self.fast)?);
            }
            let image = self.capture.as_ref().map_or_else(|| Err(failed()), |c| c.next(must));
            if image.is_err() {
                self.capture = None;
            }
            image
        })
    }
}

// ---- 键盘鼠标 ----

pub struct MacInjector {
    source: Option<Carry<CFRetained<CGEventSource>>>,
    keys: BTreeSet<u16>,
    buttons: Vec<u8>,
    at: CGPoint,
    last: Option<(u8, Instant, CGPoint)>,
    clicks: i64,
}

/// 按键编号 -> (按下, 松开, 拖动, 苹果的按键编号)。
fn button_of(number: u8) -> Option<(CGEventType, CGEventType, CGEventType, CGMouseButton)> {
    use CGEventType as E;
    Some(match number {
        1 => (E::LeftMouseDown, E::LeftMouseUp, E::LeftMouseDragged, CGMouseButton::Left),
        3 => (E::RightMouseDown, E::RightMouseUp, E::RightMouseDragged, CGMouseButton::Right),
        2 => (E::OtherMouseDown, E::OtherMouseUp, E::OtherMouseDragged, CGMouseButton::Center),
        4 | 5 => (E::OtherMouseDown, E::OtherMouseUp, E::OtherMouseDragged, CGMouseButton(number as u32 - 1)),
        _ => return None,
    })
}

impl MacInjector {
    fn new() -> Self {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).map(Carry);
        let at = cursor().map_or(CGPoint::new(0.0, 0.0), |(x, y)| CGPoint::new(x as f64, y as f64));
        Self { source, keys: BTreeSet::new(), buttons: vec![], at, last: None, clicks: 0 }
    }

    fn source(&self) -> Option<&CGEventSource> {
        self.source.as_ref().map(|s| &*s.0)
    }

    /// 明确写上按着哪些修饰键，Command+C 之类才可靠。
    fn post(&self, event: Option<CFRetained<CGEvent>>, keep: CGEventFlags) {
        let Some(event) = event else { return };
        let held = MODIFIERS.iter().filter(|m| self.keys.contains(&m.0)).fold(0, |all, m| all | m.1);
        CGEvent::set_flags(Some(&event), CGEventFlags(held | keep.0));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }

    fn mouse(&self, kind: CGEventType, button: CGMouseButton, clicks: i64) {
        let event = CGEvent::new_mouse_event(self.source(), kind, self.at, button);
        if clicks > 0 {
            // 双击、三击要自己标明
            CGEvent::set_integer_value_field(event.as_deref(), CGEventField::MouseEventClickState, clicks);
        }
        self.post(event, CGEventFlags(0));
    }

    fn press(&mut self, code: u16, down: bool) {
        if down { self.keys.insert(code) } else { self.keys.remove(&code) };
        let event = CGEvent::new_keyboard_event(self.source(), code, down);
        // 方向键、F 键自带的标记要保留
        let own = CGEvent::flags(event.as_deref()).0 & (0x80_0000 | 0x20_0000);
        self.post(event, CGEventFlags(own));
    }
}

impl Injector for MacInjector {
    fn move_to(&mut self, x: i32, y: i32) {
        self.at = CGPoint::new(x as f64, y as f64);
        match self.buttons.last().and_then(|b| button_of(*b)) {
            Some((_, _, drag, button)) => self.mouse(drag, button, self.clicks),
            None => self.mouse(CGEventType::MouseMoved, CGMouseButton::Left, 0),
        }
    }

    fn button(&mut self, number: u8, down: bool) {
        let Some((press, release, _, button)) = button_of(number) else { return };
        if down {
            // 若上一次抬起遗漏，先补发抬起再发送新的按下，避免后续点击被永久吞掉
            if self.buttons.contains(&number) {
                self.buttons.retain(|b| *b != number);
                self.mouse(release, button, 1);
            }
            let near = self.last.is_some_and(|(last, time, at)| {
                last == number
                    && time.elapsed() < Duration::from_millis(500)
                    && (at.x - self.at.x).abs() <= 4.0
                    && (at.y - self.at.y).abs() <= 4.0
            });
            self.clicks = if near { self.clicks + 1 } else { 1 };
            self.last = Some((number, Instant::now(), self.at));
            self.buttons.push(number);
            self.mouse(press, button, self.clicks);
        } else if self.buttons.contains(&number) {
            self.buttons.retain(|b| *b != number);
            self.mouse(release, button, self.clicks);
        }
    }

    fn wheel(&mut self, dx: i32, dy: i32) {
        // 滚轮一格是 120，约合 48 像素；Mac 的横向滚动方向和 Windows 相反
        let along = |v: i32| (v as f64 * 0.4).round() as i32;
        let event = CGEvent::new_scroll_wheel_event2(self.source(), CGScrollEventUnit::Pixel, 2, along(dy), along(-dx), 0);
        self.post(event, CGEventFlags(0));
    }

    fn key(&mut self, code: u8, down: bool) {
        if let Some(code) = code_of(code).filter(|c| down || self.keys.contains(c)) {
            self.press(code, down);
        }
    }

    fn release_all(&mut self) {
        for code in self.keys.clone() {
            self.press(code, false);
        }
        for number in self.buttons.clone() {
            self.button(number, false);
        }
    }

    fn take_blocked(&mut self) -> bool {
        !CGPreflightPostEventAccess()
    }
}

impl Drop for MacInjector {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_and_cursor() {
        let list = screens();
        println!("显示器：{list:?}，鼠标：{:?}，缺少权限：{:?}", cursor(), missing_permission());
        assert!(list.iter().all(|a| a.width > 0 && a.height > 0));
    }

    #[test]
    fn captures_the_screen_when_allowed() {
        let Some(area) = screens().first().copied() else { return };
        for fast in [true, false] {
            let mut grabber = MacDesktop.grabber(fast);
            let result = grabber.grab(area, true);
            if !CGPreflightScreenCaptureAccess() {
                println!("没有屏幕录制权限，不能试截屏");
                assert!(result.is_err());
                return;
            }
            let image = result.unwrap().unwrap();
            println!("截到 {}x{}", image.width, image.height);
            assert_eq!(image.data.len(), image.width * image.height * 4);
            assert_eq!((image.width, image.height), pixels_of(displays()[0].0).unwrap());
            assert!(image.data.chunks_exact(4).any(|p| p[..3] != image.data[..3]), "整幅只有一种颜色");
            let started = Instant::now();
            for _ in 0..5 {
                grabber.grab(area, true).unwrap().unwrap();
            }
            println!("再截五次用了 {:?}", started.elapsed());
        }
    }

    #[test]
    fn mouse_moves_when_allowed() {
        if !CGPreflightPostEventAccess() {
            return println!("没有辅助功能权限，不能试鼠标");
        }
        let mut input = MacInjector::new();
        for spot in [(200, 200), (321, 234)] {
            input.move_to(spot.0, spot.1);
            std::thread::sleep(Duration::from_millis(200));
            println!("鼠标应该在 {spot:?}，实际在 {:?}", cursor());
            assert_eq!(cursor(), Some(spot));
        }
        // F20，没有软件会用
        let pressed = || CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, 0x5A);
        input.key(0x83, true);
        std::thread::sleep(Duration::from_millis(100));
        assert!(pressed());
        input.release_all();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!pressed());
    }
}
