//! 远程画面用的加密连接：Noise NNpsk0。
//!
//! 配对码就是密钥，不一样就握不了手；每次连接另有临时密钥，录下来以后也解不开。
//! 每条消息：1 字节种类 + 4 字节长度 + 内容，切成小段加密发送。
use crate::code;
use snow::{Builder, StatelessTransportState};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

pub const PORT: u16 = 47655;
const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"ShibaFlip 3";
const PIECE: usize = 60_000;
const TAG: usize = 16;
const PING: u8 = b'P';
const PING_EVERY: Duration = Duration::from_secs(2);
/// 这么久没有消息就算断线。
const SILENCE: Duration = Duration::from_secs(8);

fn bad(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.to_string())
}

fn write_piece(stream: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    let mut packet = Vec::with_capacity(data.len() + 2);
    packet.extend((data.len() as u16).to_be_bytes());
    packet.extend(data);
    stream.write_all(&packet)
}

fn read_piece(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> io::Result<()> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    buffer.resize(u16::from_be_bytes(length) as usize, 0);
    stream.read_exact(buffer)
}

/// 完成握手。配对码不同时返回错误。
fn secure(stream: &mut TcpStream, pair_code: &str, server: bool) -> io::Result<StatelessTransportState> {
    if !code::is_strong(pair_code) {
        return Err(bad("配对码不够强"));
    }
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(SILENCE))?;
    let key = code::key("ShibaFlip remote", pair_code);
    let noise = |_| bad("配对码不同");
    let builder = Builder::new(PATTERN.parse().map_err(noise)?).psk(0, &key).map_err(noise)?;
    let builder = builder.prologue(PROLOGUE).map_err(noise)?;
    let mut state = if server { builder.build_responder() } else { builder.build_initiator() }.map_err(noise)?;
    let (mut packet, mut scratch) = (Vec::new(), [0; 256]);
    for step in 0..2 {
        if (step == 0) != server {
            let length = state.write_message(&[], &mut scratch).map_err(noise)?;
            write_piece(stream, &scratch[..length])?;
        } else {
            read_piece(stream, &mut packet)?;
            state.read_message(&packet, &mut scratch).map_err(noise)?;
        }
    }
    state.into_stateless_transport_mode().map_err(noise)
}

struct Queue {
    /// 高优先级：键鼠、视频帧、音频、控制与文本剪贴板。
    high: VecDeque<Vec<u8>>,
    /// 低优先级：大文件剪贴板分片，绝不阻塞实时键鼠/音视频。
    bulk: VecDeque<Vec<u8>>,
    closed: bool,
}

struct Shared {
    stream: TcpStream,
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// 发送的一头，可以复制到各个线程里用。
#[derive(Clone)]
pub struct Outlet(Arc<Shared>);

impl Outlet {
    fn pack(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut message = Vec::with_capacity(payload.len() + 5);
        message.push(kind);
        message.extend((payload.len() as u32).to_be_bytes());
        message.extend(payload);
        message
    }

    pub fn send(&self, kind: u8, payload: &[u8]) {
        let mut queue = self.0.queue.lock().unwrap();
        if !queue.closed {
            queue.high.push_back(Self::pack(kind, payload));
            self.0.wake.notify_one();
        }
    }

    /// 低优先级发送（用于文件分片），在高优先级队列空闲时发出。
    pub fn send_bulk(&self, kind: u8, payload: &[u8]) {
        let mut queue = self.0.queue.lock().unwrap();
        if !queue.closed {
            queue.bulk.push_back(Self::pack(kind, payload));
            self.0.wake.notify_one();
        }
    }

    /// 低优先级队列当前积压条数，方便文件发送线程做背压限速。
    pub fn bulk_queued(&self) -> usize {
        self.0.queue.lock().unwrap().bulk.len()
    }

    pub fn close(&self) {
        let mut queue = self.0.queue.lock().unwrap();
        queue.closed = true;
        queue.high.clear();
        queue.bulk.clear();
        self.0.wake.notify_all();
        drop(queue);
        let _ = self.0.stream.shutdown(Shutdown::Both);
    }

