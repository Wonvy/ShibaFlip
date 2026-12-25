# 遥控器和主机共用的无线协议。两边都要放这个文件，还要放内容相同的 key.txt。
#
# 遥控器按下时广播一小段蓝牙数据：序号（每次 +1）+ 按键编号 + 签名。
# 主机只认签名正确、序号更大的数据，所以别人无法伪造，录下来重放也没用。
import hashlib
import struct

MARK = b"\xff\xff\xffSF"   # 蓝牙"厂商数据"类型 0xFF + 测试用厂商号 0xFFFF + "SF"
MIN_KEY = 12


def load_key(path="key.txt"):
    """读不到密钥、密钥太短，都返回 None，此时遥控功能关闭。"""
    try:
        with open(path) as file:
            key = file.read().strip().encode()
    except OSError:
        return None
    return hashlib.sha256(key).digest() if len(key) >= MIN_KEY else None


def sign(key, data):
    block = key + bytes(64 - len(key))
    inner = hashlib.sha256(bytes(b ^ 0x36 for b in block) + data).digest()
    return hashlib.sha256(bytes(b ^ 0x5C for b in block) + inner).digest()[:8]


def pack(key, counter, button):
    data = MARK + struct.pack("<IB", counter, button)
    body = data + sign(key, data)
    return b"\x02\x01\x06" + bytes([len(body)]) + body


def unpack(key, packet):
    """返回 (序号, 按键编号)；不是我们的遥控器则返回 None。"""
    at = 0
    while at + 1 < len(packet):
        size = packet[at]
        body = packet[at + 1:at + 1 + size]
        if len(body) == 18 and body[:5] == MARK:
            return struct.unpack("<IB", body[5:10]) if sign(key, body[:10]) == body[10:] else None
        at += 1 + size
    return None


class Counter:
    """断电也不会倒退的序号。每 step 次才写一次闪存，减少磨损。"""

    def __init__(self, path="counter.txt", step=32):
        self.path, self.step = path, step
        try:
            with open(path) as file:
                self.saved = int(file.read())
        except (OSError, ValueError):
            self.saved = 0
        self.value = self.saved

    def _save(self, value):
        with open(self.path, "w") as file:
            file.write(str(value))
        self.saved = value

    def next(self):
        """遥控器用：先把后面一段序号占住，再使用。"""
        if self.value >= self.saved:
            self._save(self.value + self.step)
        self.value += 1
        return self.value

    def accept(self, value):
        """主机用：只接受更大的序号。"""
        if value <= self.value:
            return False
        self.value = value
        if value >= self.saved + self.step:
            self._save(value)
        return True
