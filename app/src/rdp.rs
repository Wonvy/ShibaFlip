//! 原生 RDP（远程桌面协议）快捷接入：在任意电脑的「远程地址」填入 rdp://localhost:3393 或 rdp://用户名@主机:端口，
//! 点击卡片或悬浮条即可跳过系统配置弹窗直接连入，自动复用 Windows 凭据管理器里保存的密码，并遵循该电脑的窗口/全屏设置。
use crate::{Event, Notify, log};
use std::collections::{BTreeMap, HashMap};
#[cfg(windows)]
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdpTarget {
    pub address: String,
    pub user: Option<String>,
}

/// 解析 `rdp://[user@]host[:port]`；拒绝包含换行或控制字符的非法输入。
pub fn parse(raw: &str) -> Option<RdpTarget> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("rdp://")
        .or_else(|| trimmed.strip_prefix("RDP://"))?
        .trim_end_matches('/');
    if rest.is_empty() || rest.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    let (user, address) = match rest.rsplit_once('@') {
        Some((u, host)) if !u.is_empty() && !host.is_empty() => (Some(u.to_string()), host.to_string()),
        Some(_) => return None,
        None => (None, rest.to_string()),
    };
    if address.contains(char::is_whitespace) {
        return None;
    }
    Some(RdpTarget { address, user })
}

/// 生成标准 .rdp 连接配置（启用剪贴板、本地音频、动态分辨率与已保存凭据免弹窗直连）。
pub fn build_rdp_file(target: &RdpTarget, full: bool, size: (u32, u32)) -> String {
    let mut lines = vec![
        format!("full address:s:{}", target.address),
        format!("screen mode id:i:{}", if full { 2 } else { 1 }),
        format!("desktopwidth:i:{}", size.0.clamp(800, 3840)),
        format!("desktopheight:i:{}", size.1.clamp(600, 2160)),
        "smart sizing:i:1".to_string(),
        "dynamic resolution:i:1".to_string(),
        "redirectclipboard:i:1".to_string(),
        "audiomode:i:0".to_string(),
        "prompt for credentials:i:0".to_string(),
        "enablecredsspsupport:i:1".to_string(),
        "authentication level:i:0".to_string(),
        "displayconnectionbar:i:1".to_string(),
        "pinconnectionbar:i:0".to_string(),
    ];
    if let Some(user) = &target.user {
        lines.push(format!("username:s:{user}"));
    }
    lines.join("\r\n") + "\r\n"
}

/// 探测 RDP 目标的 TCP 端口是否可达（未写端口时默认 3389）。
pub fn probe_address(address: &str, timeout: Duration) -> bool {
    let host_port = if address.contains(':') && (!address.starts_with('[') || address.contains("]:")) {
        address.to_string()
    } else {
        format!("{address}:3389")
    };
    let Ok(addrs) = host_port.to_socket_addrs() else {
        return false;
    };
    for addr in addrs.take(2) {
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return true;
        }
    }
    false
}

/// 后台定期对配置了 `rdp://` 的节点做轻量 TCP 端口探测，断线/关机时及时在界面标红。
pub struct Probe {
    targets: Arc<Mutex<BTreeMap<String, String>>>,
    stopping: Arc<AtomicBool>,
    wake: Arc<(Mutex<u64>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl Probe {
    pub fn start(notify: Notify) -> Self {
        let targets: Arc<Mutex<BTreeMap<String, String>>> = Arc::new(Mutex::new(BTreeMap::new()));
        let stopping = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(0u64), Condvar::new()));
        let (t, s, w) = (targets.clone(), stopping.clone(), wake.clone());
        let handle = thread::spawn(move || {
            let mut last: Option<BTreeMap<String, bool>> = None;
            let mut last_gen = 0u64;
            while !s.load(Ordering::SeqCst) {
                let snap = t.lock().unwrap().clone();
                if snap.is_empty() {
                    if last.as_ref().is_some_and(|m| !m.is_empty()) {
                        last = Some(BTreeMap::new());
                        notify(Event::RdpStatus(BTreeMap::new()));
                    }
                } else {
                    let mut status = BTreeMap::new();
                    for (side, addr) in &snap {
                        if s.load(Ordering::SeqCst) {
                            return;
                        }
                        status.insert(side.clone(), probe_address(addr, Duration::from_millis(850)));
                    }
                    if last.as_ref() != Some(&status) {
                        last = Some(status.clone());
                        notify(Event::RdpStatus(status));
                    }
                }
                let (lock, cv) = &*w;
                let g = lock.lock().unwrap();
                let wait = if snap.is_empty() { Duration::from_secs(60) } else { Duration::from_secs(5) };
                let (g2, _) = cv.wait_timeout_while(g, wait, |cur| *cur == last_gen && !s.load(Ordering::SeqCst)).unwrap();
                last_gen = *g2;
                drop(g2);
            }
        });
        Self { targets, stopping, wake, handle: Some(handle) }
    }

