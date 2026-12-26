//! Linux（X11）：XShm / XGetImage 截屏、XTest 模拟键鼠、XRandR 多屏识别。
//!
//! 全部 X11 扩展库通过 POSIX dlopen 动态加载，编译和分发无需绑定特定发行版的 -dev 头文件；
//! 在 Debian/Ubuntu GNOME 上登录时选择「GNOME on Xorg」即可免弹窗授权、高帧率常驻后台被控。
#[cfg(target_os = "linux")]
use super::{Desktop, Grabber, Injector};
#[cfg(target_os = "linux")]
use crate::geometry::Area;
#[cfg(target_os = "linux")]
use crate::picture::Image;

/// Windows 虚拟键码 -> X11 KeySym 映射表（可在任意平台测试）。
pub fn vk_to_keysym(vk: u8) -> Option<u32> {
    let sym = match vk {
        // 字母 A-Z -> 小写 ASCII keysym（Shift 由修饰键状态决定）
        0x41..=0x5A => (vk + 32) as u32,
        // 顶部数字 0-9
        0x30..=0x39 => vk as u32,
        // 小键盘 0-9
        0x60..=0x69 => 0xFFB0 + (vk - 0x60) as u32,
        // 功能键 F1-F12
        0x70..=0x7B => 0xFFBE + (vk - 0x70) as u32,
        0x08 => 0xFF08, // BackSpace
        0x09 => 0xFF09, // Tab
        0x0D => 0xFF0D, // Return
        0x13 => 0xFF13, // Pause
        0x14 => 0xFFE5, // Caps_Lock
        0x1B => 0xFF1B, // Escape
        0x20 => 0x0020, // space
        0x21 => 0xFF55, // Prior (PageUp)
        0x22 => 0xFF56, // Next (PageDown)
        0x23 => 0xFF57, // End
        0x24 => 0xFF50, // Home
        0x25 => 0xFF51, // Left
        0x26 => 0xFF52, // Up
        0x27 => 0xFF53, // Right
        0x28 => 0xFF54, // Down
        0x2C => 0xFF61, // Print
        0x2D => 0xFF63, // Insert
        0x2E => 0xFFFF, // Delete
        0x5B => 0xFFEB, // Super_L (Win)
        0x5C => 0xFFEC, // Super_R
        0x5D => 0xFF67, // Menu
        0x6A => 0xFFAA, // KP_Multiply
        0x6B => 0xFFAB, // KP_Add
        0x6D => 0xFFAD, // KP_Subtract
        0x6E => 0xFFAE, // KP_Decimal
        0x6F => 0xFFAF, // KP_Divide
        0x90 => 0xFF7F, // Num_Lock
        0x91 => 0xFF14, // Scroll_Lock
        0x10 | 0xA0 => 0xFFE1, // Shift_L
        0xA1 => 0xFFE2, // Shift_R
        0x11 | 0xA2 => 0xFFE3, // Control_L
        0xA3 => 0xFFE4, // Control_R
        0x12 | 0xA4 => 0xFFE9, // Alt_L
        0xA5 => 0xFFEA, // Alt_R
        0xBA => 0x003B, // semicolon ;
        0xBB => 0x003D, // equal =
        0xBC => 0x002C, // comma ,
        0xBD => 0x002D, // minus -
        0xBE => 0x002E, // period .
        0xBF => 0x002F, // slash /
        0xC0 => 0x0060, // grave `
        0xDB => 0x005B, // bracketleft [
        0xDC => 0x005C, // backslash \
        0xDD => 0x005D, // bracketright ]
        0xDE => 0x0027, // apostrophe '
        _ => return None,
    };
    Some(sym)
}

#[cfg(target_os = "linux")]
pub use x11::{LinuxDesktop, cursor, screens};