    pub fn is_closed(&self) -> bool {
        self.0.queue.lock().unwrap().closed
    }
}

/// 接收的一头。
pub struct Inlet {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    outlet: Outlet,
    limit: usize,
    nonce: u64,
    packet: Vec<u8>,
    waiting: Vec<u8>,
}

fn write_all(mut stream: TcpStream, noise: Arc<StatelessTransportState>, shared: Arc<Shared>) {
    let (mut nonce, mut sealed) = (0, vec![0; PIECE + TAG]);
    let ping = [PING, 0, 0, 0, 0];
    loop {
        let message = {
            let mut queue = shared.queue.lock().unwrap();
            if queue.high.is_empty() && queue.bulk.is_empty() && !queue.closed {
                let (guard, _) = shared.wake.wait_timeout(queue, PING_EVERY).unwrap();
                queue = guard;
            }
            if let Some(msg) = queue.high.pop_front() {
                msg
            } else if let Some(msg) = queue.bulk.pop_front() {
                msg
            } else if queue.closed {
                break;
            } else {
                ping.to_vec()
            }
        };
        for piece in message.chunks(PIECE) {
            let Ok(length) = noise.write_message(nonce, piece, &mut sealed) else { return };
            nonce += 1;
            if write_piece(&mut stream, &sealed[..length]).is_err() {
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
        }
    }
}

/// 建立一条加密连接。limit 是愿意接收的最长消息。
pub fn open(mut stream: TcpStream, pair_code: &str, server: bool, limit: usize) -> io::Result<(Outlet, Inlet)> {
    let noise = Arc::new(secure(&mut stream, pair_code, server)?);
    stream.set_read_timeout(Some(SILENCE))?;
    let (writer, reader, state) = (stream.try_clone()?, stream.try_clone()?, noise.clone());
    let shared = Arc::new(Shared {
        stream,
        queue: Mutex::new(Queue { high: VecDeque::new(), bulk: VecDeque::new(), closed: false }),
        wake: Condvar::new(),
    });
    let worker_shared = shared.clone();
    thread::spawn(move || write_all(writer, state, worker_shared));
    let outlet = Outlet(shared);
    let inlet =
        Inlet { stream: reader, noise, outlet: outlet.clone(), limit, nonce: 0, packet: vec![], waiting: vec![] };
    Ok((outlet, inlet))
}

pub fn connect(address: SocketAddr, pair_code: &str, limit: usize) -> io::Result<(Outlet, Inlet)> {
    open(TcpStream::connect_timeout(&address, Duration::from_secs(3))?, pair_code, false, limit)
}

impl Inlet {
    /// 等下一条消息；断线或内容不合格时返回错误。
    pub fn receive(&mut self) -> io::Result<(u8, Vec<u8>)> {
        loop {
            if self.waiting.len() >= 5 {
                let length = u32::from_be_bytes(self.waiting[1..5].try_into().unwrap()) as usize;
                if length > self.limit {
                    return Err(bad("消息太长"));
                }
                if self.waiting.len() >= 5 + length {
                    let kind = self.waiting[0];
                    let payload = self.waiting[5..5 + length].to_vec();
                    self.waiting.drain(..5 + length);
                    if kind == PING {
                        continue;
                    }
                    return Ok((kind, payload));
                }
            }
            read_piece(&mut self.stream, &mut self.packet)?;
            let start = self.waiting.len();
            self.waiting.resize(start + self.packet.len(), 0);
            let length = self
                .noise
                .read_message(self.nonce, &self.packet, &mut self.waiting[start..])
                .map_err(|_| bad("内容被改动过"))?;
            self.nonce += 1;
            self.waiting.truncate(start + length);
        }
    }
}

impl Drop for Inlet {
    fn drop(&mut self) {
        self.outlet.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    type Side = io::Result<(Outlet, Inlet)>;

    fn pair(client: &str, server: &str) -> (Side, Side) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (address, client) = (listener.local_addr().unwrap(), client.to_string());
        let other = thread::spawn(move || connect(address, &client, 1 << 24));
        let here = open(listener.accept().unwrap().0, server, true, 1000);
        (other.join().unwrap(), here)
    }

    #[test]
    fn both_ways_and_long_messages() {
        let code = code::generate();
        let (Ok((a_out, mut a_in)), Ok((b_out, mut b_in))) = pair(&code, &code) else { panic!() };
        let long: Vec<u8> = (0..300_000u32).map(|v| v as u8).collect();
        b_out.send(b'F', &long);
        b_out.send(b'J', b"hi");
        a_out.send(b'A', b"");
        assert_eq!(a_in.receive().unwrap(), (b'F', long));
        assert_eq!(a_in.receive().unwrap(), (b'J', b"hi".to_vec()));
        assert_eq!(b_in.receive().unwrap(), (b'A', Vec::<u8>::new()));
        a_out.send(b'J', &[0; 1001]); // 超过对方愿意收的长度
        assert!(b_in.receive().is_err());
        drop(b_in);
        assert!(a_in.receive().is_err());
    }

    #[test]
    fn wrong_code_is_refused() {
        let (client, server) = pair(&code::generate(), &code::generate());
        assert!(client.is_err() && server.is_err());
        let (client, server) = pair("123456", "123456");
        assert!(client.is_err() && server.is_err());
    }

    #[test]
    fn traffic_is_not_readable() {
        let code = code::generate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let front = proxy.local_addr().unwrap();
        let seen = thread::spawn(move || {
            let (mut a, mut b) = (proxy.accept().unwrap().0, TcpStream::connect(address).unwrap());
            let (mut a2, mut b2) = (a.try_clone().unwrap(), b.try_clone().unwrap());
            thread::spawn(move || io::copy(&mut b2, &mut a2));
            let (mut all, mut buffer) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = a.read(&mut buffer) {
                all.extend(&buffer[..n]);
                b.write_all(&buffer[..n]).unwrap();
            }
            all
        });
        let key = code.clone();
        let server = thread::spawn(move || open(listener.accept().unwrap().0, &key, true, 1000));
        let (out, inlet) = connect(front, &code, 1000).unwrap();
        let (_keep, mut other) = server.join().unwrap().unwrap();
        out.send(b'J', b"very secret words");
        assert_eq!(other.receive().unwrap().1, b"very secret words".to_vec());
        drop((out, inlet, other));
        let seen = seen.join().unwrap();
        assert!(!seen.windows(6).any(|w: &[u8]| w == b"secret") && seen.len() > 60);
    }
}
