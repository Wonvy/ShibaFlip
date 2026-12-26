//! 轻量级 RFC 6455 WebSocket（支持 TLS wss:// 与服务端升级）及全双工本地 TCP 桥接。
//!
//! 用于两类公网穿透场景，且全部承载在 ShibaFlip 原有 Noise NNpsk0 端到端加密之下：
//! 1. 连接 Cloudflare Workers 中继（wss://.../room/.../pipe/... 或 /peer）
//! 2. 经 cloudflared 隧道或反向代理直连主机（wss://xxx.trycloudflare.com/ws <-> 本机 47655 端口）
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use native_tls::{TlsConnector, TlsStream};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER: usize = 16 * 1024;
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const BRIDGE_CHUNK: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

/// 解析 ws:// / wss:// / http:// / https:// 地址。
pub fn parse_url(raw: &str, default_path: &str) -> io::Result<ParsedUrl> {
    let raw = raw.trim();
    let (tls, rest) = if let Some(r) = raw.strip_prefix("wss://") {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("ws://") {
        (false, r)
    } else if let Some(r) = raw.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "URL must start with ws://, wss://, http://, or https://"));
    };
    let (authority, path_raw) = match rest.find(['/', '?']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "missing host in URL"));
    }
    let default_port = if tls { 443 } else { 80 };
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid IPv6 host"))?;
        let h = &authority[1..end];
        let after = &authority[end + 1..];
        let p = if let Some(ps) = after.strip_prefix(':') {
            ps.parse::<u16>().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?
        } else {
            default_port
        };
        (h.to_string(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps.parse::<u16>().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty host"));
    }
    let path_and_query = if path_raw.is_empty() {
        default_path.to_string()
    } else if path_raw.starts_with('?') {
        format!("{default_path}{path_raw}")
    } else if path_raw == "/" && default_path != "/" {
        default_path.to_string()
    } else {
        path_raw.to_string()
    };
    Ok(ParsedUrl { tls, host, port, path_and_query })
}

/// RFC 3174 SHA-1（仅用于 RFC 6455 Sec-WebSocket-Accept 握手计算）。
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn accept_key(client_key: &str) -> String {
    let mut combined = String::with_capacity(client_key.len() + WS_GUID.len());
    combined.push_str(client_key.trim());
    combined.push_str(WS_GUID);
    B64.encode(sha1(combined.as_bytes()))
}

enum RawStream {
    Tcp(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl RawStream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Tcp(s) => s,
            Self::Tls(s) => s.get_ref(),
        }
    }

    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.tcp().set_nonblocking(nonblocking)
    }

    fn set_timeouts(&self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.tcp().set_read_timeout(read)?;
        self.tcp().set_write_timeout(write)
    }

    fn shutdown(&mut self) {
        if let Self::Tls(tls) = self {
            let _ = tls.shutdown();
        }
        let _ = self.tcp().shutdown(Shutdown::Both);
    }

    #[cfg(windows)]
    fn raw_id(&self) -> usize {
        use std::os::windows::io::AsRawSocket;
        self.tcp().as_raw_socket() as usize
    }

    #[cfg(unix)]
    fn raw_id(&self) -> i32 {
        use std::os::unix::io::AsRawFd;
        self.tcp().as_raw_fd()
    }
}

impl Read for RawStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for RawStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

pub struct WsStream {
    raw: RawStream,
    client: bool,
    read_buf: Vec<u8>,
    frag_opcode: Option<u8>,
    frag_data: Vec<u8>,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn read_http_head(raw: &mut RawStream, buf: &mut Vec<u8>) -> io::Result<String> {
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = find_header_end(buf) {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            buf.drain(..end);
            return Ok(head);
        }
        if buf.len() >= MAX_HTTP_HEADER {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP header too large"));
        }
        let n = raw.read(&mut chunk)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF during HTTP handshake"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case(name)
        {
            return Some(v.trim());
        }
    }
    None
}

