"""找出每台显示器在桌面上的位置，悬浮条按比例定位时要用。"""
import ctypes
import re
import subprocess
import sys


def _windows():
    from ctypes import wintypes
    user32, found = ctypes.WinDLL("user32"), []
    callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HANDLE, wintypes.HDC,
                                  ctypes.POINTER(wintypes.RECT), wintypes.LPARAM)

    def collect(_monitor, _dc, rect, _data):
        r = rect.contents
        found.append((r.left, r.top, r.right - r.left, r.bottom - r.top))
        return True

    user32.EnumDisplayMonitors.argtypes = [wintypes.HDC, ctypes.c_void_p, callback, wintypes.LPARAM]
    user32.EnumDisplayMonitors(None, None, callback(collect), 0)
    return found


def _mac():
    class Rect(ctypes.Structure):
        _fields_ = [(n, ctypes.c_double) for n in ("x", "y", "width", "height")]

    graphics = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
    graphics.CGDisplayBounds.argtypes, graphics.CGDisplayBounds.restype = [ctypes.c_uint32], Rect
    displays, count = (ctypes.c_uint32 * 16)(), ctypes.c_uint32()
    graphics.CGGetActiveDisplayList(16, displays, ctypes.byref(count))
    bounds = [graphics.CGDisplayBounds(d) for d in displays[:count.value]]
    return [tuple(int(v) for v in (b.x, b.y, b.width, b.height)) for b in bounds]


def parse_xrandr(text):
    """每行类似： 0: +*DP-1 2560/597x1440/336+1920+0  DP-1"""
    return [(int(x), int(y), int(w), int(h)) for w, h, x, y in
            re.findall(r"(\d+)/\d+x(\d+)/\d+([+-]\d+)([+-]\d+)", text)]


def screens():
    """返回 [(左, 上, 宽, 高)]，查不到时返回空列表。"""
    try:
        if sys.platform == "win32":
            return _windows()
        if sys.platform == "darwin":
            return _mac()
        return parse_xrandr(subprocess.run(["xrandr", "--listactivemonitors"], capture_output=True,
                                           text=True, timeout=3).stdout)
    except (OSError, AttributeError, subprocess.TimeoutExpired):
        return []


def containing(areas, x, y):
    """(x, y) 所在的显示器；都不在里面时取中心最近的一台。"""
    for area in areas:
        if area[0] <= x < area[0] + area[2] and area[1] <= y < area[1] + area[3]:
            return area
    return min(areas, key=lambda a: (a[0] + a[2] / 2 - x) ** 2 + (a[1] + a[3] / 2 - y) ** 2)


def to_ratio(area, size, x, y):
    """左上角坐标换成 0 到 1 的比例：0 是贴左（上）边，1 是贴右（下）边。"""
    def one(start, length, bar, value):
        return min(1.0, max(0.0, (value - start) / max(1, length - bar)))
    return one(area[0], area[2], size[0], x), one(area[1], area[3], size[1], y)


def from_ratio(area, size, rx, ry):
    return (round(area[0] + rx * max(0, area[2] - size[0])),
            round(area[1] + ry * max(0, area[3] - size[1])))
