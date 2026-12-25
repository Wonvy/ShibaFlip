"""Mac：截取屏幕、模拟键盘鼠标。只用系统自带接口。

在 Mac 上直接运行本文件，可以检查权限和截屏是否正常：  python3 desktop_mac.py
"""
import ctypes
import os
import platform
import queue
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image

from keys import NAMES
from screens import screens

_P, _U32 = ctypes.c_void_p, ctypes.c_uint32
BAR_TITLE = "ShibaFlip-bar"      # 悬浮条的窗口标题，截屏时靠它排除


class Point(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]


class Rect(ctypes.Structure):
    _fields_ = [(n, ctypes.c_double) for n in ("x", "y", "width", "height")]


_loaded = {}


def graphics():
    """CoreGraphics。第一次用到时才加载，这样在其他系统上也能测试本文件的逻辑。"""
    if "cg" in _loaded:
        return _loaded["cg"]
    cg = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
    size, boolean = ctypes.c_size_t, ctypes.c_bool
    for name, args, result in (
        ("CGMainDisplayID", [], _U32),
        ("CGGetActiveDisplayList", [_U32, _P, _P], ctypes.c_int32),
        ("CGDisplayBounds", [_U32], Rect),
        ("CGDisplayCopyDisplayMode", [_U32], _P),
        ("CGDisplayModeGetPixelWidth", [_P], size),
        ("CGDisplayModeGetPixelHeight", [_P], size),
        ("CGDisplayModeRelease", [_P], None),
        ("CGImageGetWidth", [_P], size),
        ("CGImageGetHeight", [_P], size),
        ("CGImageRelease", [_P], None),
        ("CGColorSpaceCreateDeviceRGB", [], _P),
        ("CGBitmapContextCreate", [_P, size, size, size, size, _P, _U32], _P),
        ("CGContextDrawImage", [_P, Rect, _P], None),
        ("CGContextRelease", [_P], None),
        ("CGEventSourceCreate", [ctypes.c_int32], _P),
        ("CGEventCreateMouseEvent", [_P, _U32, Point, _U32], _P),
        ("CGEventCreateKeyboardEvent", [_P, ctypes.c_uint16, boolean], _P),
        ("CGEventCreateScrollWheelEvent2", [_P, _U32, _U32] + [ctypes.c_int32] * 3, _P),
        ("CGEventSetIntegerValueField", [_P, _U32, ctypes.c_int64], None),
        ("CGEventGetFlags", [_P], ctypes.c_uint64),
        ("CGEventSetFlags", [_P, ctypes.c_uint64], None),
        ("CGEventPost", [_U32, _P], None),
        ("CGPreflightScreenCaptureAccess", [], boolean),
        ("CGRequestScreenCaptureAccess", [], boolean),
        ("CGPreflightPostEventAccess", [], boolean),
        ("CGRequestPostEventAccess", [], boolean),
    ):
        function = getattr(cg, name)
        function.argtypes, function.restype = args, result
    _loaded["cg"] = cg
    return cg


# ---- 权限 ----
def permission_problem():
    """缺少权限时弹出系统提示，并返回给用户看的话；都有时返回空字符串。"""
    cg, missing = graphics(), []
    if not cg.CGPreflightScreenCaptureAccess():
        cg.CGRequestScreenCaptureAccess()
        missing.append("屏幕录制")
    if not cg.CGPreflightPostEventAccess():
        cg.CGRequestPostEventAccess()
        missing.append("辅助功能")
    if not missing:
        return ""
    return f"请在系统设置的“隐私与安全性”里允许{'和'.join(missing)}，再重新打开 ShibaFlip"


# ---- 截屏 ----
def fit_pixels(pixels, limit):
    scale = min(1, limit[0] / pixels[0], limit[1] / pixels[1]) if limit else 1
    return max(1, round(pixels[0] * scale)), max(1, round(pixels[1] * scale))


def looks_blank(image):
    """整幅只有一种颜色：新系统上老接口会这样，表示其实没截到。"""
    return all(low == high for low, high in image.resize((64, 64), Image.NEAREST).getextrema())


class BlockDescriptor(ctypes.Structure):
    _fields_ = [("reserved", ctypes.c_ulong), ("size", ctypes.c_ulong), ("signature", ctypes.c_char_p)]


