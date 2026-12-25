"""被远程的一方：把自己的画面发出去，并执行对方的键鼠操作。"""
import io
import json
import socket
import struct
import sys
import threading
import time

from link import PORT, Channel, secure

FRAME = struct.Struct(">HHHH")   # 整幅宽、整幅高、这一块的左上角
MAX_SESSIONS = 12


def make_desktop():
    """返回这个系统的截屏和键鼠模块；还不支持时返回 None。"""
    try:
        if sys.platform == "win32":
            import desktop_windows
            return desktop_windows
        if sys.platform == "darwin":
            import desktop_mac
            return desktop_mac
        return None
    except ImportError:
        return None


def fit(size, limit):
    """等比例缩小到 limit 以内，不放大。"""
    scale = min(1, limit[0] / size[0], limit[1] / size[1])
    return max(1, round(size[0] * scale)), max(1, round(size[1] * scale))


def number(value, low, high):
    if isinstance(value, bool) or not isinstance(value, (int, float)) or value != value:
        raise ValueError("数值不对")
    return min(high, max(low, value))


class Session:
    """一条连接。peek 只看小画面，不能操作；view 可以操作。"""

    def __init__(self, sock, desktop, on_viewers):
        self.channel = Channel(sock, 65536)
        self.desktop, self.on_viewers = desktop, on_viewers
        self.mode = None
        self.limit, self.fps, self.screen = (1920, 1080), 30, 0
        self.areas, self.full = [], True
        self.credit = threading.Semaphore(2)  # 最多两帧在路上，网络慢时自动降帧而不是越积越多
        self.input = desktop.Injector()

    def run(self):
        try:
            self.channel.run(self.on_message)
        finally:
            self.input.release_all()
            self.credit.release()
            self.on_viewers(self, False)

    def on_message(self, kind, payload):
        if kind == b"A":
            self.credit.release()
            return
        if kind != b"J":
            return
        message = json.loads(payload)
        if not isinstance(message, dict):
            raise ValueError("消息格式不对")
        if self.mode is None:
            self.mode = "view" if message.get("mode") == "view" else "peek"
            self.on_viewers(self, True)
            self.configure(message)
            threading.Thread(target=self.stream, daemon=True).start()
        elif "size" in message or "screen" in message:
            self.configure(message)
        elif self.mode == "view":
            self.operate(message)

    def configure(self, message):
        if "size" in message:
            width, height = message["size"]
            self.limit = int(number(width, 64, 7680)), int(number(height, 64, 4320))
        if "fps" in message:
            self.fps = number(message["fps"], 0.2, 60)
        if "screen" in message:
            self.screen = int(number(message["screen"], 0, 15))
        self.full = True

    def operate(self, message):
        if "m" in message:
            x, y = (number(v, 0, 1) for v in message["m"])
            if self.areas:
                left, top, width, height = self.areas[min(self.screen, len(self.areas) - 1)]
                self.input.move(left + round(x * (width - 1)), top + round(y * (height - 1)))
        if "b" in message:
            self.input.button(int(number(message["b"][0], 1, 5)), bool(message["b"][1]))
        if "w" in message:
            self.input.wheel(*(int(number(v, -1200, 1200)) for v in message["w"]))
        if "k" in message:
            vk, name, char, down = message["k"]
            self.input.key(vk, name if isinstance(name, str) else "", char, bool(down))
        if "release" in message:
            self.input.release_all()

    def stream(self):
        from PIL import Image, ImageChops
        grabber, last, source, checked, announced = self.desktop.Grabber(), None, None, 0, None
        blocked = False
        try:
            while not self.channel.closed.is_set():
                self.credit.acquire()
                sent = False
                while not sent and not self.channel.closed.is_set():
                    started = time.monotonic()
                    if started - checked > 2 or not self.areas:   # 对方可能改了分辨率或插拔显示器
                        self.areas, checked = self.desktop.list_screens(), started
                    if not self.areas:
                        time.sleep(0.5)
                        continue
                    index = min(self.screen, len(self.areas) - 1)
                    # 先取标记再取尺寸：中途改了设置，下一轮还会看到标记，不会漏掉
                    full, self.full = self.full, False
                    limit = grabber.limit = self.limit
                    try:
                        image = grabber.grab(self.areas[index], fast=self.mode == "view")
                    except OSError:      # 锁屏、管理员确认窗口、Mac 没有给权限
                        self.full = True
                        if not blocked:
                            blocked = True
                            self.channel.send(b"J", b'{"blocked": true}')
                        self.channel.closed.wait(0.5)
                        continue
                    if blocked:
                        blocked, full = False, True
                    if image is source and not full and announced == (index, len(self.areas)):
                        continue      # 截屏模块说画面没变
                    source = image
                    size = fit(image.size, limit)
                    if announced != (index, len(self.areas)):
                        announced = (index, len(self.areas))
                        self.channel.send(b"J", json.dumps({"screen": index, "screens": len(self.areas)}).encode())
                    if size != image.size:
                        image = image.resize(size, Image.BILINEAR, reducing_gap=2.0)
                    if full or last is None or last.size != size:
                        box = (0, 0, *size)
                    else:
                        box = ImageChops.difference(image, last).getbbox()
                    if box:
                        data = io.BytesIO()
                        image.crop(box).save(data, "JPEG", quality=82, subsampling=0)
                        self.channel.send(b"F", FRAME.pack(*size, box[0], box[1]) + data.getvalue())
                        last, sent = image, True
                    spare = 1 / self.fps - (time.monotonic() - started)
                    self.channel.closed.wait(max(0.004, spare))
        finally:
            grabber.close()
            self.channel.close()


class Host(threading.Thread):
    """on_event("viewers", 人数) 只计算能操作本机的连接；"watched" 表示有任何人在看。"""

    def __init__(self, code, desktop, on_event, port=PORT, address=""):
        super().__init__(daemon=True)
        self.code, self.desktop, self.on_event = code, desktop, on_event
        self.sessions, self.lock = {}, threading.Lock()
        self.slots = threading.Semaphore(MAX_SESSIONS)
        self.stopping = False
        self.server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        try:
            if sys.platform != "win32":
                self.server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            self.server.bind((address, port))
            self.server.listen(8)
        except OSError:
            self.server.close()
            raise
        self.port = self.server.getsockname()[1]

    def run(self):
        while not self.stopping:
            try:
                sock, _ = self.server.accept()
            except OSError:
                if self.stopping:
                    return
                time.sleep(0.2)
                continue
            if self.slots.acquire(blocking=False):
                threading.Thread(target=self.serve, args=(sock,), daemon=True).start()
            else:
                sock.close()

    def serve(self, sock):
        try:
            # 配对码不对会在这里失败，对方什么也看不到
            secured = secure(sock, self.code, True)
            Session(secured, self.desktop, self.on_viewers).run()
        except (OSError, ValueError):
            sock.close()
        finally:
            self.slots.release()

    def on_viewers(self, session, present):
        with self.lock:
            if present and not self.stopping:
                self.sessions[session] = session.mode
            else:
                self.sessions.pop(session, None)
            modes = list(self.sessions.values())
        if present and self.stopping:
            session.channel.close()
        self.on_event("viewers", (modes.count("view"), len(modes)))

    def stop(self):
        self.stopping = True
        self.server.close()
        with self.lock:
            sessions = list(self.sessions)
        for session in sessions:
            session.channel.close()
