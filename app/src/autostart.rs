//! 开机自启动：Windows 写入当前用户注册表 Run，macOS 写入 LaunchAgents plist，Linux 写入 XDG autostart。
use crate::log;
use std::path::Path;

#[cfg(not(windows))]
use std::path::PathBuf;

/// 返回当前是否已开启开机自启动。
pub fn is_enabled() -> bool {
    #[cfg(windows)]
    {
        win::is_enabled()
    }
    #[cfg(target_os = "macos")]
    {
        plist_path().is_some_and(|p| p.exists())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        desktop_entry_path().is_some_and(|p| p.exists())
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

/// 开启或关闭开机自启动。
pub fn set_enabled(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let res = set_enabled_for(on, &exe);
    if let Err(err) = &res {
        log::warn("autostart", format!("set_enabled({on}) failed: {err}"));
    } else {
        log::info("autostart", format!("set_enabled({on}) ok ({})", exe.display()));
    }
    res
}

fn set_enabled_for(on: bool, exe: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_enabled(on, exe)
    }
    #[cfg(target_os = "macos")]
    {
        let path = plist_path().ok_or_else(|| "missing home dir".to_string())?;
        if on {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, mac_plist(exe)).map_err(|e| e.to_string())
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let path = desktop_entry_path().ok_or_else(|| "missing home dir".to_string())?;
        if on {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, linux_desktop_entry(exe)).map_err(|e| e.to_string())
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())
        } else {
            Ok(())
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (on, exe);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn plist_path() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library").join("LaunchAgents").join("com.shibaflip.app.plist"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_entry_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("autostart").join("shibaflip.desktop"));
    }
    Some(std::env::home_dir()?.join(".config").join("autostart").join("shibaflip.desktop"))
}

#[cfg(any(target_os = "macos", test))]
fn mac_plist(exe: &Path) -> String {
    let escaped = exe
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>com.shibaflip.app</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{escaped}</string>\n\
  </array>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
</dict>\n\
</plist>\n"
    )
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn linux_desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=ShibaFlip\n\
Exec=\"{}\"\n\
X-GNOME-Autostart-enabled=true\n",
        exe.display()
    )
}

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;

    const SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE: &str = "ShibaFlip";

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn is_enabled() -> bool {
        let subkey = wide(SUBKEY);
        let name = wide(VALUE);
        let mut hkey = HKEY::default();
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_QUERY_VALUE, &mut hkey).is_err() {
                return false;
            }
            let exists = RegQueryValueExW(hkey, PCWSTR(name.as_ptr()), None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            exists
        }
    }

    pub fn set_enabled(on: bool, exe: &Path) -> Result<(), String> {
        let subkey = wide(SUBKEY);
        let name = wide(VALUE);
        let mut hkey = HKEY::default();
        unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_SET_VALUE, &mut hkey)
                .ok()
                .map_err(|e| e.to_string())?;
            let result = if on {
                let cmd = format!("\"{}\"", exe.display());
                let w = wide(&cmd);
                let bytes = std::slice::from_raw_parts(w.as_ptr().cast::<u8>(), w.len() * 2);
                RegSetValueExW(hkey, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes))
                    .ok()
                    .map_err(|e| e.to_string())
            } else {
                // 不存在也视为关闭成功
                let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
                Ok(())
            };
            let _ = RegCloseKey(hkey);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_autostart_descriptors() {
        let plist = mac_plist(Path::new("/Applications/ShibaFlip.app/Contents/MacOS/shibaflip"));
        assert!(plist.contains("com.shibaflip.app"));
        assert!(plist.contains("/Applications/ShibaFlip.app/Contents/MacOS/shibaflip"));
        assert!(plist.contains("<true/>"));

        let desktop = linux_desktop_entry(Path::new("/usr/local/bin/shibaflip"));
        assert!(desktop.contains("Name=ShibaFlip"));
        assert!(desktop.contains("Exec=\"/usr/local/bin/shibaflip\""));
    }
}
