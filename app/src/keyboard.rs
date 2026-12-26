//! 看远程画面时接管键盘，让 Alt+Tab、Win 键等也发给对方；以及可自定义的全局快捷键。
use crate::Shortcut;
use crate::settings::ShortcutMod;
use std::collections::BTreeSet;

const CTRL: [u8; 3] = [0x11, 0xA2, 0xA3];
const ALT: [u8; 3] = [0x12, 0xA4, 0xA5];
const SHIFT: [u8; 3] = [0x10, 0xA0, 0xA1];
const SUPER: [u8; 2] = [0x5B, 0x5C];

/// 快捷键的叫法。
pub fn label(mods: ShortcutMod, key: &str) -> String {
    format!("{}{key}", mods.prefix())
}

#[derive(Debug, PartialEq)]
pub enum Route {
    /// 本机照常处理。
    Local,
    /// 发给对方。
    Remote,
    /// 谁也不发。
    Drop,
    Shortcut(Shortcut),
}

/// 决定每个按键的去向。
#[derive(Default)]
pub struct KeyFilter {
    active: bool,
    shortcut_mod: ShortcutMod,
    down: BTreeSet<u8>,
    eaten: BTreeSet<u8>,
    modifiers: BTreeSet<u8>,
}

impl KeyFilter {
    pub fn activate(&mut self, on: bool) {
        if self.active != on {
            self.down.clear();
            self.active = on;
        }
    }

    pub fn set_shortcut_mod(&mut self, mods: ShortcutMod) {
        self.shortcut_mod = mods;
    }

    fn chord_held(&self) -> bool {
        let held = |keys: &[u8]| keys.iter().any(|k| self.modifiers.contains(k));
        match self.shortcut_mod {
            ShortcutMod::CtrlAlt => held(&CTRL) && held(&ALT),
            ShortcutMod::CtrlShift => held(&CTRL) && held(&SHIFT),
            ShortcutMod::AltShift => held(&ALT) && held(&SHIFT),
            ShortcutMod::SuperAlt => held(&SUPER) && held(&ALT),
        }
    }

    pub fn route(&mut self, key: u8, down: bool) -> Route {
        let modifier = CTRL.contains(&key) || ALT.contains(&key) || SHIFT.contains(&key) || SUPER.contains(&key);
        if modifier && down {
            self.modifiers.insert(key); // 一直记着，按住修饰键连续换数字也有效
        } else if modifier {
            self.modifiers.remove(&key);
        }
        if self.eaten.contains(&key) {
            if !down {
                self.eaten.remove(&key);
            }
            return Route::Drop;
        }
        if !self.active {
            return Route::Local;
        }
        if down && !self.down.contains(&key) && self.chord_held() {
            let shortcut = match key {
                0x30..=0x39 => Some(Shortcut::Number(key - 0x30)),
                0x0D => Some(Shortcut::Full),
                0x25 | 0x27 => Some(Shortcut::NextScreen),
                _ => None,
            };
            if let Some(shortcut) = shortcut {
                self.eaten.insert(key);
                return Route::Shortcut(shortcut);
            }
        }
        if down {
            self.down.insert(key);
        } else if !self.down.remove(&key) {
            return Route::Local; // 接管之前按下的，松开也要让本机知道
        }
        Route::Remote
    }
}

#[cfg(target_os = "macos")]
pub use mac::{Hook, Shortcuts, start_shortcuts};
#[cfg(windows)]
pub use hook::{Hook, Shortcuts, start_shortcuts};

#[cfg(windows)]
mod hook {
    use super::*;
    use crate::viewer::Remote;
    use crate::{Event, Notify, lang::tf};
    use serde_json::json;
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
    use std::sync::Arc;

    const WM_REBIND: u32 = WM_APP + 1;