/// 连接远端 WebSocket（支持 ws:// / wss:// / http:// / https://）。
pub fn connect(url: &str, timeout: Duration) -> io::Result<WsStream> {
    let parsed = parse_url(url, "/ws")?;
    let addrs: Vec<_> = (parsed.host.as_str(), parsed.port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::AddrNotAvailable, format!("DNS returned no address for {}", parsed.host)));
    }
    let mut last_err = None;
    let mut connected = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                connected = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = connected.ok_or_else(|| last_err.unwrap_or_else(|| io::Error::other("connect failed")))?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let mut raw = if parsed.tls {
        let connector = TlsConnector::new().map_err(|e| io::Error::other(format!("TLS init failed: {e}")))?;
        let tls = connector
            .connect(&parsed.host, tcp)
            .map_err(|e| io::Error::other(format!("TLS handshake failed: {e}")))?;
        RawStream::Tls(Box::new(tls))
    } else {
        RawStream::Tcp(tcp)
    };

    let nonce = crate::code::random::<16>();
    let key = B64.encode(nonce);
    let host_header = if (parsed.tls && parsed.port == 443) || (!parsed.tls && parsed.port == 80) {
        parsed.host.clone()
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\nUser-Agent: ShibaFlip\r\n\r\n",
        parsed.path_and_query, host_header, key
    );
    raw.write_all(req.as_bytes())?;
    raw.flush()?;

    let mut read_buf = Vec::new();
    let head = read_http_head(&mut raw, &mut read_buf)?;
    let status = head.lines().next().unwrap_or_default();
    if !status.contains(" 101 ") {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("WebSocket upgrade rejected: {status}")));
    }
    let expected = accept_key(&key);
    let got = header_value(&head, "Sec-WebSocket-Accept").unwrap_or_default();
    if got != expected {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid Sec-WebSocket-Accept"));
    }

    Ok(WsStream { raw, client: true, read_buf, frag_opcode: None, frag_data: Vec::new() })
}

/// 服务端接受 HTTP WebSocket 升级（让 Host 47655 端口同时兼容直连 TCP 与 cloudflared HTTP/WS 隧道）。
pub fn accept(stream: TcpStream) -> io::Result<WsStream> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut raw = RawStream::Tcp(stream);
    let mut read_buf = Vec::new();
    let head = read_http_head(&mut raw, &mut read_buf)?;

    let upgrade = header_value(&head, "Upgrade").unwrap_or_default();
    let Some(key) = header_value(&head, "Sec-WebSocket-Key") else {
        let _ = raw.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = raw.flush();
        return Err(io::Error::new(io::ErrorKind::InvalidData, "plain HTTP request rejected"));
    };
    if !upgrade.eq_ignore_ascii_case("websocket") {
        let _ = raw.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = raw.flush();
        return Err(io::Error::new(io::ErrorKind::InvalidData, "non-websocket upgrade"));
    }

    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        accept_key(key)
    );
    raw.write_all(resp.as_bytes())?;
    raw.flush()?;

    Ok(WsStream { raw, client: false, read_buf, frag_opcode: None, frag_data: Vec::new() })
}

pub fn encode_frame(opcode: u8, payload: &[u8], mask: bool) -> Vec<u8> {
    let len = payload.len();
    let mut out = Vec::with_capacity(len + 14);
    out.push(0x80 | (opcode & 0x0F));
    let mask_bit = if mask { 0x80 } else { 0x00 };
    if len < 126 {
        out.push(mask_bit | (len as u8));
    } else if len <= u16::MAX as usize {
        out.push(mask_bit | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(mask_bit | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if mask {
        let key = crate::code::random::<4>();
        out.extend_from_slice(&key);
        let start = out.len();
        out.extend_from_slice(payload);
        for (i, b) in out[start..].iter_mut().enumerate() {
            *b ^= key[i & 3];
        }
    } else {
        out.extend_from_slice(payload);
    }
    out
}

fn try_decode_frame(buf: &mut Vec<u8>) -> io::Result<Option<(u8, bool, Vec<u8>)>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let fin = (buf[0] & 0x80) != 0;
    let opcode = buf[0] & 0x0F;
    let masked = (buf[1] & 0x80) != 0;
    let mut idx = 2usize;
    let len = match buf[1] & 0x7F {
        n @ 0..=125 => n as usize,
        126 => {
            if buf.len() < 4 {
                return Ok(None);
            }
            idx = 4;
            u16::from_be_bytes([buf[2], buf[3]]) as usize
        }
        _ => {
            if buf.len() < 10 {
                return Ok(None);
            }
            idx = 10;
            u64::from_be_bytes(buf[2..10].try_into().unwrap()) as usize
        }
    };
    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "WebSocket frame too large"));
    }
    let mask_len = if masked { 4 } else { 0 };
    let total = idx + mask_len + len;
    if buf.len() < total {
        return Ok(None);
    }
    let mask_key = if masked { [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]] } else { [0; 4] };
    let mut payload = buf[idx + mask_len..total].to_vec();
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask_key[i & 3];
        }
    }
    buf.drain(..total);
    Ok(Some((opcode, fin, payload)))
}

