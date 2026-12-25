"""远程画面用的加密连接。

配对码就是密钥：两边不一样，连接根本建立不起来。能远程操作整台电脑，
所以只接受软件生成的长配对码，自己随手编的短码不能用来远程。
"""
import collections
import hashlib
import re
import secrets
import select
import socket
import ssl
import struct
import threading
import time

PORT = 47655
ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789"   # 去掉容易看错的 0 O 1 I L
HEAD = struct.Struct(">cI")
SILENCE = 8                                      # 这么多秒没有消息就算断线


def new_code():
    """20 个随机字符，约 99 位强度，猜不出来。"""
    text = "".join(secrets.choice(ALPHABET) for _ in range(20))
    return "-".join(text[i:i + 4] for i in range(0, 20, 4))


def tidy_code(code):
    """生成的配对码，手抄时大小写和横线写错也认；其他内容原样返回。"""
    plain = re.sub(r"[\s-]", "", code).upper()
    if len(plain) == 20 and set(plain) <= set(ALPHABET):
        return "-".join(plain[i:i + 4] for i in range(0, 20, 4))
    return code.strip()


def strong(code):
    plain = tidy_code(code).replace("-", "")
    return len(plain) == 20 and set(plain) <= set(ALPHABET) and len(set(plain)) >= 7


def supported():
    return hasattr(ssl.SSLContext, "set_psk_client_callback")  # Python 3.13 起


def _context(code, server):
    if not strong(code):
        raise ValueError("配对码不够强")
    key = hashlib.sha256(b"ShibaFlip remote" + tidy_code(code).encode()).digest()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER if server else ssl.PROTOCOL_TLS_CLIENT)
    if not server:
        context.check_hostname = False   # 不用证书，靠两边相同的密钥互相确认
        context.verify_mode = ssl.CERT_NONE
    context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_2
    # 只留必须有密钥才能完成的算法；ECDHE 让录下来的数据以后也解不开
    context.set_ciphers("ECDHE-PSK-CHACHA20-POLY1305")
    if server:
        context.set_psk_server_callback(lambda _who: key, "shibaflip")
    else:
        context.set_psk_client_callback(lambda _hint: ("shibaflip", key))
    return context


def secure(sock, code, server):
    sock.settimeout(5)
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    return _context(code, server).wrap_socket(sock, server_side=server)


def connect(address, port, code):
    sock = socket.create_connection((address, port), timeout=3)
    try:
        return secure(sock, code, False)
    except BaseException:
        sock.close()
        raise


class Channel:
    """在一个线程里同时收和发（同一条加密连接不能由两个线程分别读写）。

    每条消息：1 字节种类 + 4 字节长度 + 内容。run() 会一直运行到断开。
    """

    def __init__(self, sock, limit):
        self.sock, self.limit = sock, limit
        self.outbox = collections.deque()
        self.lock = threading.Lock()
        self.closed = threading.Event()
        self.wake_in, self.wake_out = socket.socketpair()
        self.wake_in.setblocking(False)
        self.wake_out.setblocking(False)

    def send(self, kind, payload=b""):
        if self.closed.is_set():
            return
        with self.lock:
            self.outbox.append(HEAD.pack(kind, len(payload)) + payload)
        self._wake()

    def close(self):
        self.closed.set()
        self._wake()

    def _wake(self):
        try:
            self.wake_out.send(b"x")
        except OSError:
            pass  # 已经有一堆没读的提醒，或者已经关闭

    def run(self, on_message):
        self.sock.setblocking(False)
        incoming, sending = bytearray(), b""
        heard = pinged = time.monotonic()
        try:
            while not self.closed.is_set():
                blocked = False
                while not blocked:
                    if not sending:
                        with self.lock:
                            sending = self.outbox.popleft() if self.outbox else b""
                        if not sending:
                            break
                    try:
                        sending = sending[self.sock.send(sending[:65536]):]
                    except (ssl.SSLWantWriteError, ssl.SSLWantReadError):
                        blocked = True
                more = True
                while more:
                    try:
                        data = self.sock.recv(65536)
                    except (ssl.SSLWantReadError, ssl.SSLWantWriteError):
                        break
                    if not data:
                        return
                    heard = time.monotonic()
                    incoming += data
                    more = self.sock.pending() > 0
                    while len(incoming) >= HEAD.size:
                        kind, length = HEAD.unpack_from(incoming)
                        if length > self.limit:
                            return
                        if len(incoming) < HEAD.size + length:
                            break
                        payload = bytes(incoming[HEAD.size:HEAD.size + length])
                        del incoming[:HEAD.size + length]
                        if kind != b"P":
                            on_message(kind, payload)
                now = time.monotonic()
                if now - heard > SILENCE:
                    return
                if now - pinged > 2:
                    pinged = now
                    self.send(b"P")
                try:
                    ready = select.select([self.sock, self.wake_in], [self.sock] if blocked else [], [], 0.5)[0]
                    if self.wake_in in ready:
                        self.wake_in.recv(4096)
                except BlockingIOError:
                    pass
        except (OSError, ValueError, TypeError, KeyError, IndexError, struct.error):
            pass  # 断线，或对方发来了不合格的内容
        finally:
            self.closed.set()
            for item in (self.sock, self.wake_in, self.wake_out):
                item.close()
