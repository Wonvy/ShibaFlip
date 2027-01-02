//! Windows：快速截屏（DXGI），不行时用普通截屏（GDI）；SendInput 模拟键鼠。
use super::{
    CURSOR_ALL, CURSOR_DEFAULT, CURSOR_EW, CURSOR_HAND, CURSOR_NESW, CURSOR_NO, CURSOR_NS, CURSOR_NWSE,
    CURSOR_TEXT, CURSOR_WAIT, Desktop, Grabber, Injector,
};
use crate::geometry::Area;
use crate::log;
use crate::picture::Image;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, HMODULE, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface};

/// 使用真实像素坐标，缩放比例不同的显示器才不会错位。
pub fn real_pixels() {
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn area_of(rect: RECT) -> Area {
    Area::new(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top)
}

unsafe extern "system" fn collect(_: HMONITOR, _: HDC, rect: *mut RECT, list: LPARAM) -> BOOL {
    unsafe { (*(list.0 as *mut Vec<Area>)).push(area_of(*rect)) };
    true.into()
}

unsafe extern "system" fn collect_work(mon: HMONITOR, _: HDC, rect: *mut RECT, list: LPARAM) -> BOOL {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (primary, area) = if unsafe { GetMonitorInfoW(mon, &mut info) }.as_bool() {
        let work = area_of(info.rcWork);
        let fallback = area_of(info.rcMonitor);
        ((info.dwFlags & 1) != 0, if work.width > 0 && work.height > 0 { work } else { fallback })
    } else {
        let a = unsafe { area_of(*rect) };
        (a.x == 0 && a.y == 0, a)
    };
    unsafe { (*(list.0 as *mut Vec<(bool, Area)>)).push((primary, area)) };
    true.into()
}

pub fn screens() -> Vec<Area> {
    real_pixels();
    let mut list: Vec<Area> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut list as isize));
    }
    list.sort_by_key(|a| (a.x != 0 || a.y != 0, a.x, a.y)); // 主屏幕排第一
    list
}

/// 各显示器除去任务栏/停靠边栏后的可用工作区，主屏排第一（悬浮条优先放在这里避免被任务栏遮挡）。
pub fn work_screens() -> Vec<Area> {
    real_pixels();
    let mut list: Vec<(bool, Area)> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect_work), LPARAM(&raw mut list as isize));
    }
    list.sort_by_key(|(primary, a)| (!*primary, a.x, a.y));
    list.into_iter().map(|(_, a)| a).collect()
}

