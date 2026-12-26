//! 设置。和旧版共用同一个文件 ~/.shibaflip.json。
use crate::lang::tf;
use crate::pair::clean_name;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 远程画面的高度上限，0 是自动。
pub const HEIGHTS: [u32; 5] = [0, 2160, 1440, 1080, 720];

/// 第几台电脑的代号：A B … Z AA AB …
pub fn side_id(index: usize) -> String {
    let (mut text, mut rest) = (String::new(), index + 1);
    while rest > 0 {
        text.insert(0, (b'A' + ((rest - 1) % 26) as u8) as char);
        rest = (rest - 1) / 26;
    }
    text
}

pub fn is_side(text: &str) -> bool {
    (1..=4).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_uppercase())
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// 悬浮条的位置 [横向比例, 纵向比例, 改动时间]，不合格时返回 None。
pub fn clean_place(value: &Value) -> Option<[f64; 3]> {
    let list = value.as_array().filter(|l| l.len() == 3)?;
    let place = [list[0].as_f64()?, list[1].as_f64()?, list[2].as_f64()?];
    let unit = 0.0..=1.0;
    (unit.contains(&place[0]) && unit.contains(&place[1]) && (0.0..1e11).contains(&place[2])).then_some(place)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub this_pc: String,
    pub count: usize,
    pub names: BTreeMap<String, String>,
    pub lan_code: String,
    /// 显示器 -> (电脑代号 -> 接口编号)
    pub inputs: BTreeMap<String, BTreeMap<String, u8>>,
    pub bar_shown: bool,
    /// 悬浮条未悬停时自动贴边收起成极细边条。
    pub bar_autohide: bool,
    /// 悬浮条上次在本机桌面的位置，只用来判断在哪台显示器上。
    pub bar_at: Option<(i32, i32)>,
    pub place: Option<[f64; 3]>,
    pub remote: bool,
    pub height: u32,
    pub full: bool,
    /// 观看远程时同步播放对方的声音。
    pub audio: bool,
    /// 指定默认使用窗口模式打开的电脑代号（如分辨率较低的 Linux/NAS 虚拟机）。
    pub windowed: BTreeSet<String>,
    /// 明确固定为全屏模式打开的电脑代号（覆盖 Linux 默认窗口行为）。
    pub full_sides: BTreeSet<String>,
    /// 本机上电脑和显示器排列的顺序。没有列出的排在后面。
    pub order: Vec<String>,
    pub monitor_order: Vec<String>,
    pub theme: Theme,
    /// 全局切换快捷键的前缀修饰键组合。
    pub shortcut_mod: ShortcutMod,
    /// 空的跟随系统，zh、en，或导入的语言的名字。
    pub language: String,
    pub auto_update: bool,
    /// 用户选择跳过的版本。
    pub skip: String,
    /// 见过的电脑的地址。
    pub known: Vec<IpAddr>,
    /// 看过新手引导了。
    pub guided: bool,
    /// 公网云中继服务器地址（如 https://shibaflip-relay.xxx.workers.dev），留空则仅使用局域网。
    pub relay: String,
    /// 各台电脑可选的公网直连或 cloudflared 隧道地址（代号 -> URL 或 host:port）。
    pub endpoints: BTreeMap<String, String>,
    /// 本机自动拉起 cloudflared 临时隧道。
    pub tunnel: bool,
    /// 用户主动删除/隐藏的电脑代号，防止局域网广播立即把它加回来（重新配对或点“＋”时会恢复）。
    pub hidden: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Auto,
    Light,
    Dark,
}

/// 全局切换快捷键的修饰键组合（避免与 IDE 或系统快捷键冲突）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShortcutMod {
    #[default]
    CtrlAlt,
    CtrlShift,
    AltShift,
    SuperAlt,
}