class BlockLiteral(ctypes.Structure):
    _fields_ = [("isa", _P), ("flags", ctypes.c_int), ("reserved", ctypes.c_int), ("invoke", _P),
                ("descriptor", ctypes.POINTER(BlockDescriptor))]


BLOCK_CALL = ctypes.CFUNCTYPE(None, _P, _P, _P)


class Block:
    """把 Python 函数包装成苹果接口要的"完成后请调用我"。对象要一直留着，不能中途回收。"""

    def __init__(self, function, isa):
        self.call = BLOCK_CALL(function)
        self.descriptor = BlockDescriptor(0, ctypes.sizeof(BlockLiteral), b"v24@?0@8@16")
        # 1<<28：全局的，不用复制；1<<30：带有参数说明
        self.literal = BlockLiteral(isa, (1 << 28) | (1 << 30), 0, ctypes.cast(self.call, _P),
                                    ctypes.pointer(self.descriptor))
        self.pointer = ctypes.addressof(self.literal)


class ObjC:
    def __init__(self):
        self.lib = ctypes.CDLL("/usr/lib/libobjc.A.dylib")
        self.core = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
        for library, name, args, result in (
            (self.lib, "objc_getClass", [ctypes.c_char_p], _P), (self.lib, "sel_registerName", [ctypes.c_char_p], _P),
            (self.lib, "objc_autoreleasePoolPush", [], _P), (self.lib, "objc_autoreleasePoolPop", [_P], None),
            (self.core, "CFRetain", [_P], _P), (self.core, "CFRelease", [_P], None),
        ):
            function = getattr(library, name)
            function.argtypes, function.restype = args, result
        self.address = ctypes.cast(self.lib.objc_msgSend, _P).value
        self.block_class = ctypes.addressof(_P.in_dll(ctypes.CDLL(None), "_NSConcreteGlobalBlock"))

    def cls(self, name):
        found = self.lib.objc_getClass(name.encode())
        if not found:
            raise OSError(f"系统没有 {name}")
        return found

    def send(self, target, selector, *values, types=(), result=_P):
        call = ctypes.CFUNCTYPE(result, _P, _P, *types)(self.address)
        return call(target, self.lib.sel_registerName(selector.encode()), *values)


class KitCapture:
    """ScreenCaptureKit，macOS 14 起。苹果推荐的方式，缩放由显卡完成，也能排除悬浮条。"""

    def __init__(self):
        ctypes.CDLL("/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit")
        graphics().CGMainDisplayID()   # 没有窗口的程序要先连上图形系统，否则下面会崩溃
        self.objc, self.results = ObjC(), queue.Queue()
        self.objc.cls("SCScreenshotManager")
        self.block = Block(self._finished, self.objc.block_class)
        self.filter, self.display = None, None

    def _finished(self, _block, value, _error):
        """在系统的线程里被调用。先留住结果，用完再放掉。"""
        if value:
            self.objc.core.CFRetain(value)
        self.results.put(value)

    def _ask(self, start):
        while not self.results.empty():      # 上次超时后才到的结果
            late = self.results.get()
            if late:
                self.objc.core.CFRelease(late)
        start()
        try:
            value = self.results.get(timeout=5)
        except queue.Empty:
            value = None
        if not value:
            raise OSError("ScreenCaptureKit 没有给出画面")
        return value

    def _items(self, array):
        count = self.objc.send(array, "count", result=ctypes.c_ulong)
        return [self.objc.send(array, "objectAtIndex:", i, types=[ctypes.c_ulong]) for i in range(count)]

    def _is_bar(self, window):
        send = self.objc.send
        owner, title = send(window, "owningApplication"), send(window, "title")
        if not owner or not title or send(owner, "processID", result=ctypes.c_int32) != os.getpid():
            return False
        return send(title, "UTF8String", result=ctypes.c_char_p) == BAR_TITLE.encode()

    def _choose(self, display):
        send, block = self.objc.send, self.block.pointer
        content = self._ask(lambda: send(self.objc.cls("SCShareableContent"),
                                         "getShareableContentWithCompletionHandler:", block, types=[_P], result=None))
        try:
            for item in self._items(send(content, "displays")):
                if send(item, "displayID", result=_U32) == display:
                    hidden = send(self.objc.cls("NSMutableArray"), "array")
                    for window in self._items(send(content, "windows")):
                        if self._is_bar(window):
                            send(hidden, "addObject:", window, types=[_P], result=None)
                    self.close()
                    self.filter = send(send(self.objc.cls("SCContentFilter"), "alloc"),
                                       "initWithDisplay:excludingWindows:", item, hidden, types=[_P, _P])
                    self.display = display
                    return
        finally:
            self.objc.core.CFRelease(content)
        raise OSError("没有找到这台显示器")

    def image(self, display, size):
        send = self.objc.send
        if self.display != display:
            self._choose(display)
        config = send(send(self.objc.cls("SCStreamConfiguration"), "alloc"), "init")
        try:
            send(config, "setWidth:", size[0], types=[ctypes.c_size_t], result=None)
            send(config, "setHeight:", size[1], types=[ctypes.c_size_t], result=None)
            send(config, "setShowsCursor:", False, types=[ctypes.c_bool], result=None)
            return self._ask(lambda: send(
                self.objc.cls("SCScreenshotManager"), "captureImageWithFilter:configuration:completionHandler:",
                self.filter, config, self.block.pointer, types=[_P, _P, _P], result=None))
        finally:
            self.objc.core.CFRelease(config)

    def close(self):
        if self.filter:
            self.objc.core.CFRelease(self.filter)
        self.filter = self.display = None