    pub fn set_targets(&self, map: BTreeMap<String, String>) {
        let mut guard = self.targets.lock().unwrap();
        if *guard == map {
            return;
        }
        *guard = map;
        drop(guard);
        let (lock, cv) = &*self.wake;
        *lock.lock().unwrap() += 1;
        cv.notify_all();
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.wake;
        *lock.lock().unwrap() += 1;
        cv.notify_all();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[derive(Default)]
pub struct Sessions {
    running: HashMap<String, Child>,
    active: Option<String>,
}

impl Sessions {
    pub fn active(&mut self) -> Option<String> {
        let side = self.active.clone()?;
        if self.is_open(&side) {
            Some(side)
        } else {
            self.active = None;
            None
        }
    }

    pub fn is_open(&mut self, side: &str) -> bool {
        let alive = self.running.get_mut(side).is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !alive {
            self.running.remove(side);
            if self.active.as_deref() == Some(side) {
                self.active = None;
            }
        }
        alive
    }

    /// 最小化/隐藏正在显示的 RDP 窗口（保持后台连接不断开，下次点击秒恢复）。
    pub fn hide_all(&mut self) {
        #[cfg(windows)]
        {
            for child in self.running.values() {
                minimize_pid(child.id());
            }
        }
        self.active = None;
    }

    pub fn close(&mut self, side: &str) -> bool {
        if self.active.as_deref() == Some(side) {
            self.active = None;
        }
        if let Some(mut child) = self.running.remove(side) {
            let _ = child.kill();
            let _ = child.wait();
            log::info("rdp", format!("closed RDP session for {side}"));
            return true;
        }
        false
    }

    /// 打开或唤起该电脑的 RDP 会话；如果已经处于当前显示状态则最小化隐藏（切换效果）。
    pub fn open(&mut self, side: &str, target: &RdpTarget, full: bool, size: (u32, u32)) -> Result<bool, String> {
        // 如果点击的就是当前正显示的 RDP 窗口，则一键最小化隐藏
        if self.active.as_deref() == Some(side) && self.is_open(side) {
            self.hide_all();
            return Ok(false);
        }
        // 切到这台 RDP 前先最小化其他已打开的 RDP 窗口
        #[cfg(windows)]
        for (other, child) in &self.running {
            if other != side {
                minimize_pid(child.id());
            }
        }
        if let Some(child) = self.running.get_mut(side) {
            if matches!(child.try_wait(), Ok(None)) {
                #[cfg(windows)]
                focus_pid(child.id());
                self.active = Some(side.to_string());
                return Ok(true);
            }
            self.running.remove(side);
        }

        log::info("rdp", format!("launching RDP for {side} -> {} (full={full})", target.address));

        #[cfg(windows)]
        {
            let dir = std::env::temp_dir().join("ShibaFlip");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("rdp-{side}.rdp"));
            fs::write(&path, build_rdp_file(target, full, size)).map_err(|e| e.to_string())?;
            let child = std::process::Command::new("mstsc.exe")
                .arg(&path)
                .spawn()
                .map_err(|e| format!("mstsc.exe failed: {e}"))?;
            self.running.insert(side.to_string(), child);
            self.active = Some(side.to_string());
            Ok(true)
        }

        #[cfg(target_os = "macos")]
        {
            let _ = (full, size);
            let mut url = format!("rdp://full%20address=s:{}", target.address);
            if let Some(user) = &target.user {
                url.push_str(&format!("&username=s:{user}"));
            }
            std::process::Command::new("/usr/bin/open")
                .arg(&url)
                .spawn()
                .map_err(|e| format!("open rdp:// failed: {e}"))?;
            self.active = Some(side.to_string());
            Ok(true)
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            for bin in ["xfreerdp3", "xfreerdp"] {
                let mut cmd = std::process::Command::new(bin);
                cmd.arg(format!("/v:{}", target.address))
                    .arg("/dynamic-resolution")
                    .arg("+clipboard")
                    .arg("/cert:ignore");
                if full {
                    cmd.arg("/f");
                } else {
                    cmd.arg(format!("/size:{}x{}", size.0, size.1));
                }
                if let Some(user) = &target.user {
                    cmd.arg(format!("/u:{user}"));
                }
                if let Ok(child) = cmd.spawn() {
                    self.running.insert(side.to_string(), child);
                    self.active = Some(side.to_string());
                    return Ok(true);
                }
            }
            if let Ok(child) = std::process::Command::new("remmina")
                .arg("-c")
                .arg(format!("rdp://{}", target.address))
                .spawn()
            {
                self.running.insert(side.to_string(), child);
                self.active = Some(side.to_string());
                return Ok(true);
            }
            Err("No RDP client found (install freerdp or remmina)".into())
        }
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        // 退出 ShibaFlip 时不强杀用户正在用的独立 RDP 会话，只清理临时句柄
        self.running.clear();
        self.active = None;
    }
}

#[cfg(windows)]
fn focus_pid(target_pid: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let wanted = lparam.0 as u32;
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == wanted && IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(target_pid as isize));
    }
}

#[cfg(windows)]
fn minimize_pid(target_pid: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SW_MINIMIZE, ShowWindow,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let wanted = lparam.0 as u32;
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == wanted && IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(target_pid as isize));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rdp_urls_and_builds_profile() {
        let a = parse("rdp://wavae@localhost:3393").unwrap();
        assert_eq!(a, RdpTarget { address: "localhost:3393".into(), user: Some("wavae".into()) });
        let body = build_rdp_file(&a, false, (1280, 760));
        assert!(body.contains("full address:s:localhost:3393"));
        assert!(body.contains("username:s:wavae"));
        assert!(body.contains("screen mode id:i:1"));
        assert!(body.contains("prompt for credentials:i:0"));

        let b = parse("rdp://10.0.0.50:3389").unwrap();
        assert_eq!(b, RdpTarget { address: "10.0.0.50:3389".into(), user: None });
        assert!(parse("https://example.com").is_none());
        assert!(parse("rdp://bad\nhost").is_none());
    }

    #[test]
    fn probes_tcp_reachability_accurately() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let text = format!("127.0.0.1:{}", addr.port());
        assert!(probe_address(&text, Duration::from_millis(500)));
        drop(listener);
        assert!(!probe_address(&text, Duration::from_millis(300)));
    }
}
