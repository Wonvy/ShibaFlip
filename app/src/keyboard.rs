//! 看远程画面时接管键盘，让 Alt+Tab、Win 键等也发给对方；以及平时的全局快捷键。
use crate::Shortcut;
use std::collections::BTreeSet;

const CTRL: [u8; 3] = [0x11, 0xA2, 0xA3];
const ALT: [u8; 3] = [0x12, 0xA4, 0xA5];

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

    pub fn route(&mut self, key: u8, down: bool) -> Route {
        let modifier = CTRL.contains(&key) || ALT.contains(&key);
        if modifier && down {
            self.modifiers.insert(key); // 一直记着，按住 Ctrl+Alt 连续换数字也有效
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
        let held = |keys: &[u8]| keys.iter().any(|k| self.modifiers.contains(k));
        if down && !self.down.contains(&key) && held(&CTRL) && held(&ALT) {
            let shortcut = match key {
                0x30..=0x39 => Some(Shortcut::Number(key - 0x30)),
                0x0D => Some(Shortcut::Full),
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

#[cfg(windows)]
pub use hook::{Hook, start_shortcuts};

#[cfg(windows)]
mod hook {
    use super::*;
    use crate::viewer::Remote;
    use crate::{Event, Notify, settings::side_id};
    use serde_json::json;
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey};
    use windows::Win32::UI::WindowsAndMessaging::*;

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
                        (state.notify)(Event::Say(format!("无法接管键盘：{}", error.message())));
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
    }

    /// Ctrl+Alt+1 到 9 切换电脑，Ctrl+Alt+0 显示或隐藏悬浮条。
    pub fn start_shortcuts(notify: Notify) {
        std::thread::spawn(move || {
            let mut busy = vec![];
            for number in 0..10u8 {
                let keys = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
                if unsafe { RegisterHotKey(None, number as i32 + 1, keys, 0x30 + number as u32) }.is_err() {
                    busy.push(number);
                }
            }
            if let Some(number) = busy.first() {
                let what = if *number == 0 { "显示悬浮条".to_string() } else { format!("切到 {}", side_id(*number as usize - 1)) };
                notify(Event::Say(format!("快捷键 Ctrl+Alt+{number}（{what}）被其他软件占用")));
            }
            pump(|message| {
                if message.message == WM_HOTKEY {
                    notify(Event::Shortcut(Shortcut::Number(message.wParam.0 as u8 - 1)));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