class OldCapture:
    """CGDisplayCreateImage。老系统用；新系统上可能只给一张灰图。"""

    def __init__(self):
        self.create = graphics().CGDisplayCreateImage   # 被删掉的话这里会抛出 AttributeError
        self.create.argtypes, self.create.restype = [_U32], _P

    def image(self, display, _size):
        found = self.create(display)
        if not found:
            raise OSError("现在不能截屏")
        return found

    def close(self):
        pass


class CommandCapture:
    """系统自带的 screencapture 命令。最稳，但是慢。"""

    def picture(self, area):
        with tempfile.TemporaryDirectory() as folder:   # 只有当前用户能读，用完就删
            path = Path(folder, "screen.jpg")
            done = subprocess.run(["/usr/sbin/screencapture", "-x", "-t", "jpg", "-R",
                                   ",".join(str(v) for v in area), str(path)], capture_output=True, timeout=10)
            if done.returncode or not path.exists():
                raise OSError("现在不能截屏")
            with Image.open(path) as image:
                return image.convert("RGB")

    def close(self):
        pass


METHODS = {"kit": KitCapture, "old": OldCapture, "command": CommandCapture}
ERRORS = (OSError, AttributeError, ValueError, ctypes.ArgumentError, subprocess.TimeoutExpired)


def display_at(area):
    cg, ids, count = graphics(), (_U32 * 16)(), _U32()
    cg.CGGetActiveDisplayList(16, ids, ctypes.byref(count))
    for display in ids[:count.value]:
        b = cg.CGDisplayBounds(display)
        if (int(b.x), int(b.y), int(b.width), int(b.height)) == tuple(area):
            return display
    raise OSError("没有找到这台显示器")


class Grabber:
    limit = None    # 对方最多要多大，由 host.py 设置；直接截成这么大，不用再缩小

    def __init__(self, method=None):
        self.name, self.method = method, None

    def grab(self, area, fast=False):
        if not graphics().CGPreflightScreenCaptureAccess():
            raise OSError("没有屏幕录制权限")   # 否则系统只给一张没有窗口的桌面
        try:
            if not self.method:
                self.method = METHODS[self.name or best_method()]()
            if isinstance(self.method, CommandCapture):
                return self.method.picture(area)
            if "objc" not in _loaded:
                _loaded["objc"] = ObjC().lib
            pool = _loaded["objc"].objc_autoreleasePoolPush()
            try:
                return self._native(display_at(area))
            finally:
                _loaded["objc"].objc_autoreleasePoolPop(pool)
        except ERRORS as error:
            self.close()      # 下次从头再来：显示器变了，或该换一种方法
            raise OSError(str(error)) from error

    def _native(self, display):
        cg = graphics()
        mode = cg.CGDisplayCopyDisplayMode(display)
        if not mode:
            raise OSError("显示器不可用")
        pixels = cg.CGDisplayModeGetPixelWidth(mode), cg.CGDisplayModeGetPixelHeight(mode)
        cg.CGDisplayModeRelease(mode)
        size = width, height = fit_pixels(pixels, self.limit)
        image = self.method.image(display, size)
        try:
            space = _loaded.get("space")
            if not space:
                space = _loaded["space"] = cg.CGColorSpaceCreateDeviceRGB()
            data = ctypes.create_string_buffer(width * height * 4)
            # 每像素 4 字节，顺序是蓝绿红空
            context = cg.CGBitmapContextCreate(data, width, height, 8, width * 4, space, 6 | (2 << 12))
            if not context:
                raise OSError("无法分配截屏内存")
            cg.CGContextDrawImage(context, Rect(0, 0, width, height), image)
            cg.CGContextRelease(context)
        finally:
            cg.CGImageRelease(image)
        return Image.frombuffer("RGB", size, data.raw, "raw", "BGRX", 0, 1)

    def close(self):
        if self.method:
            self.method.close()
            self.method = None


