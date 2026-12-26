//! 第一次连接两台电脑：在局域网里互相找到，输入对方屏幕上的六位数字，长配对码由软件自动交换。
//!
//! 六位数字用 SPAKE2 核对：别人录下通信也算不出数字，每次尝试只能猜一个，猜错就换新的。
use crate::lan::shout;
use crate::lang::t;
use crate::settings::{is_side, side_id};
use crate::{Event, Notify, code, link, log};
use serde_json::{Value, json};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47656;
/// 猜错这么多次就不再接受，重新打开窗口才行。
const MAX_WRONG: usize = 10;
const MESSAGE: usize = 33;

/// 名字来自网络，去掉怪字符，太长的截断。
pub fn clean_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(24).collect::<String>().trim().to_string()
}

/// 配对时告诉对方的情况。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Offer {
    pub name: String,
    /// 已经在用的配对码，没有时为空。
    pub code: String,
    pub side: String,
    /// 其他电脑：代号 -> 名字。
    pub others: BTreeMap<String, String>,
    /// 现在在线的其他电脑。
    pub peers: usize,
}

/// 配对的结果，两边算出来的是同一套。
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub code: String,
    /// 本机的代号。
    pub side: String,
    pub other: String,
    /// 所有电脑的名字，包括本机。
    pub names: BTreeMap<String, String>,
    pub address: IpAddr,
}

impl Offer {
    fn write(&self) -> String {
        json!({"name": self.name, "code": self.code, "side": self.side, "others": self.others, "peers": self.peers}).to_string()
    }

    fn read(data: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(data).ok()?;
        let word = |key: &str| value[key].as_str().map(str::to_string);
        let others = value["others"].as_object()?.iter().filter(|(side, _)| is_side(side));
        Some(Self {
            name: clean_name(&word("name")?),
            code: word("code").filter(|c| c.is_empty() || code::is_strong(c))?,
            side: word("side").filter(|s| is_side(s))?,
            others: others.filter_map(|(s, n)| Some((s.clone(), clean_name(n.as_str()?)))).collect(),
            peers: value["peers"].as_u64()? as usize,
        })
    }

    fn taken(&self) -> BTreeSet<&String> {
        self.others.keys().chain([&self.side]).collect()
    }
}

/// 谁加入谁：在线同伴多的一组留下，一样多时用被连接的那一组。加入的一方代号重复时换一个。
fn decide(caller: &Offer, answerer: &Offer, address: IpAddr, me_calling: bool) -> Outcome {
    let caller_stays = !caller.code.is_empty() && (answerer.code.is_empty() || caller.peers > answerer.peers);
    let (stay, join) = if caller_stays { (caller, answerer) } else { (answerer, caller) };
    let taken = stay.taken();
    let side = if taken.contains(&join.side) {
        (0..).map(side_id).find(|s| !taken.contains(s)).unwrap_or_default()
    } else {
        join.side.clone()
    };
    let mut names = stay.others.clone();
    names.insert(stay.side.clone(), stay.name.clone());
    names.insert(side.clone(), join.name.clone());
    let (mine, other) = if caller_stays == me_calling { (stay.side.clone(), side) } else { (side, stay.side.clone()) };
    Outcome { code: stay.code.clone(), side: mine, other, names, address }
}

/// 核对数字，得到只有双方知道的钥匙，写成配对码的样子。
fn agree(stream: &mut TcpStream, digits: &str, calling: bool) -> io::Result<String> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let names = (Identity::new(b"shibaflip caller"), Identity::new(b"shibaflip answerer"));
    let password = Password::new(digits.as_bytes());
    let (state, message) = if calling {
        Spake2::<Ed25519Group>::start_a(&password, &names.0, &names.1)
    } else {
        Spake2::<Ed25519Group>::start_b(&password, &names.0, &names.1)
    };
    let mut theirs = [0; MESSAGE];
    if calling {
        stream.write_all(&message)?;
    }
    stream.read_exact(&mut theirs)?;
    if !calling {
        stream.write_all(&message)?;
    }
    let key = state.finish(&theirs).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    Ok(code::from_secret(&key))
}

/// 主动连接的一方：先说自己的情况，再听对方的。
fn trade(stream: TcpStream, key: &str, mine: &Offer) -> io::Result<Outcome> {
    let address = stream.peer_addr()?.ip();
    let (outlet, mut inlet) = link::open(stream, key, false, 65536)?;
    outlet.send(b'J', mine.write().as_bytes());
    let theirs = Offer::read(&inlet.receive()?.1).ok_or(io::ErrorKind::InvalidData)?;
    // 等对方也收到，两边才一起生效
    outlet.send(b'J', b"ok");
    inlet.receive()?;
    Ok(decide(mine, &theirs, address, true))
}

