//! 系统托盘图标与右键菜单：Windows 使用原生 Win32 Shell_NotifyIconW（零额外依赖）。
#[cfg(not(windows))]
use crate::Notify;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    ShowMain,
    ShowBar,
    HideBar,
    SetResolution(String, u32, u32),
    OpenSetup,
    Quit,
}

#[cfg(windows)]
pub use win::Tray;

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn start(_notify: Notify) -> Self {
        Self
    }
}

#[cfg(windows)]
mod win {
    use super::TrayAction;
    use crate::lang::t;
    use crate::{Event, Notify, log};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::mpsc::channel;
    use std::thread::{self, JoinHandle};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::PCWSTR;

    const WM_TRAY: u32 = WM_APP + 0x42;
    const CMD_MAIN: usize = 1001;
    const CMD_SHOW_BAR: usize = 1002;
    const CMD_HIDE_BAR: usize = 1005;
    const CMD_SETUP: usize = 1003;
    const CMD_QUIT: usize = 1004;
    const CMD_RES_BASE: usize = 2000;

    struct TrayState {
        notify: Notify,
        taskbar_msg: u32,
        icon: HICON,
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn add_icon(hwnd: HWND, icon: HICON) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        let tip = wide("ShibaFlip");
        let n = tip.len().min(nid.szTip.len());
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    unsafe fn remove_icon(hwnd: HWND) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    unsafe fn show_menu(hwnd: HWND, notify: &Notify) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let m_main = wide(t("主窗口"));
            let m_show_bar = wide(t("显示悬浮条"));
            let m_hide_bar = wide(t("隐藏悬浮条"));
            let m_setup = wide(t("设置"));
            let m_quit = wide(t("退出"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_MAIN, PCWSTR(m_main.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW_BAR, PCWSTR(m_show_bar.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING, CMD_HIDE_BAR, PCWSTR(m_hide_bar.as_ptr()));

            // 本机显示器分辨率快速切换子菜单（方便录屏一键切 1080p / 原分辨率）
            let displays = crate::display::list();
            let mut res_entries: Vec<(String, u32, u32)> = Vec::new();
            let mut sub_menu: Option<HMENU> = None;
            if !displays.is_empty()
                && let Ok(sub) = CreatePopupMenu()
            {
                let multi = displays.len() > 1;
                for (di, disp) in displays.iter().enumerate() {
                    if multi {
                        if di > 0 {
                            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                        }
                        let hdr = wide(&format!("{} ({})", disp.label, disp.current.label()));
                        let _ = AppendMenuW(sub, MF_STRING | MF_GRAYED, 0, PCWSTR(hdr.as_ptr()));
                    }
                    for mode in crate::display::quick_modes(disp) {
                        let cmd_id = CMD_RES_BASE + res_entries.len();
                        let active = mode.width == disp.current.width && mode.height == disp.current.height;
                        let flags = if active { MF_STRING | MF_CHECKED } else { MF_STRING };
                        let text = wide(&mode.detail());
                        let _ = AppendMenuW(sub, flags, cmd_id, PCWSTR(text.as_ptr()));
                        res_entries.push((disp.id.clone(), mode.width, mode.height));
                    }
                }
                if !res_entries.is_empty() {
                    let m_res = wide(t("显示器分辨率"));
                    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(m_res.as_ptr()));
                    sub_menu = Some(sub);
                } else {
                    let _ = DestroyMenu(sub);
                }
            }

            let _ = AppendMenuW(menu, MF_STRING, CMD_SETUP, PCWSTR(m_setup.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(m_quit.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            let _ = sub_menu; // DestroyMenu 会递归释放已挂载的子菜单

            let id = cmd.0 as usize;
            let action = match id {
                CMD_MAIN => Some(TrayAction::ShowMain),
                CMD_SHOW_BAR => Some(TrayAction::ShowBar),
                CMD_HIDE_BAR => Some(TrayAction::HideBar),
                CMD_SETUP => Some(TrayAction::OpenSetup),
                CMD_QUIT => Some(TrayAction::Quit),
                _ if id >= CMD_RES_BASE => res_entries
                    .get(id - CMD_RES_BASE)
                    .map(|(disp, w, h)| TrayAction::SetResolution(disp.clone(), *w, *h)),
                _ => None,
            };
            if let Some(action) = action {
                notify(Event::Tray(action));
            }
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayState;
        if !ptr.is_null() {
            let state = unsafe { &*ptr };
            if msg == WM_TRAY {
                let event = (lparam.0 as u32) & 0xFFFF;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        (state.notify)(Event::Tray(TrayAction::ShowMain));
                        return LRESULT(0);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        unsafe { show_menu(hwnd, &state.notify) };
                        return LRESULT(0);
                    }
                    _ => {}
                }
            } else if state.taskbar_msg != 0 && msg == state.taskbar_msg {
                // Explorer 重启后自动恢复托盘图标
                unsafe { add_icon(hwnd, state.icon) };
                return LRESULT(0);
            } else if msg == WM_DESTROY {
                unsafe {
                    remove_icon(hwnd);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub struct Tray {
        hwnd: AtomicIsize,
        handle: Option<JoinHandle<()>>,
    }

    impl Tray {
        pub fn start(notify: Notify) -> Self {
            let (tx, rx) = channel();
            let handle = thread::spawn(move || unsafe {
                let hmod = match GetModuleHandleW(None) {
                    Ok(h) => h,
                    Err(_) => {
                        let _ = tx.send(0isize);
                        return;
                    }
                };
                let hinst = HINSTANCE(hmod.0);
                let class_name = wide("ShibaFlipTrayClass");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wnd_proc),
                    hInstance: hinst,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                let Ok(hwnd) = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR::null(),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinst),
                    None,
                ) else {
                    log::warn("tray", "CreateWindowExW failed");
                    let _ = tx.send(0isize);
                    return;
                };
                // 加载 build.rs 打包的 EXE 资源图标（ID 1），失败回退系统图标
                let icon = LoadImageW(Some(hinst), PCWSTR(1usize as *const u16), IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR)
                    .ok()
                    .map(|h| HICON(h.0))
                    .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
                    .unwrap_or_default();
                let taskbar_msg = RegisterWindowMessageW(PCWSTR(wide("TaskbarCreated").as_ptr()));
                let state = Box::into_raw(Box::new(TrayState { notify, taskbar_msg, icon }));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
                add_icon(hwnd, icon);
                let _ = tx.send(hwnd.0 as isize);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
            let hwnd = rx.recv().unwrap_or(0);
            Self { hwnd: AtomicIsize::new(hwnd), handle: Some(handle) }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            let raw = self.hwnd.swap(0, Ordering::SeqCst);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}
