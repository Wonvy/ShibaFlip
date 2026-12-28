//! 本机显示器分辨率快速切换（方便录屏、直播、投屏或临时切回 16:9 标准比例）。
//! Windows 使用 CCD（EDID 原生分辨率校验）+ ChangeDisplaySettingsExW，macOS 使用 CoreGraphics，Linux 使用 xrandr。
//! 严格过滤超过显示器硬件原生分辨率的模式、隔行扫描模式及 CDS_TEST 不通过的模式，防止切换黑屏。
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
    /// 简洁可读名称（优先读取硬件 EDID 显示器名称，如 `LG ULTRAWIDE`）。
    pub label: String,
    pub primary: bool,
    pub area: Area,
    /// 硬件 EDID 声明的最大原生分辨率上限（严格禁止切换超过该尺寸的模式以防黑屏）。
    pub native: (u32, u32),
    pub current: DisplayMode,
    /// 去重且经校验的可用分辨率（按面积降序，均 <= native）。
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

/// 判断候选分辨率是否在显示器硬件原生上限内（防超分辨率/DSR/黑屏）。
pub fn within_native(width: u32, height: u32, native: (u32, u32)) -> bool {
    width >= 800 && height >= 600 && width <= native.0 && height <= native.1
}

/// 为菜单筛选精简实用的快捷分辨率列表（始终保留当前、最高原生分辨率与常用 16:9 / 21:9 录屏档位，严格不超过 native）。
pub fn quick_modes(info: &DisplayInfo) -> Vec<DisplayMode> {
    let mut picked: BTreeMap<(u32, u32), DisplayMode> = BTreeMap::new();
    picked.insert((info.current.width, info.current.height), info.current);
    let safe_modes: Vec<DisplayMode> = info
        .modes
        .iter()
        .copied()
        .filter(|m| within_native(m.width, m.height, info.native))
        .collect();
    if let Some(native) = safe_modes.first() {
        picked.insert((native.width, native.height), *native);
    }
    for &(w, h) in &PRESETS {
        if let Some(m) = safe_modes.iter().find(|m| m.width == w && m.height == h) {
            picked.insert((w, h), *m);
        }
    }
    if picked.len() < 4 {
        for m in &safe_modes {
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

/// 列出本机所有已启用的显示器及其安全可用分辨率（主屏排第一位）。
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
    use super::{DisplayInfo, DisplayMode, within_native};
    use crate::geometry::Area;
    use std::collections::{BTreeMap, HashMap};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DISPLAYCONFIG_TARGET_PREFERRED_MODE, DisplayConfigGetDeviceInfo,
        GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Graphics::Gdi::*;
    use windows::core::PCWSTR;

    struct CcdMeta {
        friendly: String,
        preferred: Option<(u32, u32)>,
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    /// 通过 Windows CCD 接口读取每台物理显示器的真实 EDID 原生推荐分辨率与友好名称。
    fn query_ccd_meta() -> HashMap<String, CcdMeta> {
        let mut map = HashMap::new();
        let (mut num_paths, mut num_modes) = (0u32, 0u32);
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes) } != ERROR_SUCCESS
            || num_paths == 0
        {
            return map;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); num_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num_modes as usize];
        if unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                None,
            )
        } != ERROR_SUCCESS
        {
            return map;
        }
        for path in &paths[..num_paths as usize] {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if unsafe { DisplayConfigGetDeviceInfo(&mut src.header) } != 0 {
                continue;
            }
            let gdi_name = from_wide(&src.viewGdiDeviceName);
            if gdi_name.is_empty() {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            let friendly = if unsafe { DisplayConfigGetDeviceInfo(&mut tgt.header) } == 0 {
                from_wide(&tgt.monitorFriendlyDeviceName).trim().to_string()
            } else {
                String::new()
            };
            let mut pref = DISPLAYCONFIG_TARGET_PREFERRED_MODE {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
                    size: size_of::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            let preferred = if unsafe { DisplayConfigGetDeviceInfo(&mut pref.header) } == 0
                && pref.width >= 800
                && pref.height >= 600
            {
                Some((pref.width, pref.height))
            } else {
                None
            };
            map.insert(gdi_name, CcdMeta { friendly, preferred });
        }
        map
    }

    fn current_devmode(dev_w: &[u16]) -> Option<DEVMODEW> {
        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = unsafe {
            EnumDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm, ENUM_DISPLAY_SETTINGS_FLAGS(0))
        };
        ok.as_bool().then_some(dm)
    }

    fn native_bounds(meta: Option<&CcdMeta>, cur_dm: &DEVMODEW) -> (u32, u32) {
        let cur = (cur_dm.dmPelsWidth, cur_dm.dmPelsHeight);
        let orient = unsafe { cur_dm.Anonymous1.Anonymous2.dmDisplayOrientation };
        let portrait = orient == DMDO_90 || orient == DMDO_270;
        match meta.and_then(|m| m.preferred) {
            Some((pw, ph)) => {
                let (nw, nh) = if portrait { (ph, pw) } else { (pw, ph) };
                (nw.max(cur.0), nh.max(cur.1))
            }
            // 读取不到硬件 EDID 上限时，绝不猜测超过当前分辨率，保证零黑屏风险
            None => cur,
        }
    }

    fn is_interlaced(dm: &DEVMODEW) -> bool {
        (unsafe { dm.Anonymous2.dmDisplayFlags } & DM_INTERLACED.0) != 0
    }

    fn is_better_candidate(cur_hz: u32, prev: &DEVMODEW, cand: &DEVMODEW) -> bool {
        let prev_def = unsafe { prev.Anonymous1.Anonymous2.dmDisplayFixedOutput } == DMDFO_DEFAULT;
        let cand_def = unsafe { cand.Anonymous1.Anonymous2.dmDisplayFixedOutput } == DMDFO_DEFAULT;
        if cand_def != prev_def {
            return cand_def;
        }
        if cur_hz > 0 {
            if cand.dmDisplayFrequency == cur_hz && prev.dmDisplayFrequency != cur_hz {
                return true;
            }
            if prev.dmDisplayFrequency == cur_hz && cand.dmDisplayFrequency != cur_hz {
                return false;
            }
        }
        cand.dmDisplayFrequency > prev.dmDisplayFrequency
    }

    fn test_mode(dev_w: &[u16], dm: &DEVMODEW) -> bool {
        let mut probe = *dm;
        probe.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
        unsafe { ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&probe), None, CDS_TEST, None) == DISP_CHANGE_SUCCESSFUL }
    }

    pub fn list() -> Vec<DisplayInfo> {
        let ccd = query_ccd_meta();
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
            let meta = ccd.get(&id);
            let native = native_bounds(meta, &cur_dm);

            let mut best: BTreeMap<(u32, u32), DEVMODEW> = BTreeMap::new();
            best.insert((current.width, current.height), cur_dm);
            let mut mode_idx = 0u32;
            loop {
                let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                if !unsafe {
                    EnumDisplaySettingsExW(
                        PCWSTR(dev_w.as_ptr()),
                        ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                        &mut dm,
                        ENUM_DISPLAY_SETTINGS_FLAGS(0),
                    )
                }
                .as_bool()
                {
                    break;
                }
                mode_idx += 1;
                if dm.dmBitsPerPel < 32 || is_interlaced(&dm) {
                    continue;
                }
                if !within_native(dm.dmPelsWidth, dm.dmPelsHeight, native) {
                    continue;
                }
                if unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation } != cur_orient {
                    continue;
                }
                let key = (dm.dmPelsWidth, dm.dmPelsHeight);
                match best.get(&key) {
                    Some(prev) if !is_better_candidate(current.hz, prev, &dm) => {}
                    _ => {
                        best.insert(key, dm);
                    }
                }
            }
            // 仅保留通过驱动程序 CDS_TEST 安全校验的模式
            let mut modes: Vec<DisplayMode> = best
                .into_values()
                .filter(|dm| {
                    (dm.dmPelsWidth == current.width && dm.dmPelsHeight == current.height) || test_mode(&dev_w, dm)
                })
                .map(|dm| DisplayMode { width: dm.dmPelsWidth, height: dm.dmPelsHeight, hz: dm.dmDisplayFrequency })
                .collect();
            modes.sort_by(|a, b| {
                let area_a = a.width as u64 * a.height as u64;
                let area_b = b.width as u64 * b.height as u64;
                area_b.cmp(&area_a).then_with(|| b.width.cmp(&a.width))
            });
            let short = meta
                .map(|m| m.friendly.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| id.trim_start_matches(r"\\.\").to_string());
            out.push(DisplayInfo { id, label: short, primary, area, native, current, modes });
        }
        out.sort_by_key(|d| (!d.primary, d.area.x, d.area.y));
        out
    }

    pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
        let dev_w = wide(display_id);
        let cur_dm = current_devmode(&dev_w).ok_or_else(|| format!("display not found: {display_id}"))?;
        let ccd = query_ccd_meta();
        let native = native_bounds(ccd.get(display_id), &cur_dm);
        if !within_native(width, height, native) {
            return Err(format!("exceeds monitor native limit {}x{}", native.0, native.1));
        }
        let cur_orient = unsafe { cur_dm.Anonymous1.Anonymous2.dmDisplayOrientation };
        let cur_hz = cur_dm.dmDisplayFrequency;

        let mut chosen: Option<DEVMODEW> = None;
        let mut mode_idx = 0u32;
        loop {
            let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            if !unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(dev_w.as_ptr()),
                    ENUM_DISPLAY_SETTINGS_MODE(mode_idx),
                    &mut dm,
                    ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
            }
            .as_bool()
            {
                break;
            }
            mode_idx += 1;
            if dm.dmPelsWidth != width || dm.dmPelsHeight != height || dm.dmBitsPerPel < 32 || is_interlaced(&dm) {
                continue;
            }
            if unsafe { dm.Anonymous1.Anonymous2.dmDisplayOrientation } != cur_orient {
                continue;
            }
            match &chosen {
                Some(prev) if !is_better_candidate(cur_hz, prev, &dm) => {}
                _ => chosen = Some(dm),
            }
        }
        let mut dm = chosen.ok_or_else(|| format!("unsupported mode {width}x{height}"))?;
        dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
        let test = unsafe { ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_TEST, None) };
        if test != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("mode test rejected ({})", test.0));
        }
        let applied = unsafe { ChangeDisplaySettingsExW(PCWSTR(dev_w.as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY, None) };
        if applied != DISP_CHANGE_SUCCESSFUL {
            return Err(format!("change display failed ({})", applied.0));
        }
        // 二次核实驱动确实生效（防止虚拟显示/RDP 会话静默忽略）
        if let Some(after) = current_devmode(&dev_w) {
            if after.dmPelsWidth != width || after.dmPelsHeight != height {
                return Err(format!("display remained at {}x{}", after.dmPelsWidth, after.dmPelsHeight));
            }
            return Ok(DisplayMode { width: after.dmPelsWidth, height: after.dmPelsHeight, hz: after.dmDisplayFrequency });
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
            let mut max_w = cur_w;
            let mut max_h = cur_h;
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
                    max_w = max_w.max(w);
                    max_h = max_h.max(h);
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
                native: (max_w, max_h),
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
                let cw = area.width.max(0) as u32;
                let ch = area.height.max(0) as u32;
                displays.push(DisplayInfo {
                    id: name.to_string(),
                    label: name.to_string(),
                    primary,
                    area,
                    native: (cw, ch),
                    current: DisplayMode { width: cw, height: ch, hz: 0 },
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
                let mut is_pref = false;
                for tok in parts {
                    if tok.contains('*') {
                        is_cur = true;
                    }
                    if tok.contains('+') {
                        is_pref = true;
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
                    last.native = (last.native.0.max(w), last.native.1.max(h));
                }
                if is_pref {
                    last.native = (last.native.0.max(w), last.native.1.max(h));
                }
                if !last.modes.iter().any(|m| m.width == w && m.height == h) {
                    last.modes.push(mode);
                }
            }
        }
        displays.retain(|d| d.current.width > 0 && d.current.height > 0);
        for d in &mut displays {
            let native = d.native;
            d.modes.retain(|m| within_native(m.width, m.height, native));
            d.modes.sort_by(|a, b| (b.width as u64 * b.height as u64).cmp(&(a.width as u64 * a.height as u64)));
        }
        displays.sort_by_key(|d| (!d.primary, d.area.x, d.area.y));
        displays
    }

    pub fn set_mode(display_id: &str, width: u32, height: u32) -> Result<DisplayMode, String> {
        let displays = list();
        let disp = displays.iter().find(|d| d.id == display_id).ok_or_else(|| format!("display not found: {display_id}"))?;
        if !within_native(width, height, disp.native) {
            return Err(format!("exceeds monitor native limit {}x{}", disp.native.0, disp.native.1));
        }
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
    fn quick_modes_keeps_current_native_and_blocks_exceeding_native() {
        let info = DisplayInfo {
            id: r"\\.\DISPLAY1".into(),
            label: "LG ULTRAWIDE".into(),
            primary: true,
            area: Area::new(0, 0, 2560, 1080),
            native: (2560, 1080),
            current: DisplayMode { width: 1920, height: 1080, hz: 60 },
            modes: vec![
                // 即使驱动列出了超过物理屏幕的 4K DSR 模式，也必须被严格拦掉
                DisplayMode { width: 3840, height: 2160, hz: 60 },
                DisplayMode { width: 2560, height: 1080, hz: 60 },
                DisplayMode { width: 1920, height: 1080, hz: 60 },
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
        assert!(!pairs.contains(&(3840, 2160)), "must never exceed native monitor resolution");
        assert!(pairs.contains(&(2560, 1080)));
        assert!(pairs.contains(&(1920, 1080)));
        assert!(pairs.contains(&(1600, 900)));
        assert!(pairs.contains(&(1280, 720)));
        assert!(!pairs.contains(&(1024, 768)));
        assert_eq!(pairs[0], (2560, 1080));
    }

    #[cfg(windows)]
    #[test]
    fn lists_real_windows_display_modes_within_edid_native() {
        let displays = list();
        assert!(!displays.is_empty(), "expected at least one attached display");
        for d in &displays {
            assert!(d.native.0 >= d.current.width && d.native.1 >= d.current.height);
            assert!(!d.modes.is_empty());
            for m in &d.modes {
                assert!(
                    within_native(m.width, m.height, d.native),
                    "mode {}x{} exceeded native {}x{}",
                    m.width,
                    m.height,
                    d.native.0,
                    d.native.1
                );
            }
        }
    }
}
