"""局域网联动：一台电脑切换，其他电脑和它们接着的盒子一起切。

用 UDP 广播，不需要服务器。每条消息都用"配对码"签名，
配对码不同的电脑互不理会；没有设置配对码时，这个功能完全关闭。
"""
import hashlib
import hmac
import json
import secrets
import socket
import threading
import time

from core import is_side

PORT = 47653
HELLO_SECONDS = 5
PEER_TIMEOUT = 16
MAX_AGE = 120      # 两台电脑的时钟最多允许差两分钟
MIN_CODE = 6


def local_addresses():
    try:
        found = socket.gethostbyname_ex(socket.gethostname())[2]
    except OSError:
        return []
    return [a for a in found if not a.startswith("127.")]


def _signature(key, body):
    return hmac.new(key, body.encode(), hashlib.sha256).hexdigest()


class Lan(threading.Thread):
    """收到别人的切换消息时调用 on_event("lan_flip", 目标)；
    在线电脑数量变化时调用 on_event("peers", 数量)；
    收到悬浮条位置时调用 on_event("place", 位置)；
    别的电脑的代号、地址变化时调用 on_event("sides", {代号: (IP, 远程端口)})。"""

    def __init__(self, code, on_event, port=PORT, address="255.255.255.255"):
        super().__init__(daemon=True)
        self.key = hashlib.sha256(b"ShibaFlip" + code.encode()).digest()
        self.on_event, self.port, self.address = on_event, port, address
        self.me = secrets.token_hex(8)
        self.peers, self.seen = {}, {}
        self.sources = []
        # 下面三项随每次问候一起发出，刚开机或刚唤醒的电脑也能跟上
        self.place, self.side, self.remote_port = None, "", 0   # 端口 0 = 不允许远程
        self.found = {}    # {对方编号: (代号, IP, 远程端口)}
        self.stopping = threading.Event()
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
            self.socket.settimeout(0.5)
            self.socket.bind(("", port))
        except OSError:
            self.socket.close()
            raise

    @property
    def peer_count(self):
        return len(self.peers)

    def pack(self, command, target=""):
        body = json.dumps({"from": self.me, "cmd": command, "target": target,
                           "time": time.time(), "nonce": secrets.token_hex(8)})
        return json.dumps({"body": body, "sign": _signature(self.key, body)}).encode()

    def unpack(self, packet):
        """只返回可信、没过期、第一次见到的消息，否则返回 None。"""
        try:
            outer = json.loads(packet)
            body = outer["body"]
            if not hmac.compare_digest(_signature(self.key, body), outer["sign"]):
                return None
            message = json.loads(body)
            now = time.time()
            if message["from"] == self.me or abs(now - message["time"]) > MAX_AGE:
                return None
            self.seen = {n: t for n, t in self.seen.items() if now - t < 2 * MAX_AGE}
            if message["nonce"] in self.seen:
                return None
            self.seen[message["nonce"]] = now
            return message
        except (ValueError, KeyError, TypeError, AttributeError):
            return None

    def _send(self, packet):
        try:
            self.socket.sendto(packet, (self.address, self.port))
        except OSError:
            pass  # 断网时不影响本机切换
        # 装了虚拟机或 VPN 时，系统可能只往虚拟网卡上广播，所以每块网卡都发一次。
        # 重复收到的会被对方忽略。
        for source in self.sources:
            try:
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
                    sender.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
                    sender.bind((source, 0))
                    sender.sendto(packet, (self.address, self.port))
            except OSError:
                pass

    def share_place(self, place):
        self.place = place
        self.hello()

    def hello(self):
        self._send(self.pack("HELLO", {"side": self.side, "port": self.remote_port, "place": self.place}))

    def flip(self, target):
        packet = self.pack("FLIP", target)
        for _ in range(3):  # UDP 可能丢包；重复的会被对方忽略
            self._send(packet)
            time.sleep(0.02)

    def run(self):
        next_hello = 0
        while not self.stopping.is_set():
            now = time.monotonic()
            if now >= next_hello:
                next_hello = now + HELLO_SECONDS
                self.sources = local_addresses()  # 换了网络也能跟上
                self.hello()
            try:
                packet, sender = self.socket.recvfrom(2048)
            except TimeoutError:
                packet = None
            except OSError:
                if self.stopping.wait(0.5):
                    break
                continue
            message = self.unpack(packet) if packet else None
            before = len(self.peers)
            now = time.monotonic()
            if message:
                self.peers[message["from"]] = now
            self.peers = {p: t for p, t in self.peers.items() if now - t < PEER_TIMEOUT}
            if len(self.peers) != before:
                self.on_event("peers", len(self.peers))
            if message and message["cmd"] == "HELLO":
                self._on_hello(message["from"], message["target"], sender[0])
            known = {p: v for p, v in self.found.items() if p in self.peers}
            if known != self.found:
                self.found = known
                self._tell_sides()
            if message and message["cmd"] == "FLIP" and is_side(message["target"]):
                self.on_event("lan_flip", message["target"])
        self.socket.close()

    def _on_hello(self, peer, info, address):
        if not isinstance(info, dict):
            return
        if info.get("place"):
            self.on_event("place", info["place"])
        side, port = info.get("side"), info.get("port")
        if is_side(side) and type(port) is int and 0 <= port < 65536:
            if self.found.get(peer) != (side, address, port):
                self.found[peer] = (side, address, port)
                self._tell_sides()

    def _tell_sides(self):
        self.on_event("sides", {side: (address, port) for side, address, port in self.found.values()})

    def stop(self):
        self.stopping.set()
