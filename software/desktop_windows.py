"""Windows：截取屏幕、模拟键盘鼠标。只用系统自带接口。"""
import ctypes
import time
from ctypes import wintypes

from PIL import Image

from capture_dxgi import Duplicator
from keys import NAMES
from screens import screens

user32 = ctypes.WinDLL("user32", use_last_error=True)
gdi32 = ctypes.WinDLL("gdi32", use_last_error=True)
_H = ctypes.c_void_p
for _dll, _name, _args, _result in (
    (user32, "GetDC", [_H], _H), (user32, "ReleaseDC", [_H, _H], ctypes.c_int),
    (gdi32, "CreateCompatibleDC", [_H], _H), (gdi32, "DeleteDC", [_H], ctypes.c_int),
    (gdi32, "CreateDIBSection", [_H, _H, wintypes.UINT, ctypes.POINTER(_H), _H, wintypes.DWORD], _H),
    (gdi32, "SelectObject", [_H, _H], _H), (gdi32, "DeleteObject", [_H], ctypes.c_int),
    (gdi32, "BitBlt", [_H] + [ctypes.c_int] * 4 + [_H, ctypes.c_int, ctypes.c_int, wintypes.DWORD], ctypes.c_int),
    (user32, "SetThreadDpiAwarenessContext", [_H], _H),
    (user32, "SetWindowDisplayAffinity", [_H, wintypes.DWORD], ctypes.c_int),
    (user32, "VkKeyScanW", [ctypes.c_wchar], ctypes.c_short),
):
    getattr(_dll, _name).argtypes, getattr(_dll, _name).restype = _args, _result


def real_pixels():
    """让当前线程使用真实像素坐标，缩放比例不同的显示器才不会错位。"""
    user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))


class _BitmapInfo(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("width", wintypes.LONG), ("height", wintypes.LONG),
                ("planes", wintypes.WORD), ("bits", wintypes.WORD), ("rest", wintypes.DWORD * 6)]


class Grabber:
    """重复使用同一块内存，比每次新建快得多。必须在同一个线程里创建和使用。"""

    def __init__(self):
        real_pixels()
        self.size = self.memory = self.bitmap = None
        self.fast, self.retry = None, 0

    def grab(self, area, fast=False):
        """fast 用快速截屏，不行时自动改用普通截屏，过几秒再试。"""
        if fast and time.monotonic() >= self.retry:
            try:
                if not self.fast or self.fast.area != area:
                    self._stop_fast()
                    self.fast = Duplicator(area)
                image = self.fast.grab(15)
                if image:
                    return image
            except (OSError, AttributeError):
                self._stop_fast()
                self.retry = time.monotonic() + 3
        return self._slow(area)

    def _stop_fast(self):
        if self.fast:
            self.fast.close()
            self.fast = None

    def _prepare(self, screen, size):
        self._free()
        info = _BitmapInfo(40, size[0], -size[1], 1, 32)
        self.pixels = ctypes.c_void_p()
        self.memory = gdi32.CreateCompatibleDC(screen)
        self.bitmap = gdi32.CreateDIBSection(screen, ctypes.byref(info), 0, ctypes.byref(self.pixels), None, 0)
        if not self.bitmap:
            raise OSError("无法分配截屏内存")
        self.old = gdi32.SelectObject(self.memory, self.bitmap)
        self.size = size

    def _slow(self, area):
        """area 是 (左, 上, 宽, 高)。锁屏或弹出系统安全窗口时会抛出 OSError。"""
        x, y, width, height = area
        screen = user32.GetDC(None)
        if not screen:
            raise OSError("现在不能截屏")
        try:
            if self.size != (width, height):
                self._prepare(screen, (width, height))
            if not gdi32.BitBlt(self.memory, 0, 0, width, height, screen, x, y, 0x00CC0020):
                raise OSError("现在不能截屏")
        finally:
            user32.ReleaseDC(None, screen)
        raw = ctypes.string_at(self.pixels, width * height * 4)
        return Image.frombuffer("RGB", (width, height), raw, "raw", "BGRX", 0, 1)

    def close(self):
        self._stop_fast()
        self._free()

    def _free(self):
        if self.bitmap:
            gdi32.SelectObject(self.memory, self.old)
            gdi32.DeleteObject(self.bitmap)
            gdi32.DeleteDC(self.memory)
        self.size = self.memory = self.bitmap = None