impl ShortcutMod {
    pub const ALL: [Self; 4] = [Self::CtrlAlt, Self::CtrlShift, Self::AltShift, Self::SuperAlt];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CtrlAlt => "ctrl_alt",
            Self::CtrlShift => "ctrl_shift",
            Self::AltShift => "alt_shift",
            Self::SuperAlt => "super_alt",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "ctrl_shift" => Self::CtrlShift,
            "alt_shift" => Self::AltShift,
            "super_alt" => Self::SuperAlt,
            _ => Self::CtrlAlt,
        }
    }

    pub fn prefix(self) -> &'static str {
        if cfg!(target_os = "macos") {
            match self {
                Self::CtrlAlt => "⌃⌥",
                Self::CtrlShift => "⌃⇧",
                Self::AltShift => "⌥⇧",
                Self::SuperAlt => "⌘⌥",
            }
        } else {
            match self {
                Self::CtrlAlt => "Ctrl+Alt+",
                Self::CtrlShift => "Ctrl+Shift+",
                Self::AltShift => "Alt+Shift+",
                Self::SuperAlt => "Win+Alt+",
            }
        }
    }

    pub fn display_name(self) -> &'static str {
        if cfg!(target_os = "macos") {
            self.prefix()
        } else {
            self.prefix().trim_end_matches('+')
        }
    }
}

/// 按 order 排好；没有列出的保持原来的先后，接在后面。
pub fn arrange<T>(mut items: Vec<T>, order: &[String], key: impl Fn(&T) -> &str) -> Vec<T> {
    items.sort_by_key(|item| order.iter().position(|o| o == key(item)).unwrap_or(usize::MAX));
    items
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            this_pc: "A".into(),
            count: 3,
            names: BTreeMap::new(),
            lan_code: String::new(),
            inputs: BTreeMap::new(),
            bar_shown: true,
            bar_autohide: false,
            bar_at: None,
            place: None,
            remote: false,
            height: 0,
            full: true,
            audio: true,
            windowed: BTreeSet::new(),
            full_sides: BTreeSet::new(),
            order: vec![],
            monitor_order: vec![],
            theme: Theme::Auto,
            shortcut_mod: ShortcutMod::CtrlAlt,
            language: String::new(),
            auto_update: true,
            skip: String::new(),
            known: vec![],
            guided: false,
            relay: String::new(),
            endpoints: BTreeMap::new(),
            tunnel: false,
            hidden: BTreeSet::new(),
        }
    }
}

impl Settings {
    pub fn default_path() -> PathBuf {
        std::env::home_dir().unwrap_or_default().join(".shibaflip.json")
    }