/// 被连接的一方。双方都还没有配对码时，由它准备一个。
fn reply(stream: TcpStream, key: &str, mine: &Offer) -> io::Result<Outcome> {
    let address = stream.peer_addr()?.ip();
    let (outlet, mut inlet) = link::open(stream, key, true, 65536)?;
    let theirs = Offer::read(&inlet.receive()?.1).ok_or(io::ErrorKind::InvalidData)?;
    let mut mine = mine.clone();
    if mine.code.is_empty() && theirs.code.is_empty() {
        mine.code = code::generate();
    }
    outlet.send(b'J', mine.write().as_bytes());
    inlet.receive()?;
    outlet.send(b'J', b"ok");
    thread::sleep(Duration::from_millis(200)); // 让最后一句送到，再断开
    Ok(decide(&theirs, &mine, address, false))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: SocketAddr,
}

struct Inside {
    digits: String,
    wrong: usize,
    found: HashMap<String, (Found, Instant)>,
}

struct Shared {
    offer: Offer,
    inside: Mutex<Inside>,
    notify: Notify,
    stopping: AtomicBool,
}

/// 只在配对窗口开着时存在，关掉窗口别人就找不到这台电脑，也不能配对。
pub struct Pair {
    shared: Arc<Shared>,
    address: SocketAddr,
    handles: Vec<JoinHandle<()>>,
}

fn new_digits() -> String {
    format!("{:06}", u64::from_be_bytes(code::random::<8>()) % 1_000_000)
}

impl Pair {
    pub fn start(offer: Offer, notify: Notify) -> io::Result<Self> {
        Self::start_at(offer, notify, PORT, SocketAddr::from((Ipv4Addr::BROADCAST, PORT)))
    }

    /// 指定端口和发送目标，测试时用。
    pub fn start_at(offer: Offer, notify: Notify, port: u16, to: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        let address = listener.local_addr()?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, address.port()))?;
        socket.set_broadcast(true)?;
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        log::info("pair", format!("started on tcp+udp {address} (name='{}', side={})", offer.name, offer.side));
        let inside = Inside { digits: new_digits(), wrong: 0, found: HashMap::new() };
        let shared = Arc::new(Shared { offer, inside: Mutex::new(inside), notify, stopping: AtomicBool::new(false) });
        let (finder, answerer) = (shared.clone(), shared.clone());
        let h1 = thread::spawn(move || finder.find(&socket, address.port(), to));
        let h2 = thread::spawn(move || answerer.answer(&listener));
        Ok(Self { shared, address, handles: vec![h1, h2] })
    }

    pub fn digits(&self) -> String {
        self.shared.inside.lock().unwrap().digits.clone()
    }

    pub fn found(&self) -> Vec<Found> {
        let mut list: Vec<_> = self.shared.inside.lock().unwrap().found.values().map(|f| f.0.clone()).collect();
        list.sort_by(|a, b| (&a.name, a.address).cmp(&(&b.name, b.address)));
        list
    }

    /// 用对方屏幕上的数字连接。结果用 Event::Paired 送回。
    pub fn join(&self, address: SocketAddr, digits: &str) {
        let (shared, digits) = (self.shared.clone(), digits.to_string());
        thread::spawn(move || {
            let result = shared.call(address, &digits);
            if !shared.stopping.load(Ordering::SeqCst) {
                (shared.notify)(Event::Paired(result));
            }
        });
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        // 同时唤醒 TCP 和 UDP 线程并等待退出，确保端口立刻释放
        let _ = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.address.port())), Duration::from_millis(300));
        if let Ok(sock) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
            let _ = sock.send_to(&[], (Ipv4Addr::LOCALHOST, self.address.port()));
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
        log::info("pair", format!("stopped on {}", self.address));
    }
}