class _Mouse(ctypes.Structure):
    _fields_ = [("dx", wintypes.LONG), ("dy", wintypes.LONG), ("data", wintypes.DWORD),
                ("flags", wintypes.DWORD), ("time", wintypes.DWORD), ("extra", ctypes.c_size_t)]


class _Key(ctypes.Structure):
    _fields_ = [("vk", wintypes.WORD), ("scan", wintypes.WORD), ("flags", wintypes.DWORD),
                ("time", wintypes.DWORD), ("extra", ctypes.c_size_t)]


class _Either(ctypes.Union):
    _fields_ = [("mouse", _Mouse), ("key", _Key)]


class _Input(ctypes.Structure):
    _fields_ = [("type", wintypes.DWORD), ("data", _Either)]


BUTTONS = {1: (0x2, 0x4, 0), 2: (0x20, 0x40, 0), 3: (0x8, 0x10, 0), 4: (0x80, 0x100, 1), 5: (0x80, 0x100, 2)}
# 这些键在键盘上有两份，要注明是独立的那一份
EXTENDED = {0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E, 0x5B, 0x5C, 0x5D, 0x6F, 0x90, 0xA3, 0xA5}


def key_code(vk, name, char):
    """优先用对方给的 Windows 键码；从 Mac、Linux 来的按名字或字符换算。认不出返回 None。"""
    if isinstance(vk, int) and 0 < vk < 255:
        return vk
    if name in NAMES:
        return NAMES[name]
    if isinstance(char, str) and len(char) == 1 and char.isprintable():
        code = user32.VkKeyScanW(char)
        if code != -1:
            return code & 0xFF
    return None


def virtual_position(x, y):
    """像素坐标换成 SendInput 用的 0 到 65535。"""
    left, top, width, height = (user32.GetSystemMetrics(i) for i in (76, 77, 78, 79))
    return (round((x - left) * 65535 / max(1, width - 1)), round((y - top) * 65535 / max(1, height - 1)))


class Injector:
    def __init__(self):
        self.keys, self.buttons = set(), set()

    def _send(self, item):
        real_pixels()
        user32.SendInput(1, ctypes.byref(item), ctypes.sizeof(item))

    def _mouse(self, x=0, y=0, data=0, flags=0):
        self._send(_Input(0, _Either(mouse=_Mouse(x, y, data & 0xFFFFFFFF, flags, 0, 0))))

    def move(self, x, y):
        real_pixels()
        self._mouse(*virtual_position(x, y), flags=0x1 | 0x8000 | 0x4000)

    def button(self, number, down):
        if number in BUTTONS and (down or number in self.buttons):
            press, release, data = BUTTONS[number]
            self._mouse(data=data, flags=press if down else release)
            (self.buttons.add if down else self.buttons.discard)(number)

    def wheel(self, dx, dy):
        if dy:
            self._mouse(data=dy, flags=0x800)
        if dx:
            self._mouse(data=dx, flags=0x1000)

    def key(self, vk, name, char, down):
        code = key_code(vk, name, char)
        if code is None:
            return
        flags = (0 if down else 0x2) | (0x1 if code in EXTENDED else 0)
        self._send(_Input(1, _Either(key=_Key(code, user32.MapVirtualKeyW(code, 0), flags, 0, 0))))
        (self.keys.add if down else self.keys.discard)(code)

    def release_all(self):
        """断线或切走时松开所有按键，免得 Ctrl 之类一直按着。"""
        for code in list(self.keys):
            self.key(code, "", "", False)
        for number in list(self.buttons):
            self.button(number, False)


def hide_from_capture(handle, hidden):
    """悬浮条不出现在传出去的画面里，否则会看到两条。"""
    user32.SetWindowDisplayAffinity(handle, 0x11 if hidden else 0)


def list_screens():
    real_pixels()
    return screens()
