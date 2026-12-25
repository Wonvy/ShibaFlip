//! 本机控制口：重复打开时唤出已有的悬浮条，命令行 --switch 也走这里。只监听 127.0.0.1。
use crate::{Event, Notify, settings::is_side};
use std::net::{Ipv4Addr, UdpSocket};
use std::thread;
use std::time::Duration;

pub const PORT: u16 = 47654;
const REPLY: &[u8] = b"SHIBAFLIP OK";

/// 把命令交给正在运行的软件；没有在运行时返回 false。
pub fn ask(command: &str, port: u16) -> bool {
    let ask = || -> std::io::Result<bool> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        socket.send_to(command.as_bytes(), (Ipv4Addr::LOCALHOST, port))?;
        let mut buffer = [0; 64];
        let length = socket.recv(&mut buffer)?;
        Ok(&buffer[..length] == REPLY)
    };
    ask().unwrap_or(false)
}

/// 返回实际使用的端口。
pub fn listen(port: u16, notify: Notify) -> std::io::Result<u16> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = socket.local_addr()?.port();
    thread::spawn(move || {
        let mut buffer = [0; 64];
        loop {
            let Ok((length, sender)) = socket.recv_from(&mut buffer) else {
                thread::sleep(Duration::from_millis(20)); // Windows：提问的程序已经退出
                continue;
            };
            let command = String::from_utf8_lossy(&buffer[..length]).into_owned();
            match command.split_once(' ') {
                None if command == "SHOW" => notify(Event::Show),
                Some(("FLIP", side)) if is_side(side) => notify(Event::Flip(side.to_string())),
                _ => continue,
            }
            let _ = socket.send_to(REPLY, sender);
        }
    });
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex, mpsc::channel};

    #[test]
    fn commands() {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        let port = listen(0, Arc::new(move |e| drop(sender.lock().unwrap().send(e)))).unwrap();
        assert!(ask("FLIP B", port) && ask("SHOW", port) && !ask("FLIP b;rm", port));
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::Flip("B".into()), Event::Show]);
    }
}