#[cfg(target_os = "linux")]
mod x11 {
    use super::*;
    use crate::log;
    use std::collections::BTreeSet;
    use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    const RTLD_LAZY: c_int = 1;
    const ZPIXMAP: c_int = 2;
    const ALL_PLANES: c_ulong = !0;
    const IPC_PRIVATE: c_int = 0;
    const IPC_CREAT: c_int = 0o1000;
    const IPC_RMID: c_int = 0;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn shmget(key: c_int, size: usize, shmflg: c_int) -> c_int;
        fn shmat(shmid: c_int, shmaddr: *const c_void, shmflg: c_int) -> *mut c_void;
        fn shmdt(shmaddr: *const c_void) -> c_int;
        fn shmctl(shmid: c_int, cmd: c_int, buf: *mut c_void) -> c_int;
    }

    type Display = c_void;
    type Window = c_ulong;
    type Drawable = c_ulong;
    type Visual = c_void;
    type KeySym = c_ulong;

    #[repr(C)]
    struct XImage {
        width: c_int,
        height: c_int,
        xoffset: c_int,
        format: c_int,
        data: *mut c_char,
        byte_order: c_int,
        bitmap_unit: c_int,
        bitmap_bit_order: c_int,
        bitmap_pad: c_int,
        depth: c_int,
        bytes_per_line: c_int,
        bits_per_pixel: c_int,
        red_mask: c_ulong,
        green_mask: c_ulong,
        blue_mask: c_ulong,
        obdata: *mut c_char,
        create_image: *const c_void,
        destroy_image: Option<unsafe extern "C" fn(*mut XImage) -> c_int>,
    }

    #[repr(C)]
    struct XShmSegmentInfo {
        shmseg: c_ulong,
        shmid: c_int,
        shmaddr: *mut c_char,
        read_only: c_int,
    }

    #[repr(C)]
    struct XRRMonitorInfo {
        name: c_ulong,
        primary: c_int,
        automatic: c_int,
        noutput: c_int,
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        mwidth: c_int,
        mheight: c_int,
        outputs: *mut c_ulong,
    }

    struct Libs {
        x_init_threads: unsafe extern "C" fn() -> c_int,
        x_open_display: unsafe extern "C" fn(*const c_char) -> *mut Display,
        x_close_display: unsafe extern "C" fn(*mut Display) -> c_int,
        x_default_screen: unsafe extern "C" fn(*mut Display) -> c_int,
        x_root_window: unsafe extern "C" fn(*mut Display, c_int) -> Window,
        x_default_visual: unsafe extern "C" fn(*mut Display, c_int) -> *mut Visual,
        x_default_depth: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
        x_display_width: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
        x_display_height: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
        x_query_pointer: unsafe extern "C" fn(
            *mut Display,
            Window,
            *mut Window,
            *mut Window,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_uint,
        ) -> c_int,
        x_get_image: unsafe extern "C" fn(*mut Display, Drawable, c_int, c_int, c_uint, c_uint, c_ulong, c_int) -> *mut XImage,
        x_keysym_to_keycode: unsafe extern "C" fn(*mut Display, KeySym) -> u8,
        x_flush: unsafe extern "C" fn(*mut Display) -> c_int,
        x_sync: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
        // 可选 XShm（高速共享内存截屏）
        xshm_query: Option<unsafe extern "C" fn(*mut Display) -> c_int>,
        xshm_create: Option<
            unsafe extern "C" fn(
                *mut Display,
                *mut Visual,
                c_uint,
                c_int,
                *mut c_char,
                *mut XShmSegmentInfo,
                c_uint,
                c_uint,
            ) -> *mut XImage,
        >,
        xshm_attach: Option<unsafe extern "C" fn(*mut Display, *mut XShmSegmentInfo) -> c_int>,
        xshm_detach: Option<unsafe extern "C" fn(*mut Display, *mut XShmSegmentInfo) -> c_int>,
        xshm_get: Option<unsafe extern "C" fn(*mut Display, Drawable, *mut XImage, c_int, c_int, c_ulong) -> c_int>,
        // 可选 XTest（模拟键鼠）
        xtest_motion: Option<unsafe extern "C" fn(*mut Display, c_int, c_int, c_int, c_ulong) -> c_int>,
        xtest_button: Option<unsafe extern "C" fn(*mut Display, c_uint, c_int, c_ulong) -> c_int>,
        xtest_key: Option<unsafe extern "C" fn(*mut Display, c_uint, c_int, c_ulong) -> c_int>,
        // 可选 XRandR（多屏枚举）
        xrr_get_monitors: Option<unsafe extern "C" fn(*mut Display, Window, c_int, *mut c_int) -> *mut XRRMonitorInfo>,
        xrr_free_monitors: Option<unsafe extern "C" fn(*mut XRRMonitorInfo)>,
    }

    unsafe impl Send for Libs {}
    unsafe impl Sync for Libs {}

    unsafe fn sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
        if handle.is_null() {
            return None;
        }
        let ptr = unsafe { dlsym(handle, name.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        Some(unsafe { std::mem::transmute_copy(&ptr) })
    }

    unsafe fn open_any(names: &[&CStr]) -> *mut c_void {
        for n in names {
            let h = unsafe { dlopen(n.as_ptr(), RTLD_LAZY) };
            if !h.is_null() {
                return h;
            }
        }
        null_mut()
    }

    fn libs() -> Option<&'static Libs> {
        static CACHE: OnceLock<Option<Libs>> = OnceLock::new();
        CACHE
            .get_or_init(|| unsafe {
                let x11 = open_any(&[c"libX11.so.6", c"libX11.so"]);
                if x11.is_null() {
                    return None;
                }
                let xext = open_any(&[c"libXext.so.6", c"libXext.so"]);
                let xtst = open_any(&[c"libXtst.so.6", c"libXtst.so"]);
                let xrandr = open_any(&[c"libXrandr.so.2", c"libXrandr.so"]);

                let loaded = Libs {
                    x_init_threads: sym(x11, c"XInitThreads")?,
                    x_open_display: sym(x11, c"XOpenDisplay")?,
                    x_close_display: sym(x11, c"XCloseDisplay")?,
                    x_default_screen: sym(x11, c"XDefaultScreen")?,
                    x_root_window: sym(x11, c"XRootWindow")?,
                    x_default_visual: sym(x11, c"XDefaultVisual")?,
                    x_default_depth: sym(x11, c"XDefaultDepth")?,
                    x_display_width: sym(x11, c"XDisplayWidth")?,
                    x_display_height: sym(x11, c"XDisplayHeight")?,
                    x_query_pointer: sym(x11, c"XQueryPointer")?,
                    x_get_image: sym(x11, c"XGetImage")?,
                    x_keysym_to_keycode: sym(x11, c"XKeysymToKeycode")?,
                    x_flush: sym(x11, c"XFlush")?,
                    x_sync: sym(x11, c"XSync")?,
                    xshm_query: sym(xext, c"XShmQueryExtension"),
                    xshm_create: sym(xext, c"XShmCreateImage"),
                    xshm_attach: sym(xext, c"XShmAttach"),
                    xshm_detach: sym(xext, c"XShmDetach"),
                    xshm_get: sym(xext, c"XShmGetImage"),
                    xtest_motion: sym(xtst, c"XTestFakeMotionEvent"),
                    xtest_button: sym(xtst, c"XTestFakeButtonEvent"),
                    xtest_key: sym(xtst, c"XTestFakeKeyEvent"),
                    xrr_get_monitors: sym(xrandr, c"XRRGetMonitors"),
                    xrr_free_monitors: sym(xrandr, c"XRRFreeMonitors"),
                };
                (loaded.x_init_threads)();
                Some(loaded)
            })
            .as_ref()
    }

    pub fn screens() -> Vec<Area> {
        let Some(x) = libs() else { return vec![] };
        unsafe {
            let dpy = (x.x_open_display)(null());
            if dpy.is_null() {
                return vec![];
            }
            let screen = (x.x_default_screen)(dpy);
            let root = (x.x_root_window)(dpy, screen);
            let mut result = Vec::new();
            if let (Some(get_mon), Some(free_mon)) = (x.xrr_get_monitors, x.xrr_free_monitors) {
                let mut count: c_int = 0;
                let ptr = get_mon(dpy, root, 1, &mut count);
                if !ptr.is_null() && count > 0 {
                    let list = std::slice::from_raw_parts(ptr, count as usize);
                    let mut items: Vec<(bool, Area)> = list
                        .iter()
                        .filter(|m| m.width > 0 && m.height > 0)
                        .map(|m| (m.primary != 0, Area::new(m.x, m.y, m.width, m.height)))
                        .collect();
                    items.sort_by_key(|(primary, a)| (!*primary, a.x, a.y));
                    result = items.into_iter().map(|(_, a)| a).collect();
                    free_mon(ptr);
                }
            }
            if result.is_empty() {
                let w = (x.x_display_width)(dpy, screen);
                let h = (x.x_display_height)(dpy, screen);
                if w > 0 && h > 0 {
                    result.push(Area::new(0, 0, w, h));
                }
            }
            (x.x_close_display)(dpy);
            result
        }
    }

    pub fn cursor() -> Option<(i32, i32)> {
        let x = libs()?;
        unsafe {
            let dpy = (x.x_open_display)(null());
            if dpy.is_null() {
                return None;
            }
            let screen = (x.x_default_screen)(dpy);
            let root = (x.x_root_window)(dpy, screen);
            let (mut r1, mut r2, mut rx, mut ry, mut wx, mut wy, mut mask) = (0, 0, 0, 0, 0, 0, 0);
            let ok = (x.x_query_pointer)(dpy, root, &mut r1, &mut r2, &mut rx, &mut ry, &mut wx, &mut wy, &mut mask);
            (x.x_close_display)(dpy);
            (ok != 0).then_some((rx, ry))
        }
    }

    pub struct LinuxDesktop;

    impl LinuxDesktop {
        pub fn available() -> bool {
            let Some(x) = libs() else { return false };
            unsafe {
                let dpy = (x.x_open_display)(null());
                if dpy.is_null() {
                    return false;
                }
                (x.x_close_display)(dpy);
                true
            }
        }
    }

    impl Desktop for LinuxDesktop {
        fn screens(&self) -> Vec<Area> {
            screens()
        }

        fn grabber(&self, _fast: bool) -> Box<dyn Grabber> {
            Box::new(LinuxGrabber::new())
        }

        fn injector(&self) -> Box<dyn Injector> {
            Box::new(LinuxInjector::new())
        }
    }

    struct ShmBuf {
        image: *mut XImage,
        info: Box<XShmSegmentInfo>,
        width: i32,
        height: i32,
    }

    struct LinuxGrabber {
        dpy: *mut Display,
        root: Window,
        screen: c_int,
        shm: Option<ShmBuf>,
        shm_failed: bool,
    }

    impl LinuxGrabber {
        fn new() -> Self {
            let Some(x) = libs() else {
                return Self { dpy: null_mut(), root: 0, screen: 0, shm: None, shm_failed: true };
            };
            unsafe {
                let dpy = (x.x_open_display)(null());
                if dpy.is_null() {
                    return Self { dpy: null_mut(), root: 0, screen: 0, shm: None, shm_failed: true };
                }
                let screen = (x.x_default_screen)(dpy);
                let root = (x.x_root_window)(dpy, screen);
                Self { dpy, root, screen, shm: None, shm_failed: false }
            }
        }

        fn free_shm(&mut self) {
            let Some(buf) = self.shm.take() else { return };
            let Some(x) = libs() else { return };
            unsafe {
                if !self.dpy.is_null() {
                    if let Some(detach) = x.xshm_detach {
                        detach(self.dpy, buf.info.as_ref() as *const _ as *mut _);
                    }
                    (x.x_sync)(self.dpy, 0);
                }
                if !buf.image.is_null()
                    && let Some(destroy) = (*buf.image).destroy_image
                {
                    destroy(buf.image);
                }
                if !buf.info.shmaddr.is_null() && buf.info.shmaddr != (-1isize as *mut c_char) {
                    shmdt(buf.info.shmaddr.cast());
                }
                if buf.info.shmid >= 0 {
                    shmctl(buf.info.shmid, IPC_RMID, null_mut());
                }
            }
        }

        fn ensure_shm(&mut self, width: i32, height: i32) -> bool {
            if self.shm_failed || self.dpy.is_null() {
                return false;
            }
            if self.shm.as_ref().is_some_and(|s| s.width == width && s.height == height) {
                return true;
            }
            self.free_shm();
            let Some(x) = libs() else {
                self.shm_failed = true;
                return false;
            };
            let (Some(query), Some(create), Some(attach)) = (x.xshm_query, x.xshm_create, x.xshm_attach) else {
                self.shm_failed = true;
                return false;
            };
            unsafe {
                if query(self.dpy) == 0 {
                    self.shm_failed = true;
                    return false;
                }
                let mut info = Box::new(XShmSegmentInfo { shmseg: 0, shmid: -1, shmaddr: null_mut(), read_only: 0 });
                let visual = (x.x_default_visual)(self.dpy, self.screen);
                let depth = (x.x_default_depth)(self.dpy, self.screen) as c_uint;
                let image = create(self.dpy, visual, depth, ZPIXMAP, null_mut(), info.as_mut(), width as c_uint, height as c_uint);
                if image.is_null() {
                    self.shm_failed = true;
                    return false;
                }
                let size = ((*image).bytes_per_line as usize).saturating_mul((*image).height as usize);
                let shmid = shmget(IPC_PRIVATE, size, IPC_CREAT | 0o600);
                if shmid < 0 {
                    if let Some(destroy) = (*image).destroy_image {
                        destroy(image);
                    }
                    self.shm_failed = true;
                    return false;
                }
                let addr = shmat(shmid, null(), 0);
                if addr.is_null() || addr == (-1isize as *mut c_void) {
                    shmctl(shmid, IPC_RMID, null_mut());
                    if let Some(destroy) = (*image).destroy_image {
                        destroy(image);
                    }
                    self.shm_failed = true;
                    return false;
                }
                info.shmid = shmid;
                info.shmaddr = addr.cast();
                (*image).data = info.shmaddr;
                if attach(self.dpy, info.as_mut()) == 0 {
                    shmdt(addr);
                    shmctl(shmid, IPC_RMID, null_mut());
                    if let Some(destroy) = (*image).destroy_image {
                        destroy(image);
                    }
                    self.shm_failed = true;
                    return false;
                }
                (x.x_sync)(self.dpy, 0);
                // 标记自动回收，进程退出后不残留 SysV SHM 段
                shmctl(shmid, IPC_RMID, null_mut());
                info.shmid = -1;
                self.shm = Some(ShmBuf { image, info, width, height });
                true
            }
        }
    }

    impl Drop for LinuxGrabber {
        fn drop(&mut self) {
            self.free_shm();
            if !self.dpy.is_null()
                && let Some(x) = libs()
            {
                unsafe { (x.x_close_display)(self.dpy) };
            }
        }
    }

    unsafe fn ximage_to_bgra(img: *const XImage) -> Option<Image> {
        let img = unsafe { &*img };
        if img.data.is_null() || img.width <= 0 || img.height <= 0 || img.bytes_per_line <= 0 {
            return None;
        }
        let (w, h) = (img.width as usize, img.height as usize);
        let stride = img.bytes_per_line as usize;
        let bpp = (img.bits_per_pixel / 8) as usize;
        if bpp < 3 || stride < w * bpp {
            return None;
        }
        let mut out = vec![0u8; w * h * 4];
        let src = img.data as *const u8;
        let fast_bgra = bpp == 4 && img.byte_order == 0 && img.red_mask == 0x00FF_0000 && img.green_mask == 0x0000_FF00 && img.blue_mask == 0x0000_00FF;
        if fast_bgra {
            for y in 0..h {
                let row = unsafe { std::slice::from_raw_parts(src.add(y * stride), w * 4) };
                let dst = &mut out[y * w * 4..(y + 1) * w * 4];
                dst.copy_from_slice(row);
                for px in dst.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        } else {
            let r_shift = img.red_mask.trailing_zeros();
            let g_shift = img.green_mask.trailing_zeros();
            let b_shift = img.blue_mask.trailing_zeros();
            for y in 0..h {
                let row = unsafe { std::slice::from_raw_parts(src.add(y * stride), w * bpp) };
                for x in 0..w {
                    let off = x * bpp;
                    let pixel = if bpp == 4 {
                        u32::from_ne_bytes([row[off], row[off + 1], row[off + 2], row[off + 3]]) as c_ulong
                    } else {
                        (row[off] as c_ulong) | ((row[off + 1] as c_ulong) << 8) | ((row[off + 2] as c_ulong) << 16)
                    };
                    let d = (y * w + x) * 4;
                    out[d] = ((pixel & img.blue_mask) >> b_shift) as u8;
                    out[d + 1] = ((pixel & img.green_mask) >> g_shift) as u8;
                    out[d + 2] = ((pixel & img.red_mask) >> r_shift) as u8;
                    out[d + 3] = 255;
                }
            }
        }
        Some(Image { width: w, height: h, data: out })
    }

    impl Grabber for LinuxGrabber {
        fn grab(&mut self, area: Area, _must: bool) -> Result<Option<Image>, String> {
            let Some(x) = libs() else {
                return Err("X11 not available".into());
            };
            if self.dpy.is_null() {
                return Err("Cannot open X11 display (check DISPLAY and Xorg session)".into());
            }
            if area.width <= 0 || area.height <= 0 {
                return Err("Invalid display area".into());
            }
            if self.ensure_shm(area.width, area.height)
                && let (Some(shm_get), Some(buf)) = (x.xshm_get, &self.shm)
            {
                let ok = unsafe { shm_get(self.dpy, self.root, buf.image, area.x, area.y, ALL_PLANES) };
                if ok != 0 {
                    return unsafe { ximage_to_bgra(buf.image) }
                        .map(Some)
                        .ok_or_else(|| "Unsupported X11 pixel format".into());
                }
                log::warn("linux", "XShmGetImage failed, falling back to XGetImage");
                self.shm_failed = true;
                self.free_shm();
            }
            unsafe {
                let img = (x.x_get_image)(
                    self.dpy,
                    self.root,
                    area.x,
                    area.y,
                    area.width as c_uint,
                    area.height as c_uint,
                    ALL_PLANES,
                    ZPIXMAP,
                );
                if img.is_null() {
                    return Err("XGetImage failed".into());
                }
                let out = ximage_to_bgra(img);
                if let Some(destroy) = (*img).destroy_image {
                    destroy(img);
                }
                out.map(Some).ok_or_else(|| "Unsupported X11 pixel format".into())
            }
        }
    }

    struct LinuxInjector {
        dpy: *mut Display,
        keys: BTreeSet<u32>,
        buttons: BTreeSet<u32>,
    }

    unsafe impl Send for LinuxInjector {}

    impl LinuxInjector {
        fn new() -> Self {
            let dpy = libs().map_or(null_mut(), |x| unsafe { (x.x_open_display)(null()) });
            Self { dpy, keys: BTreeSet::new(), buttons: BTreeSet::new() }
        }
    }

    impl Injector for LinuxInjector {
        fn move_to(&mut self, x_pos: i32, y_pos: i32) {
            if self.dpy.is_null() {
                return;
            }
            if let Some(x) = libs()
                && let Some(motion) = x.xtest_motion
            {
                unsafe {
                    motion(self.dpy, -1, x_pos, y_pos, 0);
                    (x.x_flush)(self.dpy);
                }
            }
        }

        fn button(&mut self, number: u8, down: bool) {
            if self.dpy.is_null() {
                return;
            }
            let xbtn: c_uint = match number {
                1 => 1,
                2 => 2,
                3 => 3,
                4 => 8,
                5 => 9,
                _ => return,
            };
            if down {
                self.buttons.insert(xbtn);
            } else {
                self.buttons.remove(&xbtn);
            }
            if let Some(x) = libs()
                && let Some(btn) = x.xtest_button
            {
                unsafe {
                    btn(self.dpy, xbtn, if down { 1 } else { 0 }, 0);
                    (x.x_flush)(self.dpy);
                }
            }
        }

        fn wheel(&mut self, dx: i32, dy: i32) {
            if self.dpy.is_null() {
                return;
            }
            let Some(x) = libs() else { return };
            let Some(btn) = x.xtest_button else { return };
            let click = |button: c_uint, amount: i32| {
                let steps = (amount.abs() / 120).clamp(1, 10);
                for _ in 0..steps {
                    unsafe {
                        btn(self.dpy, button, 1, 0);
                        btn(self.dpy, button, 0, 0);
                    }
                }
            };
            if dy > 0 {
                click(4, dy);
            } else if dy < 0 {
                click(5, dy);
            }
            if dx < 0 {
                click(6, dx);
            } else if dx > 0 {
                click(7, dx);
            }
            unsafe { (x.x_flush)(self.dpy) };
        }

        fn key(&mut self, code: u8, down: bool) {
            if self.dpy.is_null() {
                return;
            }
            let Some(sym) = vk_to_keysym(code) else { return };
            let Some(x) = libs() else { return };
            let Some(fake_key) = x.xtest_key else { return };
            let keycode = unsafe { (x.x_keysym_to_keycode)(self.dpy, sym as c_ulong) } as u32;
            if keycode == 0 {
                return;
            }
            if down {
                self.keys.insert(keycode);
            } else {
                self.keys.remove(&keycode);
            }
            unsafe {
                fake_key(self.dpy, keycode, if down { 1 } else { 0 }, 0);
                (x.x_flush)(self.dpy);
            }
        }

        fn release_all(&mut self) {
            if self.dpy.is_null() {
                return;
            }
            let Some(x) = libs() else { return };
            if let Some(fake_key) = x.xtest_key {
                for kc in std::mem::take(&mut self.keys) {
                    unsafe { fake_key(self.dpy, kc, 0, 0) };
                }
            }
            if let Some(btn) = x.xtest_button {
                for b in std::mem::take(&mut self.buttons) {
                    unsafe { btn(self.dpy, b, 0, 0) };
                }
            }
            unsafe { (x.x_flush)(self.dpy) };
        }
    }

    impl Drop for LinuxInjector {
        fn drop(&mut self) {
            self.release_all();
            if !self.dpy.is_null()
                && let Some(x) = libs()
            {
                unsafe { (x.x_close_display)(self.dpy) };
            }
        }
    }

    #[allow(dead_code)]
    const _: c_long = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_windows_vks_to_x11_keysyms() {
        assert_eq!(vk_to_keysym(b'A'), Some(b'a' as u32));
        assert_eq!(vk_to_keysym(b'5'), Some(b'5' as u32));
        assert_eq!(vk_to_keysym(0x0D), Some(0xFF0D)); // Enter
        assert_eq!(vk_to_keysym(0x1B), Some(0xFF1B)); // Esc
        assert_eq!(vk_to_keysym(0x25), Some(0xFF51)); // Left
        assert_eq!(vk_to_keysym(0xA2), Some(0xFFE3)); // Ctrl_L
        assert_eq!(vk_to_keysym(0x5B), Some(0xFFEB)); // Super_L
    }
}