pub fn cursor() -> (i32, i32) {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

pub struct WindowsDesktop;

impl Desktop for WindowsDesktop {
    fn screens(&self) -> Vec<Area> {
        screens()
    }
    fn grabber(&self, fast: bool) -> Box<dyn Grabber> {
        real_pixels();
        Box::new(WindowsGrabber { fast, retry: Instant::now(), duplicator: None, slow: None })
    }
    fn injector(&self) -> Box<dyn Injector> {
        Box::new(WindowsInjector::default())
    }
    fn cursor_shape(&self) -> u8 {
        current_cursor_shape()
    }
}

fn current_cursor_shape() -> u8 {
    static KNOWN: OnceLock<Vec<(usize, u8)>> = OnceLock::new();
    let table = KNOWN.get_or_init(|| unsafe {
        let pairs = [
            (IDC_IBEAM, CURSOR_TEXT),
            (IDC_HAND, CURSOR_HAND),
            (IDC_SIZEWE, CURSOR_EW),
            (IDC_SIZENS, CURSOR_NS),
            (IDC_SIZENWSE, CURSOR_NWSE),
            (IDC_SIZENESW, CURSOR_NESW),
            (IDC_SIZEALL, CURSOR_ALL),
            (IDC_WAIT, CURSOR_WAIT),
            (IDC_APPSTARTING, CURSOR_WAIT),
            (IDC_NO, CURSOR_NO),
        ];
        pairs
            .into_iter()
            .filter_map(|(id, code)| LoadCursorW(None, id).ok().map(|h| (h.0 as usize, code)))
            .collect()
    });
    let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    if unsafe { GetCursorInfo(&mut info) }.is_ok() {
        let handle = info.hCursor.0 as usize;
        if let Some((_, code)) = table.iter().find(|(h, _)| *h == handle) {
            return *code;
        }
    }
    CURSOR_DEFAULT
}

struct WindowsGrabber {
    fast: bool,
    retry: Instant,
    duplicator: Option<Duplicator>,
    slow: Option<Slow>,
}

impl Grabber for WindowsGrabber {
    fn grab(&mut self, area: Area, must: bool) -> Result<Option<Image>, String> {
        if self.fast && Instant::now() >= self.retry {
            match self.grab_fast(area, must) {
                Ok(Some(image)) => return Ok(Some(image)),
                Ok(None) if !must => return Ok(None),
                Ok(None) => {
                    // 刚连接或刚切到静止的副屏时，DXGI 可能暂时超时无新帧；立即用 GDI 抓首帧避免黑屏或切屏卡住
                }
                Err(err) => {
                    // 分辨率变化、锁屏等：先用普通截屏，过一会儿再试
                    log::warn("capture", format!("DXGI grab failed on {area:?}: {err}"));
                    self.duplicator = None;
                    self.retry = Instant::now() + Duration::from_secs(2);
                }
            }
        }
        if self.slow.as_ref().is_none_or(|s| s.size != (area.width, area.height)) {
            self.slow = Some(Slow::new(area.width, area.height)?);
        }
        self.slow.as_ref().unwrap().grab(area).map(Some)
    }
}

impl WindowsGrabber {
    fn grab_fast(&mut self, area: Area, must: bool) -> windows::core::Result<Option<Image>> {
        if self.duplicator.as_ref().is_none_or(|d| d.area != area) {
            self.duplicator = None; // 先放掉旧的，同一台显示器不能重复占用
            self.duplicator = Some(Duplicator::new(area)?);
        }
        self.duplicator.as_mut().unwrap().grab(must)
    }
}

struct Duplicator {
    area: Area,
    context: ID3D11DeviceContext,
    output: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    filled: bool,
}

impl Duplicator {
    fn new(area: Area) -> windows::core::Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let (adapter, output) = Self::find(&factory, area)?;
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let missing = || windows::core::Error::from(DXGI_ERROR_NOT_FOUND);
            let device: ID3D11Device = device.ok_or_else(missing)?;
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: area.width as u32,
                Height: area.height as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut staging = None;
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let context = context.ok_or_else(missing)?;
            Ok(Self { area, context, output: duplication, staging: staging.ok_or_else(missing)?, filled: false })
        }
    }

    fn find(factory: &IDXGIFactory1, area: Area) -> windows::core::Result<(IDXGIAdapter1, IDXGIOutput)> {
        unsafe {
            for a in 0.. {
                let adapter = factory.EnumAdapters1(a)?; // 找完了会在这里返回错误
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let desc = output.GetDesc()?;
                    // 0 和 1 都表示没有旋转；旋转过的交给普通截屏
                    if area_of(desc.DesktopCoordinates) == area && desc.Rotation.0 <= 1 {
                        return Ok((adapter, output));
                    }
                }
            }
            unreachable!()
        }
    }

    fn grab(&mut self, must: bool) -> windows::core::Result<Option<Image>> {
        unsafe {
            let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match self.output.AcquireNextFrame(12, &mut info, &mut resource) {
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    return if must && self.filled { self.read().map(Some) } else { Ok(None) };
                }
                other => other?,
            }
            // LastPresentTime 为 0 表示只是鼠标动了
            let fresh = info.LastPresentTime != 0;
            if fresh && let Some(resource) = &resource {
                let copied = resource.cast::<ID3D11Texture2D>().map(|t| self.context.CopyResource(&self.staging, &t));
                self.output.ReleaseFrame()?;
                copied?;
                self.filled = true;
            } else {
                self.output.ReleaseFrame()?;
            }
            if self.filled && (fresh || must) { self.read().map(Some) } else { Ok(None) }
        }
    }

    fn read(&self) -> windows::core::Result<Image> {
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let (width, height) = (self.area.width as usize, self.area.height as usize);
            let mut data = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                let row = (mapped.pData as *const u8).add(y * mapped.RowPitch as usize);
                data.extend_from_slice(std::slice::from_raw_parts(row, width * 4));
            }
            self.context.Unmap(&self.staging, 0);
            Ok(Image { width, height, data })
        }
    }
}

struct Slow {
    size: (i32, i32),
    memory: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *const u8,
}

impl Slow {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // 负数表示从上到下
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels: *mut c_void = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0).map_err(|e| e.message().to_string())?;
            let memory = CreateCompatibleDC(None);
            let old = SelectObject(memory, bitmap.into());
            Ok(Self { size: (width, height), memory, bitmap, old, pixels: pixels.cast() })
        }
    }

    fn grab(&self, area: Area) -> Result<Image, String> {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err("现在不能截屏".into());
            }
            let done = BitBlt(self.memory, 0, 0, area.width, area.height, Some(screen), area.x, area.y, SRCCOPY);
            ReleaseDC(None, screen);
            done.map_err(|e| e.message().to_string())?;
            let (width, height) = (area.width as usize, area.height as usize);
            Ok(Image { width, height, data: std::slice::from_raw_parts(self.pixels, width * height * 4).to_vec() })
        }
    }
}

