"""看远程画面时接管键盘，让 Alt+Tab、Win 键等也发给对方。

只在远程窗口处于最前面时接管，其他时候原样放行。Ctrl+Alt+Del 永远由本机处理。
"""
import ctypes
import threading
from ctypes import wintypes

CTRL, ALT = {0x11, 0xA2, 0xA3}, {0x12, 0xA4, 0xA5}


class _Info(ctypes.Structure):
    _fields_ = [("vk", wintypes.DWORD), ("scan", wintypes.DWORD), ("flags", wintypes.DWORD),
                ("time", wintypes.DWORD), ("extra", ctypes.c_size_t)]


class KeyFilter:
    """决定每个按键的去向，和系统接口分开，方便测试。"""

    def __init__(self, on_key, on_shortcut):
        self.on_key, self.on_shortcut = on_key, on_shortcut
        self.active, self.down, self.eaten, self.modifiers = False, set(), set(), set()

    def handle(self, vk, down):
        """返回 True 表示本机不再处理这个键。"""
        if vk in CTRL | ALT:   # 一直记着，按住 Ctrl+Alt 连续换数字也有效
            (self.modifiers.add if down else self.modifiers.discard)(vk)
        if vk in self.eaten:
            if not down:
                self.eaten.discard(vk)
            return True
        if not self.active:
            return False
        if down and vk not in self.down and self.modifiers & CTRL and self.modifiers & ALT:
            shortcut = vk - 0x30 if 0x30 <= vk <= 0x39 else "full" if vk == 0x0D else None
            if shortcut is not None:
                self.eaten.add(vk)
                self.on_shortcut(shortcut)
                return True
        if not down and vk not in self.down:
            return False   # 是在接管之前按下的，松开也要让本机知道
        (self.down.add if down else self.down.discard)(vk)
        self.on_key(vk, down)
        return True

    def activate(self, on):
        if not on:
            self.down.clear()
        self.active = on


class KeyboardHook(threading.Thread):
    def __init__(self, on_key, on_shortcut):
        super().__init__(daemon=True)
        self.filter = KeyFilter(on_key, on_shortcut)
        self.installed = None

    def run(self):
        user32 = ctypes.WinDLL("user32", use_last_error=True)
        procedure = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, ctypes.c_int, ctypes.c_size_t, ctypes.c_void_p)
        user32.CallNextHookEx.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_size_t, ctypes.c_void_p]
        user32.CallNextHookEx.restype = ctypes.c_ssize_t
        user32.SetWindowsHookExW.argtypes = [ctypes.c_int, procedure, ctypes.c_void_p, wintypes.DWORD]
        user32.SetWindowsHookExW.restype = ctypes.c_void_p

        @procedure
        def hook(code, kind, address):
            if code == 0:
                info = ctypes.cast(address, ctypes.POINTER(_Info)).contents
                # 0x10 是软件模拟出来的键，放过它，否则两台互相远程时会绕圈
                if not info.flags & 0x10 and self.filter.handle(info.vk, kind in (0x100, 0x104)):
                    return 1
            return user32.CallNextHookEx(None, code, kind, address)

        self.procedure = hook
        self.installed = bool(user32.SetWindowsHookExW(13, hook, None, 0))
        if self.installed:
            message = wintypes.MSG()
            while user32.GetMessageW(ctypes.byref(message), None, 0, 0) > 0:
                pass