def probe(name):
    """在单独的进程里试一种截屏方法。它崩溃了也不影响软件本身。"""
    try:
        done = subprocess.run([sys.executable, os.path.abspath(__file__), "--probe", name],
                              capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired):
        return False, "没有反应"
    lines = done.stdout.strip().splitlines()
    return done.returncode == 0 and bool(lines), lines[-1] if lines else f"异常退出 {done.returncode}"


def best_method(test=probe, clock=time.monotonic):
    """记住能用的方法。都不行时先用最慢的，一分钟后再试，免得刚好锁屏就一直慢下去。"""
    name, until = _loaded.get("method", (None, 0))
    if not name or clock() > until:
        name = next((n for n in ("kit", "old") if test(n)[0]), None)
        until = float("inf") if name else clock() + 60
        name = name or "command"
        _loaded["method"] = name, until
    return name


def list_screens():
    return screens()


# ---- 键盘鼠标 ----
SHIFT, CONTROL, OPTION, COMMAND, FN, PAD = 0x20000, 0x40000, 0x80000, 0x100000, 0x800000, 0x200000
MODIFIERS = {0x38: SHIFT, 0x3C: SHIFT, 0x3B: CONTROL, 0x3E: CONTROL, 0x3A: OPTION, 0x3D: OPTION,
             0x37: COMMAND, 0x36: COMMAND}
CHARS = dict(zip("asdfhgzxcvbqweryt123465=97-80]ou[ip", [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
    0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23]))
CHARS.update(zip("lj'k;\\,/nm.` ", [0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x32, 0x31]))
CHARS.update({upper: CHARS[lower] for upper, lower in zip('!@#$%^&*()_+{}|:"<>?~', "1234567890-=[]\\;',./`")})
# Windows 键码 -> Mac 键码。Win 键当作 Command，Alt 当作 Option
CODES = {ord(c.upper()): code for c, code in CHARS.items() if c.isalnum()}
CODES.update({vk: CHARS[c] for vk, c in zip((0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0, 0xDB, 0xDC, 0xDD, 0xDE, 0x20),
                                            ";=,-./`[\\]' ")})
CODES.update({0x08: 0x33, 0x09: 0x30, 0x0D: 0x24, 0x1B: 0x35, 0x21: 0x74, 0x22: 0x79, 0x23: 0x77, 0x24: 0x73,
              0x25: 0x7B, 0x26: 0x7E, 0x27: 0x7C, 0x28: 0x7D, 0x2D: 0x72, 0x2E: 0x75, 0x90: 0x47,
              0x10: 0x38, 0x11: 0x3B, 0x12: 0x3A, 0xA0: 0x38, 0xA1: 0x3C, 0xA2: 0x3B, 0xA3: 0x3E, 0xA4: 0x3A,
              0xA5: 0x3D, 0x5B: 0x37, 0x5C: 0x36})
CODES.update(zip(range(0x60, 0x70), (0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5B, 0x5C,
                                     0x43, 0x45, 0x41, 0x4E, 0x41, 0x4B)))
CODES.update(zip(range(0x70, 0x84), (0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F,
                                     0x69, 0x6B, 0x71, 0x6A, 0x40, 0x4F, 0x50, 0x5A)))