impl WsStream {
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.raw.set_nonblocking(nonblocking)
    }

    pub fn set_timeouts(&self, read: Option<Duration>, write: Option<Duration>) -> io::Result<()> {
        self.raw.set_timeouts(read, write)
    }

    pub fn shutdown(&mut self) {
        self.raw.shutdown();
    }

    pub fn poll_read(&self, timeout_ms: i32) {
        poll_sockets(self.raw.raw_id(), false, None, timeout_ms);
    }

    pub fn send_text(&mut self, text: &str) -> io::Result<()> {
        let frame = encode_frame(0x1, text.as_bytes(), self.client);
        self.write_all_nonblock(&frame)
    }

    pub fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        let frame = encode_frame(0x2, data, self.client);
        self.write_all_nonblock(&frame)
    }

    pub fn send_pong(&mut self, data: &[u8]) -> io::Result<()> {
        let frame = encode_frame(0xA, data, self.client);
        self.write_all_nonblock(&frame)
    }

    pub fn send_close(&mut self) {
        let frame = encode_frame(0x8, &[], self.client);
        let _ = self.write_all_nonblock(&frame);
    }

    /// 兼容阻塞和非阻塞模式的小帧发送（最多等待 5 秒，满足 Schannel 相同切片重试规则）。
    fn write_all_nonblock(&mut self, data: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pos = 0;
        while pos < data.len() {
            match self.raw.write(&data[pos..]) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "WebSocket write zero")),
                Ok(n) => pos += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "WebSocket write timed out"));
                    }
                    poll_sockets(self.raw.raw_id(), true, None, 20);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// 尝试读取一条完整 WebSocket 消息；在非阻塞模式下暂无数据时返回 Ok(None)。
    pub fn try_recv(&mut self) -> io::Result<Option<Message>> {
        let mut scratch = [0u8; 8192];
        loop {
            if let Some(msg) = self.take_buffered_message()? {
                return Ok(Some(msg));
            }
            match self.raw.read(&mut scratch) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WebSocket closed")),
                Ok(n) => self.read_buf.extend_from_slice(&scratch[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn take_buffered_message(&mut self) -> io::Result<Option<Message>> {
        loop {
            let Some((opcode, fin, payload)) = try_decode_frame(&mut self.read_buf)? else {
                return Ok(None);
            };
            match opcode {
                0x8 => return Ok(Some(Message::Close)),
                0x9 => return Ok(Some(Message::Ping(payload))),
                0xA => return Ok(Some(Message::Pong(payload))),
                0x1 | 0x2 => {
                    if fin {
                        return Ok(Some(if opcode == 0x1 {
                            Message::Text(String::from_utf8_lossy(&payload).into_owned())
                        } else {
                            Message::Binary(payload)
                        }));
                    }
                    self.frag_opcode = Some(opcode);
                    self.frag_data = payload;
                }
                0x0 => {
                    if self.frag_opcode.is_some() {
                        if self.frag_data.len() + payload.len() > MAX_FRAME_BYTES {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "fragmented message too large"));
                        }
                        self.frag_data.extend_from_slice(&payload);
                        if fin {
                            let op = self.frag_opcode.take().unwrap();
                            let data = std::mem::take(&mut self.frag_data);
                            return Ok(Some(if op == 0x1 {
                                Message::Text(String::from_utf8_lossy(&data).into_owned())
                            } else {
                                Message::Binary(data)
                            }));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// 将全双工 WebSocket（含 TLS）桥接为一条本地回环 TcpStream，无缝接入 link::open Noise 协议。
pub fn into_local_tcp(ws: WsStream) -> io::Result<TcpStream> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let client_tcp = TcpStream::connect(addr)?;
    let (mut bridge_tcp, _) = listener.accept()?;
    drop(listener);

    client_tcp.set_nodelay(true)?;
    bridge_tcp.set_nodelay(true)?;
    bridge_tcp.set_nonblocking(true)?;
    ws.set_timeouts(None, None)?;
    ws.set_nonblocking(true)?;

    thread::Builder::new()
        .name("ws-bridge".into())
        .spawn(move || bridge_loop(ws, &mut bridge_tcp))?;
    Ok(client_tcp)
}

fn bridge_loop(mut ws: WsStream, tcp: &mut TcpStream) {
    #[cfg(windows)]
    let tcp_id = {
        use std::os::windows::io::AsRawSocket;
        tcp.as_raw_socket() as usize
    };
    #[cfg(unix)]
    let tcp_id = {
        use std::os::unix::io::AsRawFd;
        tcp.as_raw_fd()
    };

    let mut ws_queue: VecDeque<Vec<u8>> = VecDeque::new();
    let mut ws_cur: Vec<u8> = Vec::new();
    let mut ws_pos: usize = 0;

    let mut tcp_queue: VecDeque<Vec<u8>> = VecDeque::new();
    let mut tcp_cur: Vec<u8> = Vec::new();
    let mut tcp_pos: usize = 0;

    let mut scratch = [0u8; BRIDGE_CHUNK];
    let mut ws_scratch = [0u8; 16 * 1024];

    loop {
        let mut progressed = false;

        // 1. 持续刷出等待发送给远端 WebSocket 的帧（固定同一切片重试，兼容 Windows Schannel / macOS TLS）
        loop {
            if ws_pos >= ws_cur.len() {
                ws_cur.clear();
                ws_pos = 0;
                let Some(next) = ws_queue.pop_front() else { break };
                ws_cur = next;
            }
            match ws.raw.write(&ws_cur[ws_pos..]) {
                Ok(0) => {
                    ws.shutdown();
                    let _ = tcp.shutdown(Shutdown::Both);
                    return;
                }
                Ok(n) => {
                    ws_pos += n;
                    progressed = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    ws.shutdown();
                    let _ = tcp.shutdown(Shutdown::Both);
                    return;
                }
            }
        }

        // 2. 持续刷出等待写入本地 TcpStream（Noise 层）的解密后载荷
        loop {
            if tcp_pos >= tcp_cur.len() {
                tcp_cur.clear();
                tcp_pos = 0;
                let Some(next) = tcp_queue.pop_front() else { break };
                tcp_cur = next;
            }
            match tcp.write(&tcp_cur[tcp_pos..]) {
                Ok(0) => {
                    ws.send_close();
                    ws.shutdown();
                    return;
                }
                Ok(n) => {
                    tcp_pos += n;
                    progressed = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    ws.send_close();
                    ws.shutdown();
                    return;
                }
            }
        }

        // 3. 从本地 Noise 层读出密文，打包成 WebSocket Binary 帧
        if ws_queue.len() < 8 {
            match tcp.read(&mut scratch) {
                Ok(0) => {
                    ws.send_close();
                    ws.shutdown();
                    return;
                }
                Ok(n) => {
                    ws_queue.push_back(encode_frame(0x2, &scratch[..n], ws.client));
                    progressed = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => progressed = true,
                Err(_) => {
                    ws.send_close();
                    ws.shutdown();
                    return;
                }
            }
        }

        // 4. 从远端 WebSocket 读帧，解包后送入本地 Noise 层
        if tcp_queue.len() < 16 {
            match ws.raw.read(&mut ws_scratch) {
                Ok(0) => {
                    let _ = tcp.shutdown(Shutdown::Both);
                    return;
                }
                Ok(n) => {
                    ws.read_buf.extend_from_slice(&ws_scratch[..n]);
                    progressed = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => progressed = true,
                Err(_) => {
                    let _ = tcp.shutdown(Shutdown::Both);
                    return;
                }
            }
            loop {
                match ws.take_buffered_message() {
                    Ok(Some(Message::Binary(data))) => {
                        if !data.is_empty() {
                            tcp_queue.push_back(data);
                            progressed = true;
                        }
                    }
                    Ok(Some(Message::Ping(data))) => {
                        ws_queue.push_back(encode_frame(0xA, &data, ws.client));
                        progressed = true;
                    }
                    Ok(Some(Message::Close)) => {
                        let _ = tcp.shutdown(Shutdown::Both);
                        ws.shutdown();
                        return;
                    }
                    Ok(Some(Message::Text(_))) | Ok(Some(Message::Pong(_))) => {
                        progressed = true;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        let _ = tcp.shutdown(Shutdown::Both);
                        ws.shutdown();
                        return;
                    }
                }
            }
        }

        if !progressed {
            let want_ws_w = ws_pos < ws_cur.len() || !ws_queue.is_empty();
            let want_tcp_w = tcp_pos < tcp_cur.len() || !tcp_queue.is_empty();
            poll_sockets(ws.raw.raw_id(), want_ws_w, Some((tcp_id, want_tcp_w)), 30);
        }
    }
}

#[cfg(windows)]
fn poll_sockets(fd1: usize, w1: bool, second: Option<(usize, bool)>, timeout_ms: i32) {
    #[repr(C)]
    struct WsaPollFd {
        fd: usize,
        events: i16,
        revents: i16,
    }
    const POLLRDNORM: i16 = 0x0100;
    const POLLWRNORM: i16 = 0x0010;
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAPoll(fd_array: *mut WsaPollFd, fds: u32, timeout: i32) -> i32;
    }
    let mut fds = [
        WsaPollFd { fd: fd1, events: POLLRDNORM | if w1 { POLLWRNORM } else { 0 }, revents: 0 },
        WsaPollFd { fd: 0, events: 0, revents: 0 },
    ];
    let count = if let Some((fd2, w2)) = second {
        fds[1] = WsaPollFd { fd: fd2, events: POLLRDNORM | if w2 { POLLWRNORM } else { 0 }, revents: 0 };
        2
    } else {
        1
    };
    let rc = unsafe { WSAPoll(fds.as_mut_ptr(), count, timeout_ms) };
    if rc < 0 {
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn poll_sockets(fd1: i32, w1: bool, second: Option<(i32, bool)>, timeout_ms: i32) {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x0001;
    const POLLOUT: i16 = 0x0004;
    #[cfg(target_os = "macos")]
    type Nfds = u32;
    #[cfg(not(target_os = "macos"))]
    type Nfds = usize;
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: Nfds, timeout: i32) -> i32;
    }
    let mut fds = [
        PollFd { fd: fd1, events: POLLIN | if w1 { POLLOUT } else { 0 }, revents: 0 },
        PollFd { fd: -1, events: 0, revents: 0 },
    ];
    let count: Nfds = if let Some((fd2, w2)) = second {
        fds[1] = PollFd { fd: fd2, events: POLLIN | if w2 { POLLOUT } else { 0 }, revents: 0 };
        2
    } else {
        1
    };
    let rc = unsafe { poll(fds.as_mut_ptr(), count, timeout_ms) };
    if rc < 0 {
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{code, link};

    #[test]
    fn rfc6455_accept_key_vector() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn parses_urls() {
        let a = parse_url("https://relay.example.com?token=abc", "/room/1/peer").unwrap();
        assert_eq!(a, ParsedUrl { tls: true, host: "relay.example.com".into(), port: 443, path_and_query: "/room/1/peer?token=abc".into() });
        let b = parse_url("ws://127.0.0.1:8787/ws", "/ws").unwrap();
        assert_eq!(b, ParsedUrl { tls: false, host: "127.0.0.1".into(), port: 8787, path_and_query: "/ws".into() });
    }

    #[test]
    fn noise_link_runs_over_websocket_bridge() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let pair_code = code::generate();
        let srv_code = pair_code.clone();
        let server = thread::spawn(move || {
            let (raw, _) = listener.accept().unwrap();
            let ws = accept(raw).unwrap();
            let tcp = into_local_tcp(ws).unwrap();
            link::open(tcp, &srv_code, true, 1 << 20).unwrap()
        });
        let ws = connect(&format!("ws://{addr}/ws"), Duration::from_secs(3)).unwrap();
        let tcp = into_local_tcp(ws).unwrap();
        let (c_out, mut c_in) = link::open(tcp, &pair_code, false, 1 << 20).unwrap();
        let (s_out, mut s_in) = server.join().unwrap();

        let big: Vec<u8> = (0..180_000u32).map(|v| (v % 251) as u8).collect();
        c_out.send(b'F', &big);
        s_out.send(b'J', b"pong-over-ws");
        assert_eq!(s_in.receive().unwrap(), (b'F', big));
        assert_eq!(c_in.receive().unwrap(), (b'J', b"pong-over-ws".to_vec()));
    }
}
