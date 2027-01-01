//! 在线更新：到 GitHub 的发布页看有没有新版本，核对校验值后换掉自己。
use crate::lang::{t, tf};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 编译时可以另外指定，用来测试更新。
pub const VERSION: &str = match option_env!("SHIBAFLIP_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
pub const PAGE: &str = "https://github.com/Wonvy/ShibaFlip/releases";
const LIST: &str = "https://api.github.com/repos/Wonvy/ShibaFlip/releases?per_page=20";
const FILE: &str = if cfg!(target_os = "macos") {
    "ShibaFlip-mac.zip"
} else if cfg!(target_os = "linux") {
    "shibaflip-linux-x86_64"
} else {
    "shibaflip.exe"
};
const LARGEST: u64 = 200 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub published_at: Option<String>,
    link: String,
    sha256: String,
    size: u64,
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let list: Vec<u64> = version.trim_start_matches('v').split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    list.try_into().ok()
}

/// 从发布列表里挑出比 current 新的最高版本。没有适合这个系统的文件，或没有校验值的不算。
fn pick(list: &Value, current: &str, file: &str) -> Option<Release> {
    let one = |release: &Value| {
        let version = release["tag_name"].as_str()?.trim_start_matches('v');
        if release["draft"] == true || numbers(version)? <= numbers(current)? {
            return None;
        }
        let asset = release["assets"].as_array()?.iter().find(|a| a["name"] == file)?;
        let link = asset["browser_download_url"].as_str().filter(|l| l.starts_with(&format!("{PAGE}/download/")))?;
        let published_at = release["published_at"]
            .as_str()
            .map(str::trim)
            .filter(|s| s.len() >= 10)
            .map(|s| s.chars().take(10).collect());
        Some(Release {
            version: version.to_string(),
            notes: release["body"].as_str().unwrap_or_default().replace('\r', ""),
            published_at,
            link: link.to_string(),
            sha256: asset["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase(),
            size: asset["size"].as_u64().filter(|s| (1..LARGEST).contains(s))?,
        })
    };
    list.as_array()?.iter().filter_map(one).max_by_key(|r| numbers(&r.version))
}

fn agent(limit: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder().tls_config(tls).https_only(true).timeout_global(Some(limit)).user_agent("ShibaFlip").build().into()
}

/// 有新版本时返回它。
pub fn check() -> Result<Option<Release>, String> {
    let read = || agent(Duration::from_secs(20)).get(LIST).call()?.body_mut().read_to_string();
    let text = read().map_err(|e| e.to_string())?;
    let list = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(pick(&list, VERSION, FILE))
}

fn download(release: &Release, mut progress: impl FnMut(f32)) -> Result<Vec<u8>, String> {
    let mut answer = agent(Duration::from_secs(1800)).get(&release.link).call().map_err(|e| e.to_string())?;
    let mut reader = answer.body_mut().with_config().limit(LARGEST).reader();
    let (mut data, mut part) = (Vec::with_capacity(release.size as usize), vec![0; 1 << 16]);
    loop {
        let length = reader.read(&mut part).map_err(|e| e.to_string())?;
        if length == 0 {
            break;
        }
        data.extend_from_slice(&part[..length]);
        progress((data.len() as f32 / release.size as f32).min(1.0));
    }
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if sum == release.sha256 { Ok(data) } else { Err(t("下载的文件不完整，请再试一次").into()) }
}

/// 下载并换掉自己。返回要重新打开的程序。
pub fn install(release: &Release, mut progress: impl FnMut(f32)) -> Result<PathBuf, String> {
    let target = target()?;
    let data = download(release, |share| progress((share * 0.95).min(0.95)))?;
    progress(1.0);
    replace(&target, &data).map_err(|e| tf("不能替换旧文件：{}", &[&e]))?;
    Ok(target)
}

/// 要被换掉的东西：Windows 上是程序文件，Mac 上是整个 ShibaFlip.app。
fn target() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if cfg!(target_os = "macos") {
        if me.components().any(|c| c.as_os_str() == "AppTranslocation") {
            return Err(t("请先把 ShibaFlip 拖到“应用程序”文件夹，再更新").into());
        }
        let bundle = me.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
        return bundle.map(Path::to_path_buf).ok_or_else(|| t("找不到 ShibaFlip.app").into());
    }
    Ok(me)
}

fn beside(target: &Path, end: &str) -> PathBuf {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!(".{name}.{end}"))
}

fn discard(path: &Path) -> std::io::Result<()> {
    if path.is_dir() { fs::remove_dir_all(path) } else if path.exists() { fs::remove_file(path) } else { Ok(()) }
}