def key_code(vk, name, char):
    """换算成 Mac 键码，认不出返回 None。"""
    if not isinstance(vk, int):
        vk = NAMES.get(name)
    if vk is not None:
        return CODES.get(vk)
    return CHARS.get(char.lower()) if isinstance(char, str) and len(char) == 1 else None


# 按键编号 -> (按下, 松开, 拖动, 苹果的按键编号)。对方的 2 是中键，3 是右键
BUTTONS = {1: (1, 2, 6, 0), 2: (25, 26, 27, 2), 3: (3, 4, 7, 1), 4: (25, 26, 27, 3), 5: (25, 26, 27, 4)}


class Injector:
    def __init__(self, cg=None, release=None, clock=time.monotonic):
        self.cg = cg or graphics()
        self.release = release or ObjC().core.CFRelease
        self.clock = clock
        self.source = self.cg.CGEventSourceCreate(1)
        self.keys, self.buttons = set(), []
        self.at, self.last_click, self.clicks = (0, 0), None, 0

    def _post(self, event, keep_flags=0):
        if event:
            # 明确写上按着哪些修饰键，Command+C 之类才可靠
            held = 0
            for code in self.keys:
                held |= MODIFIERS.get(code, 0)
            self.cg.CGEventSetFlags(event, held | keep_flags)
            self.cg.CGEventPost(0, event)
            self.release(event)

    def _mouse(self, kind, button, clicks=0):
        event = self.cg.CGEventCreateMouseEvent(self.source, kind, Point(*self.at), button)
        if event and clicks:
            self.cg.CGEventSetIntegerValueField(event, 1, clicks)   # 双击、三击要自己标明
        self._post(event)

    def move(self, x, y):
        self.at = (x, y)
        if self.buttons:
            _, _, drag, button = BUTTONS[self.buttons[-1]]
            self._mouse(drag, button, self.clicks)
        else:
            self._mouse(5, 0)

    def button(self, number, down):
        if number not in BUTTONS or down == (number in self.buttons):
            return
        press, release, _, button = BUTTONS[number]
        if down:
            now, last = self.clock(), self.last_click
            near = last and last[0] == number and now - last[1] < 0.5 and \
                abs(last[2][0] - self.at[0]) <= 4 and abs(last[2][1] - self.at[1]) <= 4
            self.clicks = self.clicks + 1 if near else 1
            self.last_click = (number, now, self.at)
            self.buttons.append(number)
        else:
            self.buttons.remove(number)
        self._mouse(press if down else release, button, self.clicks)

    def wheel(self, dx, dy):
        # 滚轮一格是 120，约合 48 像素；Mac 的横向滚动方向和 Windows 相反
        self._post(self.cg.CGEventCreateScrollWheelEvent2(self.source, 0, 2, round(dy * 0.4), round(-dx * 0.4), 0))

    def key(self, vk, name, char, down):
        code = key_code(vk, name, char)
        if code is not None and (down or code in self.keys):
            self._key(code, down)

    def _key(self, code, down):
        (self.keys.add if down else self.keys.discard)(code)
        event = self.cg.CGEventCreateKeyboardEvent(self.source, code, down)
        # 方向键、F 键自带的标记要保留
        self._post(event, self.cg.CGEventGetFlags(event) & (FN | PAD) if event else 0)

    def release_all(self):
        """断线或切走时松开所有按键。"""
        for code in list(self.keys):
            self._key(code, False)
        for number in list(self.buttons):
            self.button(number, False)


def main():
    if "--probe" in sys.argv:
        name = sys.argv[sys.argv.index("--probe") + 1]
        grabber, area = Grabber(name), list_screens()[0]
        grabber.limit = (1920, 1080)
        grabber.grab(area)
        started = time.monotonic()
        for _ in range(3):
            image = grabber.grab(area)
        if looks_blank(image):
            sys.exit("只截到一种颜色")
        print(f"{image.size[0]}x{image.size[1]}，每次 {(time.monotonic() - started) / 3 * 1000:.0f} 毫秒")
        return
    print("macOS", platform.mac_ver()[0], "Python", sys.version.split()[0])
    print("权限：", permission_problem() or "都有了")
    print("显示器：", list_screens())
    for name in METHODS:
        good, text = probe(name)
        print(f"截屏方法 {name}：{'可用' if good else '不可用'}，{text}")


if __name__ == "__main__":
    main()
