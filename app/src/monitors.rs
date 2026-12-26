//! 通过 DDC/CI 读取和切换显示器的输入接口。
use crate::lang::{t, tf};
use std::collections::BTreeMap;

pub fn input_name(value: u8) -> String {
    let name = match value {
        0x01 => "VGA 1",
        0x02 => "VGA 2",
        0x03 => "DVI 1",
        0x04 => "DVI 2",
        0x0F => "DisplayPort 1",
        0x10 => "DisplayPort 2",
        0x11 => "HDMI 1",
        0x12 => "HDMI 2",
        0x1B => "USB-C",
        _ => return tf("接口 {}", &[&value]),
    };
    name.to_string()
}

/// 显示器不肯说自己有哪些接口时，列出常见的。
pub const COMMON: [u8; 9] = [0x01, 0x02, 0x03, 0x04, 0x0F, 0x10, 0x11, 0x12, 0x1B];

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub key: String,
    pub name: String,
    /// None 表示不支持 DDC/CI，或在显示器菜单里关掉了。
    pub current: Option<u8>,
    pub inputs: Vec<u8>,
}

/// 从能力说明里取出 vcp(... 60(0F 11 12) ...) 这一段。
pub fn parse_inputs(capabilities: &str) -> Vec<u8> {
    let lower = capabilities.to_ascii_lowercase();
    let Some(start) = lower.find("vcp").map(|i| i + 3) else { return vec![] };
    let Some(open) = lower[start..].find('(').filter(|i| lower[start..start + i].trim().is_empty()) else { return vec![] };
    // 只在最外层找 60，避免误认其他功能括号里的数值
    let (body, mut depth, mut token) = (&lower[start + open + 1..], 0, String::new());
    for (i, c) in body.char_indices() {
        match c {
            '(' => {
                if depth == 0 && token.ends_with("60") && token.len() % 2 == 0 {
                    let list: String = body[i + 1..].chars().take_while(|c| *c != ')').filter(|c| !c.is_whitespace()).collect();
                    return (0..list.len() / 2).filter_map(|n| u8::from_str_radix(list.get(n * 2..n * 2 + 2)?, 16).ok()).collect();
                }
                depth += 1;
                token.clear();
            }
            ')' if depth == 0 => break,
            ')' => {
                depth -= 1;
                token.clear();
            }
            _ if depth == 0 && c.is_whitespace() => token.clear(),
            _ if depth == 0 => token.push(c),
            _ => {}
        }
    }
    vec![]
}

pub trait Monitors: Send + Sync {
    fn scan(&self) -> Result<Vec<Monitor>, String>;
    /// 返回没有切换成功的显示器名称。
    fn apply(&self, targets: &BTreeMap<String, u8>) -> Vec<String>;
}

#[cfg(windows)]
pub use ddc::WindowsMonitors as SystemMonitors;

#[cfg(target_os = "macos")]
pub use tool::ToolMonitors as SystemMonitors;

#[cfg(not(any(windows, target_os = "macos")))]
pub struct SystemMonitors;

#[cfg(not(any(windows, target_os = "macos")))]
impl Monitors for SystemMonitors {
    fn scan(&self) -> Result<Vec<Monitor>, String> {
        Ok(vec![])
    }
    fn apply(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
        targets.keys().cloned().collect()
    }
}

/// Mac 借用 m1ddc 这个小工具（brew install m1ddc），没有安装时就当作没有可切换的显示器。
#[cfg(any(target_os = "macos", test))]
mod tool {
    #[cfg(target_os = "macos")]
    use super::*;

    /// 每行像这样：[1] DELL U2720Q (37D8832A-2D66-02CA-B9F7-8F30A301B230)
    pub fn parse_list(text: &str) -> Vec<(String, String)> {
        let one = |line: &str| {
            let (name, id) = line.trim().strip_prefix('[')?.split_once(']')?.1.trim().strip_suffix(')')?.rsplit_once('(')?;
            let good = id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
            good.then(|| (id.to_string(), name.trim().to_string()))
        };
        text.lines().filter_map(one).collect()
    }

    #[cfg(target_os = "macos")]
    pub struct ToolMonitors;

    #[cfg(target_os = "macos")]
    fn run(words: &[&str]) -> Option<String> {
        let tool = ["/opt/homebrew/bin/m1ddc", "/usr/local/bin/m1ddc"].into_iter().find(|p| std::path::Path::new(p).exists())?;
        let done = std::process::Command::new(tool).args(words).output().ok()?;
        done.status.success().then(|| String::from_utf8_lossy(&done.stdout).into_owned())
    }

    #[cfg(target_os = "macos")]
    impl Monitors for ToolMonitors {
        fn scan(&self) -> Result<Vec<Monitor>, String> {
            let list = parse_list(&run(&["display", "list"]).unwrap_or_default());
            let one = |(key, name): (String, String)| {
                let current = run(&["display", &key, "get", "input"]).and_then(|v| v.trim().parse::<u32>().ok()).map(|v| v as u8);
                let name = if name.is_empty() { t("显示器").to_string() } else { name };
                Monitor { key, name, current, inputs: vec![] }
            };
            Ok(list.into_iter().map(one).collect())
        }

