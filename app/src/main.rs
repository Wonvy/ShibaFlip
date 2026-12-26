//! 双击运行，每台电脑都要装。不打开窗口、直接切换：shibaflip --switch B
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod ui;

use shibaflip::lang::{self, t, tf};
use shibaflip::monitors::{Monitors, SystemMonitors};
use shibaflip::settings::{Settings, is_side};
use shibaflip::switcher::{Hands, flip};
use shibaflip::{code, control, desktop, host, lan, link, relay, tunnel};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

/// 命令行切换时没有盒子，只切显示器并通知其他电脑。
struct Once(Option<Arc<lan::Lan>>);

impl Hands for Once {
    fn box_connected(&self) -> bool {
        false
    }
    fn move_box(&self, _side: &str) {}
    fn move_monitors(&self, targets: &BTreeMap<String, u8>) -> Vec<String> {
        SystemMonitors.apply(targets)
    }
    fn tell_others(&self, side: &str) -> Option<usize> {
        self.0.as_ref().map(|lan| {
            lan.flip(side);
            1 // 刚启动，还不知道有几台在线
        })
    }
}

/// 软件开着就交给它，没开就自己切。
fn switch_once(side: &str) -> String {
    if control::ask(&format!("FLIP {side}"), control::PORT) {
        return t("已交给正在运行的 ShibaFlip").into();
    }
    let settings = Settings::load(&Settings::default_path());
    if !settings.sides().iter().any(|s| s == side) {
        return tf("设置里还没有电脑 {}", &[&side]);
    }
    let lan = (!settings.lan_code.is_empty())
        .then(|| lan::Lan::start(&settings.lan_code, lan::Info { place: settings.place, known: settings.known.clone(), ..Default::default() }, Arc::new(|_| ())));
    flip(&settings, &BTreeMap::new(), &Once(lan.and_then(Result::ok)), side, true)
}

/// 无界面后台被控模式（适合 NAS / Proxmox Linux 虚拟机或开机 systemd 自启）。
fn run_host_daemon(args: &[&str]) -> String {
    let path = Settings::default_path();
    let mut settings = Settings::load(&path);
    let mut changed = false;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--code" if i + 1 < args.len() => {
                settings.lan_code = code::tidy(args[i + 1]);
                settings.remote = true;
                settings.guided = true;
                changed = true;
                i += 2;
            }
            "--side" if i + 1 < args.len() => {
                let s = args[i + 1].to_uppercase();
                if is_side(&s) {
                    settings.this_pc = s.clone();
                    settings.hidden.remove(&s);
                    settings.count = settings.count.max(settings.fit_count([].iter()));
                    changed = true;
                }
                i += 2;
            }
            "--name" if i + 1 < args.len() => {
                let name = shibaflip::pair::clean_name(args[i + 1]);
                if !name.is_empty() {
                    settings.names.insert(settings.this_pc.clone(), name);
                    changed = true;
                }
                i += 2;
            }
            "--relay" if i + 1 < args.len() => {
                settings.relay = args[i + 1].trim().to_string();
                changed = true;
                i += 2;
            }
            "--tunnel" => {
                settings.tunnel = true;
                changed = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if changed {
        if let Err(err) = settings.save(&path) {
            return format!("Failed to save settings {}: {err}", path.display());
        }
    }
    if !code::is_strong(&settings.lan_code) {
        return "No strong pairing code configured yet. Run with: shibaflip --host --code <PAIR_CODE> [--side C] [--name Debian] [--relay <URL>]".into();
    }
    let Some(desk) = desktop::current() else {
        return "Desktop capture unavailable (on Linux, ensure DISPLAY is set and you are using an Xorg/X11 session)".into();
    };
    let notify: shibaflip::Notify = Arc::new(|event| {
        if let shibaflip::Event::Tunnel(tunnel::TunnelState::Ready(url)) = event {
            println!("cloudflared quick tunnel ready: {url}");
        }
    });
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, link::PORT));
    let host_srv = match host::Host::start(&settings.lan_code, desk, notify.clone(), address) {
        Ok(h) => h,
        Err(err) => return format!("Failed to start remote host on {address}: {err}"),
    };
    let info = lan::Info {
        side: settings.this_pc.clone(),
        port: host_srv.port(),
        place: settings.place,
        name: settings.my_name(),
        known: settings.known.clone(),
    };
    let _lan = lan::Lan::start(&settings.lan_code, info, notify.clone()).ok();
    let _relay = (!settings.relay.is_empty()).then(|| {
        relay::Relay::start(
            &settings.relay,
            &settings.lan_code,
            settings.this_pc.clone(),
            settings.my_name(),
            true,
            notify.clone(),
            Some(host_srv.incoming_handler()),
        )
    });
    let _tunnel = settings.tunnel.then(|| tunnel::Tunnel::start(host_srv.port(), notify.clone()).ok()).flatten();
    println!(
        "ShibaFlip host running: side={} name={} tcp={} relay={} tunnel={}",
        settings.this_pc,
        settings.my_name(),
        host_srv.port(),
        if settings.relay.is_empty() { "off" } else { &settings.relay },
        settings.tunnel
    );
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

fn main() {
    shibaflip::log::init();
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        shibaflip::log::error("panic", format!("thread '{name}' panicked: {info}"));
    }));
    shibaflip::log::info(
        "app",
        format!(
            "starting ShibaFlip v{} ({}/{})",
            shibaflip::update::VERSION,
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    lang::choose(&Settings::load(&Settings::default_path()).language, &lang::folder());
    let answer = match words.as_slice() {
        [] => None,
        ["--updated"] => {
            // 等旧版本退出，否则会以为软件已经开着
            for _ in 0..40 {
                if std::net::UdpSocket::bind(("127.0.0.1", control::PORT)).is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            std::thread::spawn(shibaflip::update::clean);
            None
        }
        ["--switch", side] if is_side(&side.to_uppercase()) => Some(switch_once(&side.to_uppercase())),
        ["--host", rest @ ..] => Some(run_host_daemon(rest)),
        _ => Some(t("用法：shibaflip [--switch 电脑代号]，代号是 A、B、C 这样的字母").into()),
    };
    if let Some(answer) = answer {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
            let _ = AttachConsole(ATTACH_PARENT_PROCESS); // 从命令行运行时把结果写回去
        }
        if !answer.is_empty() {
            println!("{answer}");
        }
        return;
    }
    if !control::ask("SHOW", control::PORT) {
        ui::run().expect("无法打开窗口"); // 已经开着时，上面那句会唤出它
    }
}
