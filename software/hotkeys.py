"""全局快捷键：Ctrl+Alt+1 到 9 切换电脑，Ctrl+Alt+0 显示或隐藏悬浮条。

start(on_number, on_problem) 必须在主线程调用；回调可能来自别的线程。
"""
import ctypes
import ctypes.util
import os
import sys
import threading

LABEL = "Control+Option+" if sys.platform == "darwin" else "Ctrl+Alt+"
_keep = []  # 防止交给系统的回调被 Python 回收


def _windows(on_number, on_problem):
    from ctypes import wintypes

    def work():
        user32 = ctypes.WinDLL("user32", use_last_error=True)
        for number in range(10):
            if not user32.RegisterHotKey(None, number + 1, 0x4003, 0x30 + number):
                on_problem(f"快捷键 {LABEL}{number} 被其他软件占用，仍可点击切换")
        message = wintypes.MSG()
        while user32.GetMessageW(ctypes.byref(message), None, 0, 0) > 0:
            if message.message == 0x0312:
                on_number(message.wParam - 1)

    threading.Thread(target=work, daemon=True).start()


def _mac(on_number, on_problem):
    """用 Carbon 的 RegisterEventHotKey，不需要"辅助功能"权限。"""
    class HotKeyID(ctypes.Structure):
        _fields_ = [("signature", ctypes.c_uint32), ("id", ctypes.c_uint32)]

    class EventType(ctypes.Structure):
        _fields_ = [("kind_class", ctypes.c_uint32), ("kind", ctypes.c_uint32)]

    def code(text):
        return int.from_bytes(text.encode(), "big")

    void, u32 = ctypes.c_void_p, ctypes.c_uint32
    carbon = ctypes.CDLL("/System/Library/Frameworks/Carbon.framework/Carbon")
    handler_type = ctypes.CFUNCTYPE(ctypes.c_int32, void, void, void)
    carbon.GetApplicationEventTarget.restype = void
    carbon.InstallEventHandler.argtypes = [void, handler_type, ctypes.c_ulong, ctypes.POINTER(EventType), void, void]
    carbon.RegisterEventHotKey.argtypes = [u32, u32, HotKeyID, void, u32, ctypes.POINTER(void)]
    carbon.GetEventParameter.argtypes = [void, u32, u32, void, ctypes.c_ulong, void, void]

    @handler_type
    def handler(_next, event, _data):
        pressed = HotKeyID()
        if carbon.GetEventParameter(event, code("----"), code("hkid"), None,
                                    ctypes.sizeof(pressed), None, ctypes.byref(pressed)) == 0:
            on_number(pressed.id)
        return 0

    _keep.append(handler)
    target = carbon.GetApplicationEventTarget()
    carbon.InstallEventHandler(target, handler, 1, ctypes.byref(EventType(code("keyb"), 5)), None, None)
    # 数字键 0 到 9 在 Mac 上的键码；0x1800 是 Control + Option
    for number, key in enumerate((29, 18, 19, 20, 21, 23, 22, 26, 28, 25)):
        reference = void()
        if carbon.RegisterEventHotKey(key, 0x1800, HotKeyID(code("SFlp"), number), target, 0, ctypes.byref(reference)):
            on_problem(f"快捷键 {LABEL}{number} 被其他软件占用，仍可点击切换")
        _keep.append(reference)


def _x11(on_number, on_problem):
    name = ctypes.util.find_library("X11")
    if os.environ.get("XDG_SESSION_TYPE") == "wayland" or not name:
        # Wayland 出于安全考虑不允许软件监听全局按键
        on_problem("这个桌面不支持软件自带快捷键，请按指南在系统设置里添加")
        return
    void, ulong, integer = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int

    class KeyEvent(ctypes.Structure):
        _fields_ = [("type", integer), ("serial", ulong), ("send_event", integer), ("display", void),
                    ("window", ulong), ("root", ulong), ("subwindow", ulong), ("time", ulong),
                    ("x", integer), ("y", integer), ("x_root", integer), ("y_root", integer),
                    ("state", ctypes.c_uint), ("keycode", ctypes.c_uint), ("same_screen", integer)]

    class Event(ctypes.Union):
        _fields_ = [("type", integer), ("key", KeyEvent), ("pad", ctypes.c_long * 24)]

    x = ctypes.CDLL(name)
    handler_type = ctypes.CFUNCTYPE(integer, void, void)
    x.XOpenDisplay.argtypes, x.XOpenDisplay.restype = [ctypes.c_char_p], void
    x.XDefaultRootWindow.argtypes, x.XDefaultRootWindow.restype = [void], ulong
    x.XKeysymToKeycode.argtypes, x.XKeysymToKeycode.restype = [void, ulong], ctypes.c_ubyte
    x.XGrabKey.argtypes = [void, integer, ctypes.c_uint, ulong, integer, integer, integer]
    x.XSync.argtypes = [void, integer]
    x.XNextEvent.argtypes = [void, void]
    x.XSetErrorHandler.argtypes, x.XSetErrorHandler.restype = [void], void
    display = x.XOpenDisplay(None)
    if not display:
        on_problem("无法注册快捷键，仍可点击切换")
        return
    root, refused, codes = x.XDefaultRootWindow(display), [], {}

    # 按键被占用时 X11 默认会结束整个程序，所以注册期间换成自己的处理
    @handler_type
    def on_error(_display, _event):
        refused.append(True)
        return 0

    previous = x.XSetErrorHandler(ctypes.cast(on_error, void))
    for number in range(10):
        keycode = x.XKeysymToKeycode(display, 0x30 + number)
        codes[keycode] = number
        refused.clear()
        for locks in (0, 0x2, 0x10, 0x12):  # 大写锁定、数字锁定开着时也要有效
            x.XGrabKey(display, keycode, 0x4 | 0x8 | locks, root, 0, 1, 1)
        x.XSync(display, 0)
        if refused:
            on_problem(f"快捷键 {LABEL}{number} 被其他软件占用，仍可点击切换")
    x.XSetErrorHandler(previous)

    def work():
        event = Event()
        while True:
            x.XNextEvent(display, ctypes.byref(event))
            if event.type == 2 and event.key.keycode in codes:
                on_number(codes[event.key.keycode])

    threading.Thread(target=work, daemon=True).start()


def start(on_number, on_problem):
    system = {"win32": _windows, "darwin": _mac}.get(sys.platform, _x11)
    try:
        system(on_number, on_problem)
    except (OSError, AttributeError) as error:
        on_problem(f"快捷键没有启动：{error}")