        fn apply(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
            let failed = targets.iter().filter(|(key, value)| run(&["display", key, "set", "input", &value.to_string()]).is_none());
            failed.map(|_| t("未连接的显示器").to_string()).collect()
        }
    }
}

#[cfg(windows)]
mod ddc {
    use super::*;
    use std::thread::sleep;
    use std::time::Duration;
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Foundation::{HANDLE, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::*;
    use windows::core::{BOOL, PCWSTR};

    const INPUT: u8 = 0x60;

    pub struct WindowsMonitors;

    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(monitor) };
        true.into()
    }

    fn text(wide: &[u16]) -> String {
        String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
    }

    /// 逐个处理 (key, 名称, 句柄)，用完自动释放。
    fn each(mut visit: impl FnMut(String, String, HANDLE)) {
        let mut logical: Vec<HMONITOR> = vec![];
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut logical as isize));
            for monitor in logical {
                let mut info = MONITORINFOEXW::default();
                info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                let mut count = 0;
                if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool()
                    || GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).is_err()
                {
                    continue;
                }
                let mut list = vec![PHYSICAL_MONITOR::default(); count as usize];
                if count == 0 || GetPhysicalMonitorsFromHMONITOR(monitor, &mut list).is_err() {
                    continue;
                }
                for (index, item) in list.iter().enumerate() {
                    let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
                    let found = EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), index as u32, &mut device, 1);
                    let id = text(&device.DeviceID);
                    let key =
                        if found.as_bool() && !id.is_empty() { id } else { format!("{}#{index}", text(&info.szDevice)) };
                    let description = item.szPhysicalMonitorDescription;
                    let name = text(&description);
                    visit(key, if name.is_empty() { t("显示器").into() } else { name }, item.hPhysicalMonitor);
                    let _ = DestroyPhysicalMonitor(item.hPhysicalMonitor);
                }
            }
        }
    }

    /// DDC 总线很慢，偶尔会失败，多试几次。
    fn retry<T>(mut work: impl FnMut() -> Option<T>) -> Option<T> {
        (0..3).find_map(|_| {
            let found = work();
            if found.is_none() {
                sleep(Duration::from_millis(50));
            }
            found
        })
    }

    fn capabilities(handle: HANDLE) -> String {
        let mut length = 0;
        if unsafe { GetCapabilitiesStringLength(handle, &mut length) } == 0 {
            return String::new();
        }
        let mut buffer = vec![0; length as usize + 1];
        if unsafe { CapabilitiesRequestAndCapabilitiesReply(handle, &mut buffer[..length as usize]) } == 0 {
            return String::new();
        }
        String::from_utf8_lossy(&buffer).trim_end_matches('\0').to_string()
    }

    impl Monitors for WindowsMonitors {
        fn scan(&self) -> Result<Vec<Monitor>, String> {
            let mut list = vec![];
            each(|key, name, handle| {
                let current = retry(|| {
                    let mut value = 0;
                    let done = unsafe { GetVCPFeatureAndVCPFeatureReply(handle, INPUT, None, &mut value, None) };
                    (done != 0).then_some(value as u8).filter(|&v| v != 0) // 有些显示器会在高字节重复一遍，0 表示无效输入源
                });
                let inputs = if current.is_some() { parse_inputs(&capabilities(handle)) } else { vec![] };
                list.push(Monitor { key, name, current, inputs });
            });
            Ok(list)
        }

        fn apply(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
            let (mut failed, mut waiting) = (vec![], targets.clone());
            each(|key, name, handle| {
                if let Some(value) = waiting.remove(&key)
                    && retry(|| (unsafe { SetVCPFeature(handle, INPUT, value as u32) } != 0).then_some(())).is_none()
                {
                    failed.push(name);
                }
            });
            failed.extend(waiting.iter().map(|_| t("未连接的显示器").to_string()));
            failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_from_m1ddc() {
        let id = "37D8832A-2D66-02CA-B9F7-8F30A301B230";
        let text = format!("[1] DELL (Work) ({id})\n[2]  ({id})\nerror\n[3] x (short)\n");
        assert_eq!(tool::parse_list(&text), [(id.into(), "DELL (Work)".into()), (id.into(), String::new())]);
    }

    #[test]
    fn capabilities() {
        let text = "(prot(monitor)type(LCD)cmds(01 02)vcp(02 04 14(05 08 60) 16 60(0F 11 12) AA(01 02))mccs_ver(2.1))";
        assert_eq!(parse_inputs(text), [15, 17, 18]);
        assert_eq!(parse_inputs(&text.replace("16 60(", "1660(").replace("0F 11", "0F11")), [15, 17, 18]);
        for none in ["(vcp(02 60 AA(01)))", "", "vcp", "(vcp(60", "(vcp(é60(11"] {
            assert!(parse_inputs(none).len() <= 1, "{none}");
        }
    }
}
