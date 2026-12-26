//! 局域网发现和联动。UDP 广播，不需要服务器；每条消息都用配对码签名。
use crate::pair::clean_name;
use crate::settings::{clean_place, is_side, now};
use crate::{Event, Notify, code};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const PORT: u16 = 47653;
const HELLO_EVERY: Duration = Duration::from_secs(5);
const PEER_TIMEOUT: Duration = Duration::from_secs(16);
/// 两台电脑的时钟最多允许差两分钟。
const MAX_AGE: f64 = 120.0;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 打包和验证消息，不涉及网络。
pub struct Sealer {
    key: [u8; 32],
    me: String,
    seen: Mutex<HashMap<String, f64>>,
}

impl Sealer {
    pub fn new(pair_code: &str) -> Self {
        Self { key: code::key("ShibaFlip", pair_code), me: hex(&code::random::<8>()), seen: Mutex::default() }
    }

    fn mac(&self, body: &str) -> Hmac<Sha256> {
        <Hmac<Sha256> as Mac>::new_from_slice(&self.key).unwrap().chain_update(body)
    }

    pub fn pack(&self, command: &str, target: Value, time: f64) -> Vec<u8> {
        let body = json!({"from": self.me, "cmd": command, "target": target, "time": time,
                          "nonce": hex(&code::random::<8>())})
        .to_string();
        let sign = hex(&self.mac(&body).finalize().into_bytes());
        json!({"body": body, "sign": sign}).to_string().into_bytes()
    }

    /// 是自己人的消息，但时间差得太多。
    fn is_late(&self, packet: &[u8], now: f64) -> bool {
        let read = || {
            let outer: Value = serde_json::from_slice(packet).ok()?;
            let message: Value = serde_json::from_str(outer["body"].as_str()?).ok()?;
            let time = message["time"].as_f64().filter(|time| (now - time).abs() > MAX_AGE)?;
            // 按它自己的时间重新核对签名
            Sealer { key: self.key, me: self.me.clone(), seen: Mutex::default() }.unpack(packet, time)
        };
        read().is_some()
    }