    fn win_mods(mods: ShortcutMod) -> HOT_KEY_MODIFIERS {
        let base = match mods {
            ShortcutMod::CtrlAlt => MOD_CONTROL | MOD_ALT,
            ShortcutMod::CtrlShift => MOD_CONTROL | MOD_SHIFT,
            ShortcutMod::AltShift => MOD_ALT | MOD_SHIFT,
            ShortcutMod::SuperAlt => MOD_WIN | MOD_ALT,
        };
        base | MOD_NOREPEAT
    }

    fn mod_to_u8(m: ShortcutMod) -> u8 {
        match m {
            ShortcutMod::CtrlAlt => 0,
            ShortcutMod::CtrlShift => 1,
            ShortcutMod::AltShift => 2,
            ShortcutMod::SuperAlt => 3,
        }
    }

    fn u8_to_mod(v: u8) -> ShortcutMod {
        match v {
            1 => ShortcutMod::CtrlShift,
            2 => ShortcutMod::AltShift,
            3 => ShortcutMod::SuperAlt,
            _ => ShortcutMod::CtrlAlt,
        }
    }

    struct State {
        filter: KeyFilter,
        remote: Option<Remote>,
        notify: Notify,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();

    unsafe extern "system" fn on_key(code: i32, kind: WPARAM, info: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let info = unsafe { &*(info.0 as *const KBDLLHOOKSTRUCT) };
            // 软件模拟出来的键放过，否则两台互相远程时会绕圈
            if !info.flags.contains(LLKHF_INJECTED)
                && let (Some(state), Ok(key)) = (STATE.get(), u8::try_from(info.vkCode))
            {
                let down = matches!(kind.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
                let mut state = state.lock().unwrap();
                match state.filter.route(key, down) {
                    Route::Local => {}
                    Route::Drop => return LRESULT(1),
                    Route::Remote => {
                        if let Some(remote) = &state.remote {
                            remote.send(json!({"k": [key, down]}));
                        }
                        return LRESULT(1);
                    }
                    Route::Shortcut(shortcut) => {
                        (state.notify)(Event::Shortcut(shortcut));
                        return LRESULT(1);
                    }
                }
            }
        }
        unsafe { CallNextHookEx(None, code, kind, info) }
    }

    fn pump(mut on_message: impl FnMut(&MSG)) {
        let mut message = MSG::default();
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            on_message(&message);
        }
    }

    pub struct Hook;

