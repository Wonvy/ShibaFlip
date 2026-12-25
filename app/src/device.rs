//! 与 ShibaFlip 盒子的串口通信。没有盒子时只是安静地等着。
use crate::{Event, Notify};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const USB_VENDOR: u16 = 0x2E8A; // 树莓派 Pico
const HELLO: &str = "SHIBAFLIP 3";

#[derive(Debug, Clone, PartialEq)]
pub enum BoxEvent {
    Connected,
    Disconnected,
    /// 当前接通的电脑，以及每台有没有电。盒子报告几台就是几台。
    State(String, BTreeMap<String, bool>),
    /// 盒子按钮或遥控器要求切换。
    Request(String),
    Switched(String),
    Error(String),
}

pub fn parse(line: &str) -> Option<BoxEvent> {
    let side = |text: &str| (text.len() == 1 && ("A"..="F").contains(&text)).then(|| text.to_string());
    let words: Vec<&str> = line.split(' ').collect();
    match words[..] {
        ["REQ", target] => Some(BoxEvent::Request(side(target)?)),
        ["OK", target] => Some(BoxEvent::Switched(side(target)?)),
        ["ERR", ..] => Some(BoxEvent::Error(words[1..].join(" "))),
        ["STATE", active, ref power @ ..] if power.len() == 3 || power.len() == 6 => {
            let on = |v: &&str| match *v {
                "0" => Some(false),
                "1" => Some(true),
                _ => None,
            };
            let power = power.iter().map(on).collect::<Option<Vec<_>>>()?;
            Some(BoxEvent::State(side(active)?, ('A'..='F').map(String::from).zip(power).collect()))
        }
        _ => None,
    }
}

pub trait Port: Read + Write {}
impl<T: Read + Write> Port for T {}

/// 只列出 Pico，不去碰其他串口设备。
fn open_ports() -> Vec<Box<dyn Port>> {
    let ours = |p: &serialport::SerialPortInfo| match &p.port_type {
        serialport::SerialPortType::UsbPort(usb) => usb.vid == USB_VENDOR,
        _ => false,
    };
    let open = |p: serialport::SerialPortInfo| {
        let mut port = serialport::new(p.port_name, 115_200).timeout(Duration::from_millis(50)).open().ok()?;
        port.write_data_terminal_ready(true).ok()?;
        Some(Box::new(port) as Box<dyn Port>)
    };
    serialport::available_ports().unwrap_or_default().into_iter().filter(ours).filter_map(open).collect()
}

pub struct Device {
    connected: Arc<AtomicBool>,
    outgoing: Mutex<Sender<String>>,
}

impl Device {
    pub fn start(notify: Notify) -> Self {
        Self::start_with(notify, open_ports)
    }

    fn start_with(notify: Notify, mut ports: impl FnMut() -> Vec<Box<dyn Port>> + Send + 'static) -> Self {
        let (outgoing, commands) = channel();
        let connected = Arc::new(AtomicBool::new(false));
        let flag = connected.clone();
        thread::spawn(move || {
            loop {
                for mut port in ports() {
                    let _ = session(&mut *port, &commands, &flag, &notify); // 切换后盒子会从这台电脑消失，属于正常
                    if flag.swap(false, Ordering::SeqCst) {
                        notify(Event::Box(BoxEvent::Disconnected));
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
        Self { connected, outgoing: Mutex::new(outgoing) }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn switch(&self, side: &str) {
        let _ = self.outgoing.lock().unwrap().send(format!("SWITCH {side}"));
    }
}

fn session(port: &mut dyn Port, commands: &Receiver<String>, connected: &AtomicBool, notify: &Notify) -> std::io::Result<()> {
    port.write_all(b"\nID?\n")?;
    let (started, mut asked) = (Instant::now(), Instant::now());
    let (mut pending, mut buffer) = (vec![], [0; 128]);
    loop {
        match port.read(&mut buffer) {
            Ok(length) => pending.extend(&buffer[..length]),
            Err(error) if error.kind() == ErrorKind::TimedOut => {}
            Err(error) => return Err(error),
        }
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).trim().to_string();
            if line == HELLO {
                commands.try_iter().for_each(drop); // 丢掉断线期间积压的旧命令
                connected.store(true, Ordering::SeqCst);
                notify(Event::Box(BoxEvent::Connected));
                port.write_all(b"STATUS\n")?;
            } else if connected.load(Ordering::SeqCst)
                && let Some(event) = parse(&line)
            {
                notify(Event::Box(event));
            }
        }
        if !connected.load(Ordering::SeqCst) {
            if started.elapsed() > Duration::from_secs(2) || pending.len() > 4096 {
                return Ok(()); // 不是 ShibaFlip
            }
            continue;
        }
        for command in commands.try_iter() {
            port.write_all(format!("{command}\n").as_bytes())?;
        }
        if asked.elapsed() > Duration::from_secs(2) {
            asked = Instant::now();
            port.write_all(b"STATUS\n")?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn lines() {
        let Some(BoxEvent::State(active, power)) = parse("STATE B 1 1 0") else { panic!() };
        assert_eq!((active.as_str(), power.len(), power["B"], power["C"]), ("B", 3, true, false));
        assert!(matches!(parse("STATE F 0 0 0 0 0 1"), Some(BoxEvent::State(_, p)) if p.len() == 6));
        assert_eq!(parse("ERR NOPOWER"), Some(BoxEvent::Error("NOPOWER".into())));
        for bad in ["STATE B 1 1", "STATE G 1 1 1", "STATE B 1 1 2", "REQ", "REQ AB", "OK Z", "", "hello"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    /// 按固件的规则回答；切换以后就像真的盒子一样断开。
    #[derive(Default)]
    struct FakeBox(VecDeque<u8>, bool);

    impl Write for FakeBox {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            for line in String::from_utf8_lossy(data).lines() {
                let answer: &[u8] = match line {
                    "ID?" => b"SHIBAFLIP 3\r\n",
                    "STATUS" => b"STATE A 1 1 0\r\n",
                    "SWITCH B" => {
                        self.1 = true;
                        b"OK B\r\n"
                    }
                    _ => b"",
                };
                self.0.extend(answer);
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Read for FakeBox {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                thread::sleep(Duration::from_millis(5));
                return Err(if self.1 { ErrorKind::BrokenPipe } else { ErrorKind::TimedOut }.into());
            }
            self.0.read(buffer)
        }
    }

    #[test]
    fn conversation() {
        let (sender, events) = channel();
        let (sender, mut first) = (Mutex::new(sender), true);
        let ports = move || {
            let list: Vec<Box<dyn Port>> = if first { vec![Box::new(FakeBox::default())] } else { vec![] };
            first = false;
            list
        };
        let device = Device::start_with(Arc::new(move |e| drop(sender.lock().unwrap().send(e))), ports);
        let next = || match events.recv_timeout(Duration::from_secs(3)).unwrap() {
            Event::Box(event) => event,
            other => panic!("{other:?}"),
        };
        assert_eq!(next(), BoxEvent::Connected);
        assert!(matches!(next(), BoxEvent::State(side, _) if side == "A"));
        device.switch("B");
        assert_eq!((next(), next()), (BoxEvent::Switched("B".into()), BoxEvent::Disconnected));
        assert!(!device.is_connected());
    }
}