impl Shared {
    fn call(&self, address: SocketAddr, digits: &str) -> Result<Outcome, String> {
        const NO_ANSWER: &str = "连不上那台电脑，请看看它的防火墙有没有允许 ShibaFlip";
        log::info("pair", format!("calling {address}"));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(4)).map_err(|err| {
            log::warn("pair", format!("tcp connect {address} failed: {err}"));
            t(NO_ANSWER)
        })?;
        let key = agree(&mut stream, digits, true).map_err(|err| {
            log::warn("pair", format!("spake2 agree with {address} failed: {err}"));
            t("对方没有回应，请在那台电脑上重新打开配对窗口")
        })?;
        trade(stream, &key, &self.offer).map_err(|err| {
            log::warn("pair", format!("offer trade with {address} failed: {err}"));
            t("数字不对，请输入那台电脑上现在显示的数字").into()
        })
    }

    fn answer(&self, listener: &TcpListener) {
        for stream in listener.incoming() {
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut stream) = stream else {
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            let peer = stream.peer_addr().map_or_else(|_| "unknown".into(), |a| a.to_string());
            let digits = {
                let inside = self.inside.lock().unwrap();
                if inside.wrong >= MAX_WRONG {
                    log::warn("pair", format!("rejecting {peer}: max wrong attempts reached"));
                    continue;
                }
                inside.digits.clone()
            };
            let Ok(key) = agree(&mut stream, &digits, false) else {
                log::warn("pair", format!("spake2 agree failed from {peer}"));
                continue;
            };
            match reply(stream, &key, &self.offer) {
                Ok(outcome) => {
                    log::info("pair", format!("paired with {peer} -> me={} other={}", outcome.side, outcome.other));
                    if !self.stopping.load(Ordering::SeqCst) {
                        (self.notify)(Event::Paired(Ok(outcome)));
                    }
                }
                Err(err) => {
                    log::warn("pair", format!("pairing failed from {peer}: {err}"));
                    let mut inside = self.inside.lock().unwrap();
                    (inside.digits, inside.wrong) = (new_digits(), inside.wrong + 1);
                    drop(inside);
                    (self.notify)(Event::Redraw);
                }
            }
        }
    }

    /// 每两秒喊一声，也听别人喊。只说名字，不说别的。
    fn find(&self, socket: &UdpSocket, port: u16, to: SocketAddr) {
        let me: String = code::random::<8>().iter().map(|b| format!("{b:02x}")).collect();
        let hello = json!({"shibaflip": "pair", "id": me, "name": self.offer.name, "port": port}).to_string();
        let (mut next, mut buffer) = (Instant::now(), [0; 1024]);
        while !self.stopping.load(Ordering::SeqCst) {
            if Instant::now() >= next {
                next = Instant::now() + Duration::from_secs(2);
                shout(socket, hello.as_bytes(), to);
            }
            let heard = match socket.recv_from(&mut buffer) {
                Ok((0, _)) => None,
                Ok((length, sender)) => hear(&buffer[..length], sender).filter(|(id, _)| *id != me),
                Err(error) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => None,
                Err(_) => {
                    thread::sleep(Duration::from_millis(100));
                    None
                }
            };
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            let mut inside = self.inside.lock().unwrap();
            let before = inside.found.len();
            inside.found.retain(|_, (_, time)| time.elapsed() < Duration::from_secs(7));
            let mut changed = inside.found.len() != before;
            if let Some((id, found)) = heard
                && (inside.found.len() < 50 || inside.found.contains_key(&id))
            {
                // 同一台电脑可能从几块网卡喊过来，用先听到的那个地址
                let entry = inside.found.entry(id).or_insert_with(|| {
                    changed = true;
                    log::info("pair", format!("discovered peer '{}' at {}", found.name, found.address));
                    (found, Instant::now())
                });
                entry.1 = Instant::now();
            }
            drop(inside);
            if changed {
                (self.notify)(Event::Redraw);
            }
        }
    }
}

fn hear(packet: &[u8], sender: SocketAddr) -> Option<(String, Found)> {
    let value: Value = serde_json::from_slice(packet).ok()?;
    if value["shibaflip"] != "pair" {
        return None;
    }
    let id = value["id"].as_str().filter(|id| id.len() == 16)?.to_string();
    let port = u16::try_from(value["port"].as_u64()?).ok()?;
    Some((id, Found { name: clean_name(value["name"].as_str()?), address: SocketAddr::new(sender.ip(), port) }))
}