    impl Hook {
        pub fn start(notify: Notify) -> Self {
            let _ = STATE.set(Mutex::new(State { filter: KeyFilter::default(), remote: None, notify }));
            std::thread::spawn(|| unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0) {
                    Ok(_) => pump(|_| ()),
                    Err(error) => {
                        let state = STATE.get().unwrap().lock().unwrap();
                        (state.notify)(Event::Say(tf("无法接管键盘：{}", &[&error.message()])));
                    }
                }
            });
            Self
        }

        /// 远程窗口在最前面时传 Some，其他时候传 None。
        pub fn capture(&self, remote: Option<Remote>) {
            let mut state = STATE.get().unwrap().lock().unwrap();
            state.filter.activate(remote.is_some());
            state.remote = remote;
        }

        pub fn set_shortcut_mod(&self, mods: ShortcutMod) {
            let mut state = STATE.get().unwrap().lock().unwrap();
            state.filter.set_shortcut_mod(mods);
        }
    }

    pub struct Shortcuts {
        tid: Arc<AtomicU32>,
        want: Arc<AtomicU8>,
    }

    impl Shortcuts {
        pub fn set_mod(&self, mods: ShortcutMod) {
            self.want.store(mod_to_u8(mods), Ordering::SeqCst);
            let tid = self.tid.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_REBIND, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    fn bind_all(mods: ShortcutMod, notify: &Notify) {
        for number in 0..10u8 {
            unsafe {
                let _ = UnregisterHotKey(None, number as i32 + 1);
            }
        }
        let mut busy = vec![];
        let keys = win_mods(mods);
        for number in 0..10u8 {
            if unsafe { RegisterHotKey(None, number as i32 + 1, keys, 0x30 + number as u32) }.is_err() {
                busy.push(number);
            }
        }
        if let Some(number) = busy.first() {
            notify(Event::Say(tf("快捷键 {} 被其他软件占用", &[&label(mods, &number.to_string())])));
        }
    }

    /// 全局快捷键：修饰键+1 到 9 切电脑，修饰键+0 显示或隐藏悬浮条，支持运行期实时改键。
    pub fn start_shortcuts(notify: Notify, initial: ShortcutMod) -> Shortcuts {
        let tid = Arc::new(AtomicU32::new(0));
        let want = Arc::new(AtomicU8::new(mod_to_u8(initial)));
        let (t, w) = (tid.clone(), want.clone());
        std::thread::spawn(move || {
            let mut msg = MSG::default();
            unsafe {
                // 先初始化线程消息队列，避免 PostThreadMessageW 丢消息
                let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                t.store(GetCurrentThreadId(), Ordering::SeqCst);
            }
            bind_all(u8_to_mod(w.load(Ordering::SeqCst)), &notify);
            pump(|message| {
                if message.message == WM_HOTKEY {
                    notify(Event::Shortcut(Shortcut::Number(message.wParam.0 as u8 - 1)));
                } else if message.message == WM_REBIND {
                    bind_all(u8_to_mod(w.load(Ordering::SeqCst)), &notify);
                }
            });
        });
        Shortcuts { tid, want }
    }
}

/// 键码对照，以及 Mac 上接管键盘和全局快捷键的做法。对照表在哪个系统上都能测试。
#[cfg(any(target_os = "macos", test))]
pub mod mac {
    /// (Windows 键码, Mac 键码)。Win 键当作 Command，Alt 当作 Option。一边有重复时用排在前面的。
    #[rustfmt::skip]
    const CODES: [(u8, u16); 114] = [
        (0x41, 0x00), (0x53, 0x01), (0x44, 0x02), (0x46, 0x03), (0x48, 0x04), (0x47, 0x05), (0x5A, 0x06), (0x58, 0x07),
        (0x43, 0x08), (0x56, 0x09), (0x42, 0x0B), (0x51, 0x0C), (0x57, 0x0D), (0x45, 0x0E), (0x52, 0x0F), (0x59, 0x10),
        (0x54, 0x11), (0x31, 0x12), (0x32, 0x13), (0x33, 0x14), (0x34, 0x15), (0x36, 0x16), (0x35, 0x17), (0xBB, 0x18),
        (0x39, 0x19), (0x37, 0x1A), (0xBD, 0x1B), (0x38, 0x1C), (0x30, 0x1D), (0xDD, 0x1E), (0x4F, 0x1F), (0x55, 0x20),
        (0xDB, 0x21), (0x49, 0x22), (0x50, 0x23), (0x0D, 0x24), (0x4C, 0x25), (0x4A, 0x26), (0xDE, 0x27), (0x4B, 0x28),
        (0xBA, 0x29), (0xDC, 0x2A), (0xBC, 0x2B), (0xBF, 0x2C), (0x4E, 0x2D), (0x4D, 0x2E), (0xBE, 0x2F), (0x09, 0x30),
        (0x20, 0x31), (0xC0, 0x32), (0x08, 0x33), (0x1B, 0x35), (0x5C, 0x36), (0x5B, 0x37), (0xA0, 0x38), (0x14, 0x39),
        (0xA4, 0x3A), (0xA2, 0x3B), (0xA1, 0x3C), (0xA5, 0x3D), (0xA3, 0x3E), (0x10, 0x38), (0x11, 0x3B), (0x12, 0x3A),
        (0x80, 0x40), (0x6E, 0x41), (0x6A, 0x43), (0x6B, 0x45), (0x90, 0x47), (0x6F, 0x4B), (0x0D, 0x4C), (0x6D, 0x4E),
        (0x81, 0x4F), (0x82, 0x50), (0x60, 0x52), (0x61, 0x53), (0x62, 0x54), (0x63, 0x55), (0x64, 0x56), (0x65, 0x57),
        (0x66, 0x58), (0x67, 0x59), (0x83, 0x5A), (0x68, 0x5B), (0x69, 0x5C), (0x74, 0x60), (0x75, 0x61), (0x76, 0x62),
        (0x72, 0x63), (0x77, 0x64), (0x78, 0x65), (0x7A, 0x67), (0x7C, 0x69), (0x7F, 0x6A), (0x7D, 0x6B), (0x79, 0x6D),
        (0x7B, 0x6F), (0x7E, 0x71), (0x2D, 0x72), (0x24, 0x73), (0x21, 0x74), (0x2E, 0x75), (0x73, 0x76), (0x23, 0x77),
        (0x71, 0x78), (0x22, 0x79), (0x70, 0x7A), (0x25, 0x7B), (0x27, 0x7C), (0x28, 0x7D), (0x26, 0x7E), (0xE2, 0x0A),
        (0x5D, 0x6E), (0x6C, 0x41),
    ];

    /// 修饰键：(Mac 键码, 通用标记, 区分左右的标记)。
    pub const MODIFIERS: [(u16, u64, u64); 8] = [
        (0x38, 0x2_0000, 0x2),
        (0x3C, 0x2_0000, 0x4),
        (0x3B, 0x4_0000, 0x1),
        (0x3E, 0x4_0000, 0x2000),
        (0x3A, 0x8_0000, 0x20),
        (0x3D, 0x8_0000, 0x40),
        (0x37, 0x10_0000, 0x8),
        (0x36, 0x10_0000, 0x10),
    ];

    pub fn code_of(key: u8) -> Option<u16> {
        CODES.iter().find(|c| c.0 == key).map(|c| c.1)
    }

    pub fn key_of(code: u16) -> Option<u8> {
        CODES.iter().find(|c| c.1 == code).map(|c| c.0)
    }

    #[cfg(target_os = "macos")]
    pub use system::{Hook, Shortcuts, start_shortcuts};

    #[cfg(target_os = "macos")]
    mod system {
        use super::super::{KeyFilter, Route, label};
        use super::*;
        use crate::settings::ShortcutMod;
        use crate::viewer::Remote;
        use crate::{Event, Notify, Shortcut, lang::tf};
        use block2::RcBlock;
        use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};
        use objc2_core_graphics::{CGEvent, CGEventField};
        use serde_json::json;
        use std::ffi::c_void;
        use std::ptr::{NonNull, null_mut};
        use std::sync::{Arc, Mutex};

        struct State {
            filter: KeyFilter,
            remote: Option<Remote>,
            notify: Notify,
        }

        impl State {
            /// 返回 true 表示本机不要再处理这个键。
            fn handle(&mut self, key: u8, down: bool) -> bool {
                match self.filter.route(key, down) {
                    Route::Local => false,
                    Route::Drop => true,
                    Route::Remote => {
                        if let Some(remote) = &self.remote {
                            remote.send(json!({"k": [key, down]}));
                        }
                        true
                    }
                    Route::Shortcut(shortcut) => {
                        (self.notify)(Event::Shortcut(shortcut));
                        true
                    }
                }
            }

            fn event(&mut self, event: &NSEvent) -> bool {
                // 自己模拟出来的键放过，否则两台互相远程时会绕圈
                let source = event.CGEvent().map(|e| CGEvent::integer_value_field(Some(&e), CGEventField::EventSourceUnixProcessID));
                if source == Some(std::process::id() as i64) {
                    return false;
                }
                let code = event.keyCode();
                let Some(key) = key_of(code) else { return self.remote.is_some() };
                if event.r#type() != NSEventType::FlagsChanged {
                    return self.handle(key, event.r#type() == NSEventType::KeyDown);
                }
                if key == 0x14 {
                    return self.handle(key, true) | self.handle(key, false); // 大写锁定只在变化时来一声
                }
                let Some((_, general, exact)) = MODIFIERS.iter().find(|m| m.0 == code) else { return false };
                let flags = event.modifierFlags().0 as u64;
                let sided = MODIFIERS.iter().any(|m| flags & m.2 != 0);
                let down = flags & if sided { *exact } else { *general } != 0;
                if !down && matches!(key, 0x5B | 0x5C) {
                    // 按着 Command 时，系统有时不报告其他键松开了
                    for stuck in self.filter.down.clone().into_iter().filter(|k| code_of(*k).is_none_or(|c| MODIFIERS.iter().all(|m| m.0 != c))) {
                        self.handle(stuck, false);
                    }
                }
                self.handle(key, down)
            }
        }

        /// 只看得到发给本软件的按键，所以不需要额外权限。Command+Tab 等由系统先处理，不会发给对方。
        pub struct Hook(Arc<Mutex<State>>);

        impl Hook {
            /// 要在主线程调用。
            pub fn start(notify: Notify) -> Self {
                let state = Arc::new(Mutex::new(State { filter: KeyFilter::default(), remote: None, notify }));
                let shared = state.clone();
                let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
                    let taken = shared.lock().unwrap().event(unsafe { event.as_ref() });
                    if taken { null_mut() } else { event.as_ptr() }
                });
                let mask = NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
                // 软件开着就一直需要，所以不取消
                std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) });
                Self(state)
            }

            /// 远程窗口在最前面时传 Some，其他时候传 None。
            pub fn capture(&self, remote: Option<Remote>) {
                let mut state = self.0.lock().unwrap();
                state.filter.activate(remote.is_some());
                state.remote = remote;
            }

            pub fn set_shortcut_mod(&self, mods: ShortcutMod) {
                self.0.lock().unwrap().filter.set_shortcut_mod(mods);
            }
        }

        // ---- 全局快捷键：Carbon 的老接口，不需要权限 ----
        #[repr(C)]
        struct HotKeyId {
            signature: u32,
            id: u32,
        }

        #[repr(C)]
        struct EventKind {
            class: u32,
            kind: u32,
        }

        type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

        #[link(name = "Carbon", kind = "framework")]
        unsafe extern "C" {
            fn GetEventDispatcherTarget() -> *mut c_void;
            fn InstallEventHandler(target: *mut c_void, handler: Handler, count: usize, kinds: *const EventKind, data: *mut c_void, out: *mut *mut c_void) -> i32;
            fn RegisterEventHotKey(code: u32, modifiers: u32, id: HotKeyId, target: *mut c_void, options: u32, out: *mut *mut c_void) -> i32;
            fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
            fn GetEventParameter(event: *mut c_void, name: u32, kind: u32, actual: *mut u32, size: usize, actual_size: *mut usize, data: *mut c_void) -> i32;
        }

        const fn four(text: &[u8; 4]) -> u32 {
            u32::from_be_bytes(*text)
        }

        fn carbon_mods(mods: ShortcutMod) -> u32 {
            // Carbon: cmdKey=0x0100, shiftKey=0x0200, optionKey=0x0800, controlKey=0x1000
            match mods {
                ShortcutMod::CtrlAlt => 0x1800,
                ShortcutMod::CtrlShift => 0x1200,
                ShortcutMod::AltShift => 0x0A00,
                ShortcutMod::SuperAlt => 0x0900,
            }
        }

        extern "C" fn on_hot_key(_: *mut c_void, event: *mut c_void, data: *mut c_void) -> i32 {
            let mut id = HotKeyId { signature: 0, id: 0 };
            let size = size_of::<HotKeyId>();
            let read = unsafe {
                GetEventParameter(event, four(b"----"), four(b"hkid"), null_mut(), size, null_mut(), (&raw mut id).cast())
            };
            if read == 0 && id.signature == four(b"SFlp") && id.id < 10 {
                let notify = unsafe { &*(data as *const Notify) };
                notify(Event::Shortcut(Shortcut::Number(id.id as u8)));
            }
            0
        }

        pub struct Shortcuts {
            notify: Notify,
            handles: Mutex<Vec<usize>>,
        }

        impl Shortcuts {
            pub fn set_mod(&self, mods: ShortcutMod) {
                let mut guard = self.handles.lock().unwrap();
                for ptr in guard.drain(..) {
                    if ptr != 0 {
                        unsafe {
                            UnregisterEventHotKey(ptr as *mut c_void);
                        }
                    }
                }
                let mut busy = None;
                let mask = carbon_mods(mods);
                unsafe {
                    let target = GetEventDispatcherTarget();
                    for number in (0..10u8).rev() {
                        let code = code_of(0x30 + number).unwrap_or_default() as u32;
                        let id = HotKeyId { signature: four(b"SFlp"), id: number as u32 };
                        let mut key = null_mut();
                        if RegisterEventHotKey(code, mask, id, target, 0, &mut key) != 0 {
                            busy = Some(number);
                        } else if !key.is_null() {
                            guard.push(key as usize);
                        }
                    }
                }
                if let Some(number) = busy {
                    (self.notify)(Event::Say(tf("快捷键 {} 被其他软件占用", &[&label(mods, &number.to_string())])));
                }
            }
        }

        /// 全局快捷键：1 到 9 切电脑，0 显示或隐藏悬浮条。要在主线程调用。
        pub fn start_shortcuts(notify: Notify, initial: ShortcutMod) -> Shortcuts {
            let data = Box::into_raw(Box::new(notify.clone())).cast(); // 一直要用，不释放
            let kind = EventKind { class: four(b"keyb"), kind: 5 };
            unsafe {
                let target = GetEventDispatcherTarget();
                InstallEventHandler(target, on_hot_key, 1, &kind, data, null_mut());
            }
            let s = Shortcuts { notify, handles: Mutex::new(Vec::new()) };
            s.set_mod(initial);
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_codes_go_both_ways() {
        use mac::{code_of, key_of};
        assert_eq!((code_of(b'A'), code_of(b'0'), key_of(0x7E)), (Some(0), Some(0x1D), Some(0x26)));
        for key in (0x30..=0x39).chain(0x41..=0x5A).chain(0x70..=0x83).chain(0x60..=0x69) {
            assert_eq!(key_of(code_of(key).unwrap()), Some(key), "{key:x}");
        }
        assert_eq!((key_of(0x37), key_of(0x3A), key_of(0x3B)), (Some(0x5B), Some(0xA4), Some(0xA2)));
    }

    #[test]
    fn routes() {
        let mut keys = KeyFilter::default();
        assert_eq!(keys.route(65, true), Route::Local); // 没在看远程
        keys.activate(true);
        assert_eq!(keys.route(65, false), Route::Local); // 之前按下的键，松开归本机
        assert_eq!((keys.route(0xA2, true), keys.route(0xA4, true)), (Route::Remote, Route::Remote));
        assert_eq!(keys.route(0x32, true), Route::Shortcut(Shortcut::Number(2)));
        assert_eq!(keys.route(0x32, true), Route::Drop); // 按住不放不会重复切换
        keys.activate(false);
        assert_eq!((keys.route(0x32, false), keys.route(0x33, true)), (Route::Drop, Route::Local));
        keys.activate(true);
        assert_eq!(keys.route(0x34, true), Route::Shortcut(Shortcut::Number(4))); // 一直按着 Ctrl+Alt
        assert_eq!(keys.route(0x0D, true), Route::Shortcut(Shortcut::Full));
        assert_eq!((keys.route(65, true), keys.route(65, true), keys.route(65, false)), (Route::Remote, Route::Remote, Route::Remote));
        // 自定义快捷键组合（Ctrl+Shift）
        keys.set_shortcut_mod(ShortcutMod::CtrlShift);
        assert_eq!(keys.route(0xA4, false), Route::Local); // Alt 是在上次激活前按下的，松开归本机
        assert_eq!(keys.route(0xA0, true), Route::Remote);
        assert_eq!(keys.route(0x35, true), Route::Shortcut(Shortcut::Number(5)));
    }
}
