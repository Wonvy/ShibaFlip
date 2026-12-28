//! 本机显示器分辨率快速切换（方便录屏、直播、投屏或临时切回 16:9 标准比例）。
//! Windows 使用原生 Win32 ChangeDisplaySettingsExW，macOS 使用 CoreGraphics，Linux 使用 xrandr。
use crate::geometry::Area;
use crate::log;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl DisplayMode {
    pub fn label(self) -> String {
        format!("{}×{}", self.width, self.height)
    }

    pub fn detail(self) -> String {
        if self.hz > 0 {
            format!("{}×{} · {}Hz", self.width, self.height, self.hz)
        } else {
            self.label()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    /// 平台设备标识（Windows: `\\.\DISPLAY1`，macOS: CGDirectDisplayID，Linux: xrandr 输出名）。
    pub id: String,
    /// 简洁可读名称。
    pub label: String,
    pub primary: bool,
    pub area: Area,
    pub current: DisplayMode,
    /// 去重后的全部可用分辨率（按面积降序）。
    pub modes: Vec<DisplayMode>,
}

/// 录屏与日常常用标准分辨率预设（16:9、21:9、16:10），仅展示当前显示器实际硬件支持的档位。
const PRESETS: [(u32, u32); 11] = [
    (3840, 2160),
    (3440, 1440),
    (2560, 1600),
    (2560, 1440),
    (2560, 1080),
    (1920, 1200),
    (1920, 1080),
    (1680, 1050),
    (1600, 900),
    (1440, 900),
    (1280, 720),
];

/// 为菜单筛选精简实用的快捷分辨率列表（始终保留当前、最高原生分辨率与常用 16:9 / 21:9 录屏档位）。
pub fn quick_modes(info: &DisplayInfo) -> Vec<DisplayMode> {
    let mut picked: BTreeMap<(u32, u32), DisplayMode> = BTreeMap::new();
    picked.insert((info.current.width, info.current.height), info.current);
    if let Some(native) = info.modes.first() {
        picked.insert((native.width, native.height), *native);
    }
    for &(w, h) in &PRESETS {
        if let Some(m) = info.modes.iter().find(|m| m.width == w && m.height == h) {
            picked.insert((w, h), *m);
        }
    }
    if picked.len() < 4 {
        for m in &info.modes {
            picked.entry((m.width, m.height)).or_insert(*m);
            if picked.len() >= 6 {
                break;
            }
        }
    }
    let mut list: Vec<DisplayMode> = picked.into_values().collect();
    list.sort_by(|a, b| {
        let area_a = a.width as u64 * a.height as u64;
        let area_b = b.width as u64 * b.height as u64;
        area_b.cmp(&area_a).then_with(|| b.width.cmp(&a.width))
    });
    list.truncate(8);
    list
}

/// 列出本机所有已启用的显示器及其可用分辨率（主屏排第一位）。
pub fn list() -> Vec<DisplayInfo> {
    #[cfg(windows)]
    {
        win::list()
    }
    #[cfg(target_os = "macos")]
    {
        mac::list()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::list()
    }
    #[cfg(not(any(windows, unix)))]
    {
        vec![]
    }
}

/// 切换指定显示器的分辨率，成功返回生效后的分辨率与刷新率。
pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
    let result = {
        #[cfg(windows)]
        {
            win::set_mode(display_id, width, height)
        }
        #[cfg(target_os = "macos")]
        {
            mac::set_mode(display_id, width, height)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            linux::set_mode(display_id, width, height)
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (display_id, width, height);
            Err("unsupported platform".into())
        }
    };
    match &result {
        Ok(mode) => log::info("display", format!("switched {display_id} -> {}", mode.detail())),
        Err(err) => log::warn("display", format!("switch {display_id} -> {width}x{height} failed: {err}")),
    }
    result
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Graphics::Gdi::*;
    use windows::core::PCWSTR;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn current_devmode(dev_w: &[u16]) -> Option<DEVMODEW> {
        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = unsafe { EnumDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)) };
        ok.as_bool().then_some(dm)
    }

    fn choose_best_hz(cur_hz: u32, prev_hz: u32, cand_hz: u32) -> bool {
        if cur_hz > 0 {
            if cand_hz == cur_hz && prev_hz != cur_hz {
                return true;
            }
            if prev_hz == cur_hz && cand_hz != cur_hz {
                return false;
            }
        }
        cand_hz > prev_hz
    }

    pub fn list() -> Vec<DisplayInfo> {
        let mut out = Vec::new();
        let mut dev_idx = 0u32;
        loop {
            let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), dev_idx, &mut dd, 0) }.as_bool() {
                break;
            }
            dev_idx += 1;
            if (dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) == DISPLAY_DEVICE_STATE_FLAGS(0) {
                continue;
            }
            let id = from_wide(&dd.DeviceName);
            let primary = (dd.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE) != DISPLAY_DEVICE_STATE_FLAGS(0);
            let dev_w = wide(&id);
            let Some(cur_dm) = current_devmode(&dev_w) else { continue };
            let cur_orient = unsafe { cur_dm.Anonymous1.Anonymous2.dmDisplayOrientation };
            let pos = unsafe { cur_dm.Anonymous1.Anonymous2.dmPosition };
            let current = DisplayMode {
                width: cur_dm.dmPelsWidth,
                height: cur_dm.dmPelsHeight,
                hz: cur_dm.dmDisplayFrequency,
            };
            let area = Area::new(pos.x, pos.y, cur_dm.dmPelsWidth as i32, cur_dm.dmPelsHeight as i32);

            let mut best: BTreeMap<(u32, u32), DisplayMode> = BTreeMap::new();
            best.insert((current.width, current.height), current);
            let mut mode_idx = 0u32;
            loop {
                let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                if !unsafe { EnumDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(mode_idx), &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)) }.as_bool() {
                    break;
                }
                mode_idx += 1;
                if dm.dmBitsPerPel < 32 || dm.dmPelsWidth < 800 || dm.dmPelsHeight < 600 {
                    continue;
                }
                if unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation } != cur_orient {
                    continue;
                }
                let cand = DisplayMode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, hz: dm.dmDisplayFrequency };
                let key = (cand.width, cand.height);
                match best.get(&key) {
                    Some(prev) if !choose_best_hz(current.hz, prev.hz, cand.hz) => {}
                    _ => {
                        best.insert(key, cand);
                    }
                }
            }
            let mut modes: Vec<DisplayMode> = best.into_values().collect();
            modes.sort_by(|a, b| {
                let area_a = a.width as u64 * a.height as u64;
                let area_b = b.width as u64 * b.height as u64;
                area_b.cmp(&area_a).then_with(|| b.width.cmp(&a.width))
            });
            let short = id.trim_start_matches(r"\\.\").to_string();
            out.push(DisplayInfo { id, label: short, primary, area, current, modes });
        }
        out.sort_by_key(|d| (!d.primary, d.area.x, d.area.y));
        out
    }

    pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
        let dev_w = wide(display_id);
        let cur_dm = current_devmode(&dev_w).ok_or_else(|| format!("display not found: {display_id}"))?;
        let cur_orient = unsafe { cur_dm.Anonymous1.Anonymous2.dmDisplayOrientation };
        let cur_hz = cur_dm.dmDisplayFrequency;

        let mut chosen: Option<DEVMODEW> = None;
        let mut mode_idx = 0u32;
        loop {
            let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            if !unsafe { EnumDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(mode_idx), &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0)) }.as_bool() {
                break;
            }
            mode_idx += 1;
            if dm.dmPelsWidth != width || dm.dmPelsHeight != height || dm.dmBitsPerPel < 32 {
                continue;
            }
            if unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation } != cur_orient {
                continue;
            }
            match &chosen {
                Some(prev) if !choose_best_hz(cur_hz, prev.dmDisplayFrequency, dm.dmDisplayFrequency) => {}
                _ => chosen = Some(dm),
            }
        }
        let mut dm = chosen.ok_or_else(|| format!("unsupported mode {width}x{height}"))?;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
        let test = unsafe { ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_TEST, None) };
        if test != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("mode test rejected ({})", test.0));
        }
        let applied = unsafe { ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY, None) };
        if applied != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("change display failed ({})", applied.0));
        }
        Ok(DisplayMode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, hz: dm.dmDisplayFrequency })
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use objc2_core_graphics::*;

    pub fn list() -> Vec<DisplayInfo> {
        let (mut ids, mut count) = ([0u32; 16], 0u32);
        unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) };
        let main_id = CGMainDisplayID();
        let mut out = Vec::new();
        for &id in &ids[..count as usize] {
            let b = CGDisplayBounds(id);
            let area = Area::new(b.origin.x as i32, b.origin.y as i32, b.size.width as i32, b.size.height as i32);
            let Some(cur_cg) = CGDisplayCopyDisplayMode(id) else { continue };
            let cur_w = CGDisplayMode::width(Some(&cur_cg)) as u32;
            let cur_h = CGDisplayMode::height(Some(&cur_cg)) as u32;
            let cur_hz = CGDisplayMode::refresh_rate(Some(&cur_cg)).round().max(0.0) as u32;
            let current = DisplayMode { width: cur_w, height: cur_h, hz: cur_hz };

            let mut best: BTreeMap<(u32, u32), (bool, DisplayMode)> = BTreeMap::new();
            best.insert((cur_w, cur_h), (CGDisplayMode::pixel_width(Some(&cur_cg)) > cur_w as usize, current));
            if let Some(arr) = unsafe { CGDisplayCopyAllDisplayModes(id, None) } {
                let n = arr.count();
                for i in 0..n {
                    let ptr = unsafe { arr.value_at_index(i) } as *const CGDisplayMode;
                    if ptr.is_null() {
                        continue;
                    }
                    let m = unsafe { &*ptr };
                    if !CGDisplayMode::is_usable_for_desktop_gui(Some(m)) {
                        continue;
                    }
                    let w = CGDisplayMode::width(Some(m)) as u32;
                    let h = CGDisplayMode::height(Some(m)) as u32;
                    if w < 800 || h < 600 {
                        continue;
                    }
                    let hidpi = CGDisplayMode::pixel_width(Some(m)) > w as usize;
                    let hz = CGDisplayMode::refresh_rate(Some(m)).round().max(0.0) as u32;
                    let cand = DisplayMode { width: w, height: h, hz };
                    match best.get(&(w, h)) {
                        Some((prev_hi, prev)) if *prev_hi && !hidpi => {}
                        Some((prev_hi, prev)) if *prev_hi == hidpi && prev.hz >= hz => {}
                        _ => {
                            best.insert((w, h), (hidpi, cand));
                        }
                    }
                }
            }
            let mut modes: Vec<DisplayMode> = best.into_values().map(|(_, m)| m).collect();
            modes.sort_by(|a, b| {
                let area_a = a.width as u64 * a.height as u64;
                let area_b = b.width as u64 * b.height as u64;
                area_b.cmp(&area_a).then_with(|| b.width.cmp(&a.width))
            });
            out.push(DisplayInfo {
                id: id.to_string(),
                label: format!("Display {}", out.len() + 1),
                primary: id == main_id,
                area,
                current,
                modes,
            });
        }
        out.sort_by_key(|d| (!d.primary, d.area.x, d.area.y));
        out
    }

    pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
        let id: CGDirectDisplayID = display_id.parse().map_err(|_| format!("invalid display id: {display_id}"))?;
        let arr = unsafe { CGDisplayCopyAllDisplayModes(id, None) }.ok_or_else(|| "cannot list macOS display modes".to_string())?;
        let mut best_ptr: *const CGDisplayMode = std::ptr::null();
        let mut best_hi = false;
        let mut best_hz = 0u32;
        let n = arr.count();
        for i in 0..n {
            let ptr = unsafe { arr.value_at_index(i) } as *const CGDisplayMode;
            if ptr.is_null() {
                continue;
            }
            let m = unsafe { &*ptr };
            if !CGDisplayMode::is_usable_for_desktop_gui(Some(m)) {
                continue;
            }
            let w = CGDisplayMode::width(Some(m)) as u32;
            let h = CGDisplayMode::height(Some(m)) as u32;
            if w != width || h != height {
                continue;
            }
            let hi = CGDisplayMode::pixel_width(Some(m)) > w as usize;
            let hz = CGDisplayMode::refresh_rate(Some(m)).round().max(0.0) as u32;
            if best_ptr.is_null() || (hi && !best_hi) || (hi == best_hi && hz > best_hz) {
                best_ptr = ptr;
                best_hi = hi;
                best_hz = hz;
            }
        }
        if best_ptr.is_null() {
            return Err(format!("unsupported mode {width}x{height}"));
        }
        let err = unsafe { CGDisplaySetDisplayMode(id, Some(&*best_ptr), None) };
        if err != CGError::Success {
            return Err(format!("CGDisplaySetDisplayMode failed ({})", err.0));
        }
        Ok(DisplayMode { width, height, hz: best_hz })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use super::*;
    use std::process::Command;

    pub fn list() -> Vec<DisplayInfo> {
        let Ok(out) = Command::new("xrandr").arg("--query").output() else { return vec![] };
        if !out.status.success() {
            return vec![];
        }
        parse_xrandr(&String::from_utf8_lossy(&out.stdout))
    }

    pub fn parse_xrandr(text: &str) -> Vec<DisplayInfo> {
        let mut displays: Vec<DisplayInfo> = Vec::new();
        for line in text.lines() {
            if !line.starts_with(' ') && line.contains(" connected") {
                let mut parts = line.split_whitespace();
                let Some(name) = parts.next() else { continue };
                let primary = line.contains(" primary ");
                let mut area = Area::default();
                for token in parts {
                    if let Some((wh, rest)) = token.split_once('+')
                        && let Some((w, h)) = wh.split_once('x')
                        && let Some((x, y)) = rest.split_once('+')
                        && let (Ok(w), Ok(h), Ok(x), Ok(y)) = (w.parse(), h.parse(), x.parse(), y.parse())
                    {
                        area = Area::new(x, y, w, h);
                        break;
                    }
                }
                displays.push(DisplayInfo {
                    id: name.to_string(),
                    label: name.to_string(),
                    primary,
                    area,
                    current: DisplayMode { width: area.width.max(0) as u32, height: area.height.max(0) as u32, hz: 0 },
                    modes: Vec::new(),
                });
            } else if line.starts_with("   ")
                && let Some(last) = displays.last_mut()
            {
                let mut parts = line.split_whitespace();
                let Some(wh) = parts.next() else { continue };
                let Some((w, h)) = wh.split_once('x') else { continue };
                let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) else { continue };
                if w < 800 || h < 600 {
                    continue;
                }
                let mut hz = 0u32;
                let mut is_cur = false;
                for tok in parts {
                    if tok.contains('*') {
                        is_cur = true;
                    }
                    let clean = tok.trim_end_matches(['*', '+']);
                    if let Ok(v) = clean.parse::<f32>() {
                        let r = v.round() as u32;
                        if is_cur || r > hz {
                            hz = r;
                        }
                    }
                }
                let mode = DisplayMode { width: w, height: h, hz };
                if is_cur {
                    last.current = mode;
                }
                if !last.modes.iter().any(|m| m.width == w && m.height == h) {
                    last.modes.push(mode);
                }
            }
        }
        displays.retain(|d| d.current.width > 0 && d.current.height > 0);
        for d in &mut displays {
            d.modes.sort_by(|a, b| (b.width as u64 * b.height as u64).cmp(&(a.width as u64 * a.height as u64)));
        }
        displays.sort_by_key(|d| (!d.primary, d.area.x, d.area.y));
        displays
    }

    pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
        let status = Command::new("xrandr")
            .args(["--output", display_id, "--mode", &format!("{width}x{height}")])
            .status()
            .map_err(|e| format!("xrandr failed: {e}"))?;
        if status.success() {
            Ok(DisplayMode { width, height, hz: 0 })
        } else {
            Err(format!("xrandr exited with {status}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_modes_keeps_current_native_and_recording_presets() {
        let info = DisplayInfo {
            id: r"\\.\DISPLAY1".into(),
            label: "DISPLAY1".into(),
            primary: true,
            area: Area::new(0, 0, 2560, 1080),
            current: DisplayMode { width: 2560, height: 1080, hz: 75 },
            modes: vec![
                DisplayMode { width: 2560, height: 1080, hz: 75 },
                DisplayMode { width: 1920, height: 1080, hz: 75 },
                DisplayMode { width: 1680, height: 1050, hz: 60 },
                DisplayMode { width: 1600, height: 900, hz: 60 },
                DisplayMode { width: 1280, height: 1024, hz: 60 },
                DisplayMode { width: 1280, height: 720, hz: 60 },
                DisplayMode { width: 1024, height: 768, hz: 60 },
                DisplayMode { width: 800, height: 600, hz: 60 },
            ],
        };
        let quick = quick_modes(&info);
        let pairs: Vec<(u32, u32)> = quick.iter().map(|m| (m.width, m.height)).collect();
        assert!(pairs.contains(&(2560, 1080)));
        assert!(pairs.contains(&(1920, 1080)));
        assert!(pairs.contains(&(1600, 900)));
        assert!(pairs.contains(&(1280, 720)));
        assert!(!pairs.contains(&(1024, 768)));
        assert!(!pairs.contains(&(800, 600)));
        assert_eq!(pairs[0], (2560, 1080));
    }

    #[cfg(windows)]
    #[test]
    fn lists_real_windows_display_modes() {
        let displays = list();
        assert!(!displays.is_empty(), "expected at least one attached display");
        assert!(displays[0].current.width >= 800 && displays[0].current.height >= 600);
        assert!(!displays[0].modes.is_empty());
    }
}