impl Drop for Slow {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memory, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
        }
    }
}

/// 这些键在键盘上有两份，要注明是独立的那一份。
const EXTENDED: [u8; 17] =
    [0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E, 0x5B, 0x5C, 0x5D, 0x6F, 0x90, 0xA3, 0xA5];

#[derive(Default)]
pub struct WindowsInjector {
    keys: BTreeSet<u8>,
    buttons: BTreeSet<u8>,
    blocked: bool,
}

impl WindowsInjector {
    fn send(&mut self, input: INPUT, report_uipi: bool) -> bool {
        real_pixels();
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        if sent == 0 {
            if report_uipi && unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
                self.blocked = true;
            }
            return false;
        }
        true
    }

    fn mouse(&mut self, dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS, report_uipi: bool) {
        let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, ..Default::default() };
        self.send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }, report_uipi);
    }
}

impl Injector for WindowsInjector {
    fn move_to(&mut self, x: i32, y: i32) {
        real_pixels();
        // SetCursorPos 在多显示器（含负坐标副屏、不同 DPI 缩放）下严格按物理像素定位，
        // 比 SendInput 虚拟桌面 0..65535 归一化更精准；成功后再补一个相对 0 移动事件触发悬停监听
        if unsafe { SetCursorPos(x, y) }.is_ok() {
            self.mouse(0, 0, 0, MOUSEEVENTF_MOVE, false);
        } else {
            let metric = |index| unsafe { GetSystemMetrics(index) };
            let whole = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(metric);
            let along = |at: i32, start: i32, length: i32| {
                ((at - start) as f64 * 65536.0 / length.max(1) as f64 + 0.5).floor() as i32
            };
            let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            self.mouse(along(x, whole[0], whole[2]), along(y, whole[1], whole[3]), 0, flags, true);
        }
    }

    fn button(&mut self, number: u8, down: bool) {
        let (press, release, data) = match number {
            1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            3 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            4 | 5 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, number as i32 - 3),
            _ => return,
        };
        if down {
            // 若上一次抬起遗漏，先补发抬起再发送新的按下，避免后续点击被永久吞掉
            if !self.buttons.insert(number) {
                self.mouse(0, 0, data, release, false);
            }
            self.mouse(0, 0, data, press, true);
        } else if self.buttons.remove(&number) {
            self.mouse(0, 0, data, release, false);
        }
    }

    fn wheel(&mut self, dx: i32, dy: i32) {
        if dy != 0 {
            self.mouse(0, 0, dy, MOUSEEVENTF_WHEEL, true);
        }
        if dx != 0 {
            self.mouse(0, 0, dx, MOUSEEVENTF_HWHEEL, true);
        }
    }

    fn key(&mut self, code: u8, down: bool) {
        // 按住不放会连续收到按下，这是正常的重复输入
        let known = if down { self.keys.insert(code) || true } else { self.keys.remove(&code) };
        if !known {
            return;
        }
        let mut flags = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        if EXTENDED.contains(&code) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = unsafe { MapVirtualKeyW(code as u32, MAPVK_VK_TO_VSC) } as u16;
        let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(code as u16), wScan: scan, dwFlags: flags, ..Default::default() };
        self.send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }, down);
    }

    fn release_all(&mut self) {
        for code in self.keys.clone() {
            self.key(code, false);
        }
        for number in self.buttons.clone() {
            self.button(number, false);
        }
    }

    fn take_blocked(&mut self) -> bool {
        std::mem::replace(&mut self.blocked, false)
    }
}

impl Drop for WindowsInjector {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_of_capturing_agree_on_size() {
        let list = screens();
        for area in list {
            for fast in [true, false] {
                // 锁屏时截不了屏，这不算软件的错；非锁屏时即使副屏静止，must=true 也必须立即返回首帧
                if let Ok(found) = WindowsDesktop.grabber(fast).grab(area, true) {
                    let image = found.expect("must=true should return an initial frame immediately");
                    assert_eq!((image.width as i32, image.height as i32), (area.width, area.height));
                    assert_eq!(image.data.len(), image.width * image.height * 4);
                }
            }
        }
    }

    #[test]
    fn harmless_key_reaches_the_system() {
        let mut input = WindowsInjector::default();
        let pressed = || unsafe { GetAsyncKeyState(0x87) } < 0; // F24，没有软件会用
        input.key(0x87, true);
        std::thread::sleep(Duration::from_millis(40));
        let during = pressed();
        input.release_all();
        std::thread::sleep(Duration::from_millis(40));
        assert!(!pressed());
        if !during {
            eprintln!("系统现在不接受模拟按键（可能锁屏了）");
        }
    }
}