    /// 文件损坏时留一份备份，用默认值启动。
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read(path) else { return Self::default() };
        match serde_json::from_slice::<Value>(&text) {
            Ok(value) if value.is_object() => Self::parse(&value),
            _ => {
                let _ = std::fs::rename(path, path.with_extension("broken.json"));
                Self::default()
            }
        }
    }

    fn parse(value: &Value) -> Self {
        let mut found = Self::default();
        let object = |v: &Value| v.as_object().cloned().unwrap_or_default();
        found.count = value["count"].as_u64().map_or(3, |v| v.clamp(1, 1000) as usize);
        found.lan_code = value["lan_code"].as_str().unwrap_or_default().to_string();
        for (side, name) in object(&value["names"]) {
            if let (true, Some(name)) = (is_side(&side), name.as_str()) {
                found.names.insert(side, name.to_string());
            }
        }
        for (monitor, sides) in object(&value["inputs"]) {
            let sides = object(&sides).into_iter().filter(|(side, _)| is_side(side));
            let sides = sides.filter_map(|(side, v)| Some((side, u8::try_from(v.as_u64()?).ok()?))).collect();
            found.inputs.insert(monitor, sides);
        }
        let bar = &value["toolbar"];
        found.bar_shown = bar["show"].as_bool().unwrap_or(true);
        found.bar_autohide = bar["autohide"].as_bool() == Some(true);
        found.bar_at = bar["x"].as_i64().zip(bar["y"].as_i64()).map(|(x, y)| (x as i32, y as i32));
        found.place = clean_place(&value["place"]);
        found.remote = value["remote"].as_bool() == Some(true);
        found.full = value["view"]["full"].as_bool() != Some(false);
        found.audio = value["view"]["audio"].as_bool() != Some(false);
        let words = |v: &Value| -> Vec<String> {
            v.as_array().into_iter().flatten().filter_map(|s| Some(s.as_str()?.to_string())).collect()
        };
        for side in words(&value["view"]["windowed"]) {
            if is_side(&side) {
                found.windowed.insert(side);
            }
        }
        for side in words(&value["view"]["full_sides"]) {
            if is_side(&side) {
                found.full_sides.insert(side);
            }
        }
        (found.order, found.monitor_order) = (words(&value["order"]), words(&value["monitor_order"]));
        found.theme = match value["theme"].as_str() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            _ => Theme::Auto,
        };
        found.shortcut_mod = value["shortcut"].as_str().map(ShortcutMod::parse).unwrap_or_default();
        found.language = value["language"].as_str().unwrap_or_default().to_string();
        found.auto_update = value["update"]["auto"].as_bool() != Some(false);
        found.skip = value["update"]["skip"].as_str().unwrap_or_default().to_string();
        let known: Vec<String> = words(&value["known"]);
        found.known = known.iter().filter_map(|ip| ip.parse().ok()).take(16).collect();
        found.guided = value["guided"].as_bool() == Some(true);
        for side in words(&value["hidden"]) {
            if is_side(&side) {
                found.hidden.insert(side);
            }
        }
        let wan = &value["wan"];
        found.relay = wan["relay"].as_str().unwrap_or_default().trim().to_string();
        found.tunnel = wan["tunnel"].as_bool() == Some(true);
        for (side, endpoint) in object(&wan["endpoints"]) {
            if let (true, Some(addr)) = (is_side(&side), endpoint.as_str()) {
                let addr = addr.trim();
                if !addr.is_empty() {
                    found.endpoints.insert(side, addr.to_string());
                }
            }
        }
        let height = value["view"]["height"].as_u64().unwrap_or(0) as u32;
        found.height = if HEIGHTS.contains(&height) { height } else { 0 };
        if let Some(side) = value["this_pc"].as_str().filter(|s| found.sides().iter().any(|v| v == s)) {
            found.this_pc = side.to_string();
        }
        found
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let value = json!({
            "this_pc": self.this_pc, "count": self.count, "names": self.names, "lan_code": self.lan_code,
            "inputs": self.inputs, "place": self.place, "remote": self.remote,
            "toolbar": {"show": self.bar_shown, "autohide": self.bar_autohide, "x": self.bar_at.map(|p| p.0), "y": self.bar_at.map(|p| p.1)},
            "view": {"height": self.height, "full": self.full, "audio": self.audio, "windowed": self.windowed, "full_sides": self.full_sides},
            "known": self.known, "guided": self.guided, "order": self.order, "monitor_order": self.monitor_order, "language": self.language,
            "theme": match self.theme { Theme::Auto => "auto", Theme::Light => "light", Theme::Dark => "dark" },
            "shortcut": self.shortcut_mod.as_str(),
            "update": {"auto": self.auto_update, "skip": self.skip},
            "hidden": self.hidden,
            "wan": {"relay": self.relay, "endpoints": self.endpoints, "tunnel": self.tunnel},
        });
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&value)?)?;
        std::fs::rename(temporary, path)
    }

    pub fn sides(&self) -> Vec<String> {
        (0..self.count)
            .map(side_id)
            .filter(|s| *s == self.this_pc || !self.hidden.contains(s))
            .collect()
    }

    /// 添加一台电脑：优先恢复之前删除的空位，否则扩展数量并解除隐藏。
    pub fn add_side(&mut self) -> String {
        if let Some(restored) = (0..self.count).map(side_id).find(|s| self.hidden.contains(s)) {
            self.hidden.remove(&restored);
            return restored;
        }
        if self.count < 1000 {
            self.count += 1;
        }
        let added = side_id(self.count - 1);
        self.hidden.remove(&added);
        added
    }

    /// 判断指定电脑打开远程画面时是否使用全屏（标记为窗口模式或 Linux 主机默认走窗口模式）。
    pub fn prefers_full(&self, side: &str, peer_is_linux: bool) -> bool {
        if self.windowed.contains(side) {
            false
        } else if self.full_sides.contains(side) {
            true
        } else if peer_is_linux {
            false
        } else {
            self.full
        }
    }

    /// 显式设置某台电脑使用窗口模式还是全屏模式。
    pub fn set_windowed(&mut self, side: &str, windowed: bool) {
        if windowed {
            self.windowed.insert(side.to_string());
            self.full_sides.remove(side);
        } else {
            self.windowed.remove(side);
            self.full_sides.insert(side.to_string());
        }
    }

    /// 删除指定电脑（不能删除本机）：清理名称、远程地址、显示器配置，并在需要时收缩末尾数量。
    pub fn remove_side(&mut self, side: &str) -> bool {
        if side == self.this_pc || !self.sides().iter().any(|s| s == side) {
            return false;
        }
        self.names.remove(side);
        self.endpoints.remove(side);
        self.windowed.remove(side);
        self.full_sides.remove(side);
        self.order.retain(|s| s != side);
        for sides in self.inputs.values_mut() {
            sides.remove(side);
        }
        self.inputs.retain(|_, sides| !sides.is_empty());
        self.hidden.insert(side.to_string());
        // 清理末尾连续已隐藏的槽位，同时保留至少 1 台（本机）
        while self.count > 1 {
            let last = side_id(self.count - 1);
            if last != self.this_pc && self.hidden.contains(&last) {
                self.count -= 1;
            } else {
                break;
            }
        }
        true
    }

    /// 按用户排好的顺序。
    pub fn ordered(&self) -> Vec<String> {
        arrange(self.sides(), &self.order, |s| s)
    }

    pub fn name(&self, side: &str) -> String {
        self.names.get(side).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| tf("电脑 {}", &[&side]))
    }

    /// 记住一台电脑的地址，最近的在前。
    pub fn meet(&mut self, address: IpAddr) {
        if !self.known.contains(&address) {
            self.known.insert(0, address);
            self.known.truncate(16);
        }
    }

    /// 本机的名字：自己起的，没有时用系统里的电脑名。
    pub fn my_name(&self) -> String {
        let given = self.names.get(&self.this_pc).filter(|n| !n.is_empty()).cloned();
        given.unwrap_or_else(|| {
            let host = hostname::get().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
            clean_name(host.trim_end_matches(".local"))
        })
    }

    /// 刚好够列出这些代号，以及设过名字或接口的电脑。
    pub fn fit_count<'a>(&'a self, more: impl Iterator<Item = &'a String>) -> usize {
        let used = self.names.iter().filter(|(_, n)| !n.is_empty()).map(|(s, _)| s);
        let used = used.chain(self.inputs.values().flat_map(|sides| sides.keys())).chain([&self.this_pc]).chain(more);
        used.map(|side| side.bytes().fold(0, |n, b| n * 26 + (b - b'A') as usize + 1)).max().unwrap_or(0).clamp(1, 1000)
    }

    pub fn targets(&self, side: &str) -> BTreeMap<String, u8> {
        self.inputs.iter().filter_map(|(monitor, sides)| Some((monitor.clone(), *sides.get(side)?))).collect()
    }

    /// 本机拖动了悬浮条。时间只增不减，各台电脑时钟有误差时也以最后一次拖动为准。
    pub fn move_place(&mut self, x: f64, y: f64, time: f64) {
        self.place = Some([x, y, self.place.map_or(time, |p| time.max(p[2] + 0.001))]);
    }

    /// 别的电脑送来的位置，比自己的新才采用。
    pub fn accept_place(&mut self, place: [f64; 3]) -> bool {
        let newer = self.place.is_none_or(|p| place[2] > p[2]);
        if newer {
            self.place = Some(place);
        }
        newer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("shibaflip-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("s.json")
    }

    #[test]
    fn side_names() {
        assert_eq!([0, 25, 26, 701, 702].map(side_id), ["A", "Z", "AA", "ZZ", "AAA"]);
        assert!(is_side("AB") && !is_side("") && !is_side("a") && !is_side("A1"));
    }

    #[test]
    fn round_trip() {
        let path = file("trip");
        let mut settings = Settings { count: 60, this_pc: "BH".into(), remote: true, height: 1080, ..Default::default() };
        settings.names.insert("B".into(), "书房".into());
        settings.relay = "https://relay.example.com".into();
        settings.endpoints.insert("B".into(), "https://demo.trycloudflare.com".into());
        settings.tunnel = true;
        settings.inputs.entry("m1".into()).or_default().insert("BH".into(), 18);
        settings.bar_at = Some((-7, 3));
        settings.move_place(0.5, 0.25, 10.0);
        settings.save(&path).unwrap();
        let again = Settings::load(&path);
        assert_eq!(again, settings);
        assert_eq!((again.name("B"), again.name("C")), ("书房".into(), "电脑 C".into()));
        assert_eq!(again.targets("BH"), BTreeMap::from([("m1".into(), 18)]));
    }

    #[test]
    fn old_and_broken_files() {
        let path = file("broken");
        std::fs::write(&path, r#"{"this_pc":"Z","count":"x","inputs":{"m":{"A":17,"b":1,"C":999}},"view":{"height":5}}"#)
            .unwrap();
        let found = Settings::load(&path);
        assert_eq!((found.this_pc.as_str(), found.count, found.height, found.full), ("A", 3, 0, true));
        assert_eq!(found.inputs["m"], BTreeMap::from([("A".into(), 17)]));
        std::fs::write(&path, "{oops").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(path.with_extension("broken.json").exists());
    }

    #[test]
    fn last_drag_wins_even_with_wrong_clock() {
        let (mut a, mut b) = (Settings::default(), Settings::default());
        a.move_place(0.1, 0.2, 2000.0);
        assert!(b.accept_place(a.place.unwrap()));
        b.move_place(0.9, 0.8, 1950.0); // b 的时钟慢 50 秒
        assert!(a.accept_place(b.place.unwrap()));
        assert!(!b.accept_place(a.place.unwrap()));
        assert_eq!(a.place.unwrap()[..2], [0.9, 0.8]);
        for bad in ["null", "[1,2]", "[2,0,1]", "[\"a\",0,1]", "[0,0,1e12]", "{}"] {
            assert_eq!(clean_place(&serde_json::from_str(bad).unwrap()), None, "{bad}");
        }
    }

    #[test]
    fn remove_and_add_sides() {
        let mut s = Settings { count: 3, this_pc: "A".into(), ..Default::default() };
        assert!(!s.remove_side("A")); // 不能删除本机
        assert!(s.remove_side("B")); // 删除中间电脑后保持 A、C
        assert_eq!(s.sides(), vec!["A", "C"]);
        assert!(s.remove_side("C")); // 删到只剩本机也可以
        assert_eq!(s.sides(), vec!["A"]);
        assert_eq!(s.count, 1);
        assert_eq!(s.add_side(), "B");
        assert_eq!(s.sides(), vec!["A", "B"]);
        // Linux 主机默认走窗口模式，手动切全屏后覆盖默认行为
        assert!(s.prefers_full("B", false));
        assert!(!s.prefers_full("B", true));
        s.set_windowed("B", true);
        assert!(!s.prefers_full("B", false));
        s.set_windowed("B", false);
        assert!(s.prefers_full("B", true));
    }
}