    /// 只返回可信、没过期、第一次见到的消息：(来自谁, 命令, 内容)。
    pub fn unpack(&self, packet: &[u8], now: f64) -> Option<(String, String, Value)> {
        let outer: Value = serde_json::from_slice(packet).ok()?;
        let (body, sign) = (outer["body"].as_str()?, outer["sign"].as_str()?);
        let sign: Vec<u8> =
            (0..sign.len()).step_by(2).map(|i| u8::from_str_radix(sign.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
        self.mac(body).verify_slice(&sign).ok()?;
        let message: Value = serde_json::from_str(body).ok()?;
        let (from, nonce) = (message["from"].as_str()?, message["nonce"].as_str()?);
        if from == self.me || (now - message["time"].as_f64()?).abs() > MAX_AGE {
            return None;
        }
        let mut seen = self.seen.lock().unwrap();
        seen.retain(|_, time| now - *time < 2.0 * MAX_AGE);
        if seen.insert(nonce.to_string(), now).is_some() {
            return None;
        }
        Some((from.to_string(), message["cmd"].as_str()?.to_string(), message["target"].clone()))
    }
}

/// 广播一条消息。
pub fn shout(socket: &UdpSocket, packet: &[u8], to: SocketAddr) {
    let _ = socket.send_to(packet, to); // 断网时不影响本机切换
    // 装了虚拟机或 VPN 时，系统可能只往虚拟网卡广播，所以每块网卡都发一次；重复的会被忽略
    for card in if_addrs::get_if_addrs().unwrap_or_default() {
        if let (IpAddr::V4(address), false) = (card.ip(), card.is_loopback())
            && let Ok(socket) = UdpSocket::bind((address, 0))
        {
            let _ = socket.set_broadcast(true);
            let _ = socket.send_to(packet, to);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    /// 端口 0 表示它不允许远程。
    pub address: SocketAddr,
    pub name: String,
}

/// 每次问候都带上的内容，刚开机或刚唤醒的电脑也能跟上。
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub side: String,
    /// 0 = 不允许远程。
    pub port: u16,
    pub place: Option<[f64; 3]>,
    pub name: String,
    /// 以前见过的电脑。有些路由器不转发广播，所以也直接发给它们。
    pub known: Vec<IpAddr>,
}

pub struct Lan {
    sealer: Sealer,
    socket: UdpSocket,
    to: SocketAddr,
    info: Mutex<Info>,
    peers: AtomicUsize,
    stopping: AtomicBool,
}

impl Lan {
    pub fn start(pair_code: &str, info: Info, notify: Notify) -> std::io::Result<Arc<Self>> {
        Self::start_at(pair_code, info, notify, PORT, SocketAddr::from((Ipv4Addr::BROADCAST, PORT)))
    }

    /// 指定端口和发送目标，测试时用。
    pub fn start_at(pair_code: &str, info: Info, notify: Notify, port: u16, to: SocketAddr) -> std::io::Result<Arc<Self>> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
        socket.set_broadcast(true)?;
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        let lan = Arc::new(Self {
            sealer: Sealer::new(pair_code),
            socket,
            to,
            info: Mutex::new(info),
            peers: AtomicUsize::new(0),
            stopping: AtomicBool::new(false),
        });
        let worker = lan.clone();
        thread::spawn(move || worker.run(notify));
        Ok(lan)
    }

    pub fn peers(&self) -> usize {
        self.peers.load(Ordering::Relaxed)
    }

    fn send(&self, packet: &[u8]) {
        shout(&self.socket, packet, self.to);
        for ip in self.info.lock().unwrap().known.clone() {
            let _ = self.socket.send_to(packet, (ip, self.to.port()));
        }
    }

    pub fn update(&self, change: impl FnOnce(&mut Info)) {
        change(&mut self.info.lock().unwrap());
        self.hello();
    }

    fn hello(&self) {
        let info = self.info.lock().unwrap().clone();
        let target = json!({"side": info.side, "port": info.port, "place": info.place, "name": info.name});
        self.send(&self.sealer.pack("HELLO", target, now()));
    }

    pub fn flip(&self, side: &str) {
        let packet = self.sealer.pack("FLIP", json!(side), now());
        for _ in 0..3 {
            self.send(&packet); // UDP 可能丢包
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
    }

    fn run(&self, notify: Notify) {
        let mut peers: HashMap<String, Instant> = HashMap::new();
        let mut found: BTreeMap<String, (String, Peer)> = BTreeMap::new();
        let (mut next, mut buffer, mut warned) = (Instant::now(), [0; 2048], false);
        while !self.stopping.load(Ordering::Relaxed) {
            if Instant::now() >= next {
                next = Instant::now() + HELLO_EVERY;
                self.hello();
            }
            let received = match self.socket.recv_from(&mut buffer) {
                Ok((length, sender)) => {
                    let message = self.sealer.unpack(&buffer[..length], now());
                    if message.is_none() && !warned && self.sealer.is_late(&buffer[..length], now()) {
                        warned = true;
                        notify(Event::WrongClock);
                    }
                    message.map(|m| (m, sender))
                }
                Err(error) if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => None,
                Err(_) => {
                    thread::sleep(Duration::from_millis(100));
                    None
                }
            };
            let (before, sides) = (peers.len(), found.clone());
            let mut flip = None;
            if let Some(((from, command, target), sender)) = received {
                if peers.insert(from.clone(), Instant::now()).is_none() {
                    next = Instant::now(); // 刚出现的电脑，马上回一声
                }
                if command == "HELLO" {
                    if let Some(place) = clean_place(&target["place"]) {
                        notify(Event::Place(place));
                    }
                    let port = target["port"].as_u64().and_then(|p| u16::try_from(p).ok());
                    if let (Some(side), Some(port)) = (target["side"].as_str().filter(|s| is_side(s)), port) {
                        if *side == *self.info.lock().unwrap().side && from < self.sealer.me {
                            notify(Event::Clash); // 两台里只有一台换
                        }
                        let name = clean_name(target["name"].as_str().unwrap_or_default());
                        found.insert(from, (side.to_string(), Peer { address: SocketAddr::new(sender.ip(), port), name }));
                    }
                } else if command == "FLIP" {
                    flip = target.as_str().filter(|s| is_side(s)).map(str::to_string);
                }
            }
            peers.retain(|_, time| time.elapsed() < PEER_TIMEOUT);
            found.retain(|peer, _| peers.contains_key(peer));
            if peers.len() != before {
                self.peers.store(peers.len(), Ordering::Relaxed);
                notify(Event::Peers(peers.len()));
            }
            if found != sides {
                notify(Event::Sides(found.values().cloned().collect()));
            }
            if let Some(side) = flip {
                notify(Event::LanFlip(side));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn trusts_same_code_once() {
        let (a, b, stranger) = (Sealer::new("secret1"), Sealer::new("secret1"), Sealer::new("other12"));
        let packet = a.pack("FLIP", json!("B"), 1000.0);
        assert!(stranger.unpack(&packet, 1000.0).is_none());
        assert!(a.unpack(&packet, 1000.0).is_none()); // 自己发的
        let changed = String::from_utf8(packet.clone()).unwrap().replace("FLIP", "FLOP");
        assert!(b.unpack(changed.as_bytes(), 1000.0).is_none());
        assert!(b.unpack(&packet, 1200.0).is_none()); // 过期
        assert!(b.is_late(&packet, 1200.0) && !b.is_late(&packet, 1100.0) && !stranger.is_late(&packet, 1200.0));
        assert_eq!(b.unpack(&packet, 1100.0).unwrap().2, "B");
        assert!(b.unpack(&packet, 1100.0).is_none()); // 重放
        for junk in ["", "{}", "[]", "null", "{\"body\":1}", "{\"body\":\"x\",\"sign\":\"é\"}"] {
            assert!(b.unpack(junk.as_bytes(), 1000.0).is_none(), "{junk}");
        }
    }

    #[test]
    fn over_real_sockets() {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        let notify: Notify = Arc::new(move |e| drop(sender.lock().unwrap().send(e)));
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 9));
        let info = Info { side: "A".into(), ..Default::default() };
        let receiver = Lan::start_at("secret1", info, notify, 0, nowhere).unwrap();
        let to = SocketAddr::from(([127, 0, 0, 1], receiver.socket.local_addr().unwrap().port()));
        let info = Info { side: "B".into(), port: 5, place: Some([0.5, 0.1, 9.0]), name: "书房".into(), ..Default::default() };
        let other = Lan::start_at("secret1", info, Arc::new(|_| ()), 0, to).unwrap();
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), Event::Place([0.5, 0.1, 9.0]));
        assert_eq!(next(), Event::Peers(1));
        let Event::Sides(sides) = next() else { panic!() };
        assert_eq!((sides.len(), sides["B"].address.port(), sides["B"].name.as_str()), (1, 5, "书房"));
        other.flip("C");
        assert_eq!(next(), Event::LanFlip("C".into()));
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err()); // 三次重发只算一次
        receiver.stop();
        other.stop();
    }
}