/// 本机在局域网里的地址，告诉用户时用。
pub fn my_addresses() -> Vec<Ipv4Addr> {
    let cards = if_addrs::get_if_addrs().unwrap_or_default().into_iter();
    let mut list: Vec<Ipv4Addr> = cards
        .filter_map(|card| match card.ip() {
            IpAddr::V4(ip) if ip.is_private() => Some(ip),
            _ => None,
        })
        .collect();
    list.sort_by_key(|ip| ip.octets()[0] != 192);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    fn offer(name: &str, code: &str, side: &str, others: &[(&str, &str)], peers: usize) -> Offer {
        let others = others.iter().map(|(s, n)| (s.to_string(), n.to_string())).collect();
        Offer { name: name.into(), code: code.into(), side: side.into(), others, peers }
    }

    fn start(offer: Offer, to: SocketAddr) -> (Pair, Receiver<Event>) {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        (Pair::start_at(offer, Arc::new(move |e| drop(sender.lock().unwrap().send(e))), 0, to).unwrap(), events)
    }

    fn result(events: &Receiver<Event>) -> Result<Outcome, String> {
        loop {
            if let Event::Paired(result) = events.recv_timeout(Duration::from_secs(8)).unwrap() {
                return result;
            }
        }
    }

    fn until(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(6);
        while !done() {
            assert!(Instant::now() < end, "等不到结果");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn local(pair: &Pair) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], pair.address.port()))
    }

    #[test]
    fn two_new_computers() {
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 9));
        let (a, a_events) = start(offer("客厅", "", "A", &[], 0), nowhere);
        let (b, b_events) = start(offer("书房", "", "A", &[], 0), local(&a));
        until(|| !a.found().is_empty());
        assert_eq!(a.found()[0].name, "书房");
        let target = SocketAddr::from(([127, 0, 0, 1], a.found()[0].address.port()));
        // 猜错一次：连不上，而且对方换了新数字
        let old = b.digits();
        a.join(target, if old == "123456" { "654321" } else { "123456" });
        assert!(result(&a_events).is_err());
        until(|| b.digits() != old);
        a.join(target, &b.digits());
        let (mine, theirs) = (result(&a_events).unwrap(), result(&b_events).unwrap());
        assert!(code::is_strong(&mine.code));
        assert_eq!((&mine.code, &mine.names), (&theirs.code, &theirs.names));
        assert_eq!((mine.side.as_str(), mine.other.as_str()), ("B", "A")); // 两台都叫 A，后来的换成 B
        assert_eq!((theirs.side.as_str(), theirs.other.as_str()), ("A", "B"));
        assert_eq!((mine.names["A"].as_str(), mine.names["B"].as_str()), ("书房", "客厅"));
    }

    #[test]
    fn who_joins_whom() {
        let ip = IpAddr::from([10, 0, 0, 1]);
        let (one, two) = (code::generate(), code::generate());
        let group = offer("甲", &one, "B", &[("A", "乙"), ("C", "丙")], 2);
        let new = offer("新", "", "A", &[], 0);
        let seen = decide(&group, &new, ip, true);
        assert_eq!((seen.code.as_str(), seen.side.as_str(), seen.other.as_str(), seen.names.len()), (one.as_str(), "B", "D", 4));
        let seen = decide(&new, &group, ip, true);
        assert_eq!((seen.code.as_str(), seen.side.as_str(), seen.other.as_str()), (one.as_str(), "D", "B"));
        // 两边都有配对码：同伴多的留下
        let alone = offer("独", &two, "E", &[], 0);
        assert_eq!(decide(&group, &alone, ip, false), Outcome { side: "E".into(), other: "B".into(), ..decide(&alone, &group, ip, true) });
        assert_eq!(decide(&alone, &group, ip, true).code, one);
    }

    #[test]
    fn stops_after_many_wrong_guesses() {
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 9));
        let ((a, a_events), (b, _events)) = (start(offer("a", "", "A", &[], 0), nowhere), start(offer("b", "", "A", &[], 0), nowhere));
        for _ in 0..MAX_WRONG {
            a.join(local(&b), "not it");
            assert!(result(&a_events).is_err());
        }
        a.join(local(&b), &b.digits());
        assert!(result(&a_events).is_err()); // 数字对了也不行
    }

    #[test]
    fn junk_is_ignored() {
        let from = SocketAddr::from(([10, 0, 0, 1], 5));
        for junk in ["", "{}", r#"{"shibaflip":"pair"}"#, r#"{"shibaflip":"pair","id":"0123456789abcdef","name":"a","port":70000}"#] {
            assert!(hear(junk.as_bytes(), from).is_none());
        }
        assert_eq!(clean_name("a\nb\u{7}"), "ab");
        assert!(Offer::read(br#"{"name":"a","code":"weak","side":"A","others":{},"peers":0}"#).is_none());
    }
}
