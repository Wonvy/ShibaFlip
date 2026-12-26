//! 运行日志：写入 ~/.shibaflip.log，超过 2 MB 自动轮转，方便排查连接和切换问题。
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(not(windows))]
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 2 * 1024 * 1024;

static TARGET: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn default_path() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join(".shibaflip.log")
}

pub fn path() -> PathBuf {
    TARGET.lock().unwrap().clone().unwrap_or_else(default_path)
}

/// 启动时调用一次，开启默认日志文件；单元测试不调用时不会写入用户目录。
pub fn init() {
    init_at(default_path());
}

pub fn init_at(path: PathBuf) {
    *TARGET.lock().unwrap() = Some(path);
}

pub fn info(tag: &str, message: impl AsRef<str>) {
    write("INFO", tag, message.as_ref());
}

pub fn warn(tag: &str, message: impl AsRef<str>) {
    write("WARN", tag, message.as_ref());
}

pub fn error(tag: &str, message: impl AsRef<str>) {
    write("ERROR", tag, message.as_ref());
}

fn write(level: &str, tag: &str, message: &str) {
    let guard = TARGET.lock().unwrap();
    let Some(path) = guard.as_ref() else { return };
    write_to(path, level, tag, message);
    drop(guard);
}

fn write_to(path: &Path, level: &str, tag: &str, message: &str) {
    rotate_if_large(path);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{} [{level}] [{tag}] {message}", timestamp());
    }
}

fn rotate_if_large(path: &Path) {
    if fs::metadata(path).is_ok_and(|meta| meta.len() >= MAX_BYTES) {
        let backup = path.with_extension("old.log");
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(path, backup);
    }
}

/// 用系统编辑器打开日志文件（不存在时会先创建空文件）。
pub fn open() {
    let file = path();
    if !file.exists() {
        let _ = OpenOptions::new().create(true).append(true).open(&file);
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("notepad.exe").arg(&file).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-t").arg(&file).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&file).spawn();
    }
}

#[cfg(windows)]
fn timestamp() -> String {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(st: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin { year: 0, month: 0, day_of_week: 0, day: 0, hour: 0, minute: 0, second: 0, milliseconds: 0 };
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.year, st.month, st.day, st.hour, st.minute, st.second, st.milliseconds
    )
}

#[cfg(not(windows))]
fn timestamp() -> String {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();
    let ms = dur.subsec_millis();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}.{ms:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_rotates() {
        let dir = std::env::temp_dir().join(format!("shibaflip-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("test.log");
        write_to(&file, "INFO", "test", "hello world");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("[INFO] [test] hello world"), "{text}");

        // 触发轮转
        fs::write(&file, vec![b'x'; MAX_BYTES as usize + 16]).unwrap();
        write_to(&file, "WARN", "test", "after rotate");
        assert!(file.with_extension("old.log").exists());
        let fresh = fs::read_to_string(&file).unwrap();
        assert!(fresh.contains("[WARN] [test] after rotate") && fresh.len() < 256);

        let _ = fs::remove_dir_all(&dir);
    }
}
