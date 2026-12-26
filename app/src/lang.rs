//! 界面文字。代码里写中文，其他语言按中文原文查表；用户可以导出、修改后再导入。
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, RwLock};

const LARGEST: u64 = 1 << 20;
const FALLBACK: &str = include_str!("../languages/en.json");

/// 一种语言：名字，以及 中文原文 -> 译文。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pack {
    pub name: String,
    texts: BTreeMap<String, String>,
}

static ENGLISH: LazyLock<Pack> = LazyLock::new(|| Pack::parse(FALLBACK).expect("自带的英文文件有错"));
/// None 是中文，也就是原文。
static NOW: RwLock<Option<&'static Pack>> = RwLock::new(None);

fn holes(text: &str) -> usize {
    text.matches("{}").count()
}

impl Pack {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "这不是 ShibaFlip 的语言文件";
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| BAD)?;
        let name = value["language"].as_str().map(str::trim).filter(|n| (1..=30).contains(&n.chars().count())).ok_or(BAD)?;
        let texts = value["texts"].as_object().ok_or(BAD)?.iter();
        // 空着的，或 {} 数量不对的，当作没有翻译
        let texts = texts.filter_map(|(k, v)| Some((k.clone(), v.as_str().filter(|v| !v.is_empty() && holes(v) == holes(k))?.into())));
        Ok(Self { name: name.to_string(), texts: texts.collect() })
    }

    pub fn write(&self) -> String {
        serde_json::to_string_pretty(&json!({"language": self.name, "texts": self.texts})).unwrap_or_default() + "\n"
    }
}

/// 换成当前语言。没有翻译时用英文，再没有就用原文。
pub fn t(text: &'static str) -> &'static str {
    let Some(pack) = *NOW.read().unwrap() else { return text };
    pack.texts.get(text).or_else(|| ENGLISH.texts.get(text)).map_or(text, String::as_str)
}

pub fn chinese() -> bool {
    NOW.read().unwrap().is_none()
}

/// 把 {} 依次换成后面的内容。
pub fn tf(text: &'static str, values: &[&dyn Display]) -> String {
    let mut parts = t(text).split("{}");
    let mut whole = parts.next().unwrap_or_default().to_string();
    for (n, part) in parts.enumerate() {
        if let Some(value) = values.get(n) {
            whole += &value.to_string();
        }
        whole += part;
    }
    whole
}

pub fn folder() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join(".shibaflip-languages")
}

fn read(path: &Path) -> Result<Pack, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > LARGEST {
        return Err(t("文件太大").into());
    }
    Pack::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?).map_err(|e| t(e).to_string())
}

/// 导入过的语言。
pub fn imported(folder: &Path) -> Vec<Pack> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    let mut packs: Vec<Pack> = files.filter(|p| p.extension().is_some_and(|e| e == "json")).filter_map(|p| read(&p).ok()).collect();
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    packs
}

/// 导入一个文件，返回它的名字。同名的会被替换。
pub fn import(file: &Path, folder: &Path) -> Result<String, String> {
    let mut pack = read(file)?;
    if ["中文", "English"].contains(&pack.name.as_str()) {
        pack.name += " *"; // 自带的两种一直保留
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let id: String = Sha256::digest(&pack.name).iter().take(8).map(|b| format!("{b:02x}")).collect();
    std::fs::write(folder.join(id + ".json"), pack.write()).map_err(|e| e.to_string())?;
    Ok(pack.name)
}

/// 把当前语言的全部文字写进文件，作为翻译的底稿。
pub fn export(file: &Path) -> std::io::Result<()> {
    let now = *NOW.read().unwrap();
    let texts = ENGLISH.texts.iter().map(|(key, english)| {
        let text = now.map_or(key, |pack| pack.texts.get(key).unwrap_or(english));
        (key.clone(), text.clone())
    });
    let pack = Pack { name: now.map_or("中文", |p| &p.name).into(), texts: texts.collect() };
    std::fs::write(file, pack.write())
}

/// 有人的 Windows 用英文界面，但装了中文输入法，这时也用中文。
fn types_chinese() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};
        let mut list = [HKL::default(); 32];
        let count = unsafe { GetKeyboardLayoutList(Some(&mut list)) }.max(0) as usize;
        list[..count.min(32)].iter().any(|layout| layout.0 as usize & 0x3FF == 0x04)
    }
    #[cfg(not(windows))]
    false
}

/// choice：空的跟随系统，zh、en，或导入的语言的名字。
pub fn choose(choice: &str, folder: &Path) {
    let chinese = || sys_locale::get_locales().any(|l| l.to_lowercase().starts_with("zh")) || types_chinese();
    let pack: Option<&'static Pack> = match choice {
        "zh" => None,
        "" if chinese() => None,
        "" | "en" => Some(&ENGLISH),
        // 换语言的次数很少，留在内存里没有关系
        name => Some(imported(folder).into_iter().find(|p| p.name == name).map_or(&*ENGLISH, |p| Box::leak(Box::new(p)))),
    };
    *NOW.write().unwrap() = pack;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 源代码里用到的每一句都要有英文，英文里也不能有多余的。
    #[test]
    fn english_is_complete() {
        let mut used = std::collections::BTreeSet::new();
        let mut folders = vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(folder) = folders.pop() {
            for path in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let code = std::fs::read_to_string(&path).unwrap();
                // GitHub 的 Windows 上换行多一个 \r
                let code = code.replace('\r', "");
                let code = code.split("#[cfg(test)]\nmod tests").next().unwrap();
                for line in code.lines().map(|l| l.split(" // ").next().unwrap()).filter(|l| !l.trim_start().starts_with("//")) {
                    for text in line.split('"').skip(1).step_by(2) {
                        if text.chars().any(|c| ('\u{3001}'..='\u{9fff}').contains(&c)) {
                            used.insert(text.to_string());
                        }
                    }
                }
            }
        }
        // 这几句只写给程序员看，或本来就该是中文
        let skip = ["自带的英文文件有错", "中文", "无法打开窗口", "锁屏", "配对码不够强", "配对码不同", "消息太长", "内容被改动过", "尺寸都在范围内", "系统无法提供随机数"];
        let missing: Vec<_> = used.iter().filter(|t| !ENGLISH.texts.contains_key(*t) && !skip.contains(&t.as_str())).collect();
        assert!(missing.is_empty(), "缺少英文：{missing:#?}");
        let extra: Vec<_> = ENGLISH.texts.keys().filter(|t| !used.contains(*t)).collect();
        assert!(extra.is_empty(), "多余的英文：{extra:#?}");
    }

    #[test]
    fn export_edit_import() {
        let folder = std::env::temp_dir().join(format!("shibaflip-lang-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (file, packs) = (folder.join("out.json"), folder.join("packs"));
        export(&file).unwrap(); // 测试时没有选过语言，所以是中文
        let text = std::fs::read_to_string(&file).unwrap();
        let mut value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((&value["language"], &value["texts"]["设置"]), (&json!("中文"), &json!("设置")));
        assert_eq!(import(&file, &packs).unwrap(), "中文 *");
        value["language"] = json!("Français");
        value["texts"]["设置"] = json!("Réglages");
        value["texts"]["电脑 {}"] = json!("少了位置");
        std::fs::write(&file, value.to_string()).unwrap();
        assert_eq!(import(&file, &packs).unwrap(), "Français");
        let list = imported(&packs);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].texts["设置"], "Réglages");
        assert!(!list[0].texts.contains_key("电脑 {}"));
        std::fs::write(&file, "{}").unwrap();
        assert!(import(&file, &packs).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