/// 新的先放在旁边，再改名换过去；中途出错会换回来。正在运行的程序不能覆盖，但可以改名。
fn replace(target: &Path, data: &[u8]) -> std::io::Result<()> {
    let (new, old) = (beside(target, "new"), beside(target, "old"));
    discard(&new)?;
    discard(&old)?;
    let ready = if cfg!(target_os = "macos") && target.extension().is_some_and(|e| e == "app") {
        unpack(&new, data)
    } else {
        fs::write(&new, data).and_then(|_| {
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
            }
            Ok(new.clone())
        })
    };
    let moved = ready.and_then(|ready| {
        fs::rename(target, &old)?;
        fs::rename(ready, target).inspect_err(|_| drop(fs::rename(&old, target)))
    });
    if moved.is_err() || new.is_dir() {
        let _ = discard(&new);
    }
    moved
}

/// 用系统自带的命令解开，才能保住签名。
fn unpack(folder: &Path, data: &[u8]) -> std::io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let zip = folder.join("new.zip");
    fs::write(&zip, data)?;
    let done = std::process::Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(folder).status()?;
    let app = folder.join("ShibaFlip.app");
    if done.success() && app.join("Contents/MacOS/shibaflip").exists() {
        Ok(app)
    } else {
        Err(std::io::Error::other(t("下载的文件不完整，请再试一次")))
    }
}

/// 打开换好的新版本。
pub fn restart(target: &Path) -> std::io::Result<()> {
    use std::process::Command;
    let mut command = if cfg!(target_os = "macos") {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-n").arg(target).arg("--args");
        open
    } else {
        Command::new(target)
    };
    command.arg("--updated").spawn().map(drop)
}

/// 更新后第一次启动：删掉旧版本。旧程序刚退出时文件可能还占用着，所以多试几次。
pub fn clean() {
    if let Ok(target) = target() {
        for _ in 0..20 {
            if discard(&beside(&target, "old")).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// 发布说明里先写中文，再写英文，中间用这一行隔开。
pub fn notes(whole: &str, chinese: bool) -> &str {
    match whole.split_once("<!-- English -->") {
        Some((first, second)) => if chinese { first.trim() } else { second.trim() },
        None => whole.trim(),
    }
}

/// 用系统默认浏览器打开指定 http/https 链接。
pub fn open_url(url: &str) {
    let Some(url) = crate::update_ad::valid_http_url(url) else { return };
    let program = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    let _ = std::process::Command::new(program).arg(url).spawn();
}

/// 用浏览器打开下载页。
pub fn open_page() {
    open_url(PAGE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, link: &str) -> Value {
        let asset = json!({"name": "a.exe", "size": 10, "digest": "sha256:AB", "browser_download_url": link});
        json!({"tag_name": tag, "draft": false, "body": "说明", "published_at": "2027-01-02T03:04:05Z", "assets": [asset]})
    }

    #[test]
    fn picks_the_newest_that_fits() {
        let good = format!("{PAGE}/download/x/a.exe");
        let list = json!([release("v0.9.0", &good), release("v0.10.0", &good), release("nightly", &good), release("v0.2.0", &good)]);
        let picked = pick(&list, "0.4.0", "a.exe").unwrap();
        assert_eq!(picked.version, "0.10.0");
        assert_eq!(picked.published_at.as_deref(), Some("2027-01-02"));
        assert_eq!(pick(&list, "0.10.0", "a.exe"), None);
        assert_eq!(pick(&list, "0.4.0", "b.exe"), None);
        assert_eq!(pick(&json!([release("v9.0.0", "https://example.com/a.exe")]), "0.4.0", "a.exe"), None);
        assert_eq!(pick(&json!({"message": "rate limited"}), "0.4.0", "a.exe"), None);
    }

    #[test]
    fn swaps_files_and_keeps_the_old_one() {
        let folder = std::env::temp_dir().join(format!("shibaflip-update-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let target = folder.join("shibaflip.exe");
        fs::write(&target, "old").unwrap();
        for text in ["new", "newer"] {
            replace(&target, text.as_bytes()).unwrap();
            assert_eq!(fs::read_to_string(&target).unwrap(), text);
        }
        assert_eq!(fs::read_to_string(beside(&target, "old")).unwrap(), "new");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn notes_in_two_languages() {
        let both = "中文\n<!-- English -->\nEnglish";
        assert_eq!((notes(both, true), notes(both, false), notes("只有一种", false)), ("中文", "English", "只有一种"));
    }

    /// 真的联网下载，所以平时不运行：cargo test -- --ignored
    #[test]
    #[ignore]
    fn downloads_the_real_release() {
        let text = agent(Duration::from_secs(20)).get(LIST).call().unwrap().body_mut().read_to_string().unwrap();
        let found = pick(&serde_json::from_str(&text).unwrap(), "0.0.1", "shibaflip.exe").unwrap();
        let mut last = 0.0;
        assert_eq!(download(&found, |p| last = p).unwrap().len() as u64, found.size);
        assert_eq!(last, 1.0);
    }
}
