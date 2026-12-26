//! 内置 cloudflared 隧道管理：一键拉起 Cloudflare Quick Tunnel（无需账号），把本机 47655 暴露为 https://xxx.trycloudflare.com。
//!
//! 对端电脑无需安装 cloudflared，直接在 ShibaFlip 里填入该地址即可通过 TLS WebSocket + Noise 端到端加密远程访问。
use crate::{Event, Notify, log};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TunnelState {
    #[default]
    Off,
    Starting,
    Ready(String),
    Error(String),
}

/// 查找系统里的 cloudflared 可执行文件。
pub fn find_binary() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        let exe = if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" };
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    #[cfg(windows)]
    let fallbacks = [
        PathBuf::from(r"C:\Program Files (x86)\cloudflared\cloudflared.exe"),
        PathBuf::from(r"C:\Program Files\cloudflared\cloudflared.exe"),
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(r"Microsoft\WinGet\Links\cloudflared.exe"),
    ];
    #[cfg(target_os = "macos")]
    let fallbacks = [
        PathBuf::from("/opt/homebrew/bin/cloudflared"),
        PathBuf::from("/usr/local/bin/cloudflared"),
    ];
    #[cfg(not(any(windows, target_os = "macos")))]
    let fallbacks = [PathBuf::from("/usr/bin/cloudflared"), PathBuf::from("/usr/local/bin/cloudflared")];

    fallbacks.into_iter().find(|p| p.is_file())
}

/// 从 cloudflared 日志行中提取 https://xxx.trycloudflare.com 地址。
pub fn extract_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | '\'' | ')' | ']'))
        .unwrap_or(rest.len());
    let candidate = &rest[..end];
    candidate.contains(".trycloudflare.com").then(|| candidate.to_string())
}

pub struct Tunnel {
    stopping: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    reader: Option<JoinHandle<()>>,
}

impl Tunnel {
    pub fn start(port: u16, notify: Notify) -> Result<Self, String> {
        let bin = find_binary().ok_or_else(|| {
            if cfg!(windows) {
                "cloudflared not found (install: winget install Cloudflare.cloudflared)".to_string()
            } else {
                "cloudflared not found (install: brew install cloudflared)".to_string()
            }
        })?;
        log::info("tunnel", format!("starting {} for 127.0.0.1:{port}", bin.display()));
        notify(Event::Tunnel(TunnelState::Starting));

        let mut cmd = Command::new(&bin);
        cmd.args(["tunnel", "--no-autoupdate", "--url", &format!("http://127.0.0.1:{port}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| format!("failed to start cloudflared: {e}"))?;
        let stderr = child.stderr.take().ok_or_else(|| "failed to capture cloudflared stderr".to_string())?;
        let stopping = Arc::new(AtomicBool::new(false));
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let (stop_flag, cb_notify) = (stopping.clone(), notify);

        let reader = thread::Builder::new()
            .name("cloudflared".into())
            .spawn(move || {
                let mut announced = false;
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if stop_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    if !announced && let Some(url) = extract_url(&line) {
                        announced = true;
                        log::info("tunnel", format!("cloudflared quick tunnel ready: {url}"));
                        cb_notify(Event::Tunnel(TunnelState::Ready(url)));
                    }
                }
                if !stop_flag.load(Ordering::SeqCst) {
                    log::warn("tunnel", "cloudflared exited unexpectedly");
                    cb_notify(Event::Tunnel(TunnelState::Error("cloudflared exited".into())));
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self { stopping, child: child_slot, reader: Some(reader) })
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(h) = self.reader.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_trycloudflare_url() {
        let line = "2026-12-26T08:00:00Z INF |  https://quiet-river-42.trycloudflare.com  |";
        assert_eq!(extract_url(line), Some("https://quiet-river-42.trycloudflare.com".into()));
        assert_eq!(extract_url("2026-12-26 INF Starting tunnel"), None);
    }
}
