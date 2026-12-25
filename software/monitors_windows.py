"""Windows：用系统自带的 dxva2.dll，不需要安装别的东西。"""
import ctypes
import time
from ctypes import wintypes

from monitors import INPUT_SOURCE, Monitor, parse_inputs


class _PhysicalMonitor(ctypes.Structure):
    _fields_ = [("handle", wintypes.HANDLE), ("description", wintypes.WCHAR * 128)]


class _MonitorInfo(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("monitor", wintypes.RECT),
                ("work", wintypes.RECT), ("flags", wintypes.DWORD),
                ("device", wintypes.WCHAR * 32)]


class _DisplayDevice(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("name", wintypes.WCHAR * 32),
                ("text", wintypes.WCHAR * 128), ("flags", wintypes.DWORD),
                ("id", wintypes.WCHAR * 128), ("reg", wintypes.WCHAR * 128)]


class MonitorController:
    def __init__(self):
        self.user32 = ctypes.WinDLL("user32", use_last_error=True)
        self.dxva2 = ctypes.WinDLL("dxva2", use_last_error=True)
        self.enum_proc = ctypes.WINFUNCTYPE(
            wintypes.BOOL, wintypes.HANDLE, wintypes.HDC,
            ctypes.POINTER(wintypes.RECT), wintypes.LPARAM)
        dword_p = ctypes.POINTER(wintypes.DWORD)
        for dll, name, args in (
            (self.user32, "EnumDisplayMonitors",
             [wintypes.HDC, ctypes.c_void_p, self.enum_proc, wintypes.LPARAM]),
            (self.user32, "GetMonitorInfoW", [wintypes.HANDLE, ctypes.POINTER(_MonitorInfo)]),
            (self.user32, "EnumDisplayDevicesW",
             [wintypes.LPCWSTR, wintypes.DWORD, ctypes.POINTER(_DisplayDevice), wintypes.DWORD]),
            (self.dxva2, "GetNumberOfPhysicalMonitorsFromHMONITOR", [wintypes.HANDLE, dword_p]),
            (self.dxva2, "GetPhysicalMonitorsFromHMONITOR",
             [wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(_PhysicalMonitor)]),
            (self.dxva2, "DestroyPhysicalMonitor", [wintypes.HANDLE]),
            (self.dxva2, "GetVCPFeatureAndVCPFeatureReply",
             [wintypes.HANDLE, wintypes.BYTE, dword_p, dword_p, dword_p]),
            (self.dxva2, "SetVCPFeature", [wintypes.HANDLE, wintypes.BYTE, wintypes.DWORD]),
            (self.dxva2, "GetCapabilitiesStringLength", [wintypes.HANDLE, dword_p]),
            (self.dxva2, "CapabilitiesRequestAndCapabilitiesReply",
             [wintypes.HANDLE, ctypes.c_char_p, wintypes.DWORD]),
        ):
            function = getattr(dll, name)
            function.argtypes = args
            function.restype = wintypes.BOOL

    def _open(self):
        """逐个给出 (key, 名称, 句柄)，用完自动释放。"""
        logical = []

        def collect(handle, _dc, _rect, _data):
            logical.append(handle)
            return True

        self.user32.EnumDisplayMonitors(None, None, self.enum_proc(collect), 0)
        for hmonitor in logical:
            info = _MonitorInfo(size=ctypes.sizeof(_MonitorInfo))
            if not self.user32.GetMonitorInfoW(hmonitor, ctypes.byref(info)):
                continue
            count = wintypes.DWORD()
            if not self.dxva2.GetNumberOfPhysicalMonitorsFromHMONITOR(
                    hmonitor, ctypes.byref(count)) or not count.value:
                continue
            physical = (_PhysicalMonitor * count.value)()
            if not self.dxva2.GetPhysicalMonitorsFromHMONITOR(hmonitor, count, physical):
                continue
            try:
                for index, item in enumerate(physical):
                    device = _DisplayDevice(size=ctypes.sizeof(_DisplayDevice))
                    found = self.user32.EnumDisplayDevicesW(
                        info.device, index, ctypes.byref(device), 1)
                    key = device.id if found and device.id else f"{info.device}#{index}"
                    yield key, item.description or "显示器", item.handle
            finally:
                for item in physical:
                    self.dxva2.DestroyPhysicalMonitor(item.handle)

    def _read_input(self, handle):
        kind, current, maximum = wintypes.DWORD(), wintypes.DWORD(), wintypes.DWORD()
        for _ in range(3):  # DDC 总线慢，偶尔会读失败
            if self.dxva2.GetVCPFeatureAndVCPFeatureReply(
                    handle, INPUT_SOURCE, ctypes.byref(kind),
                    ctypes.byref(current), ctypes.byref(maximum)):
                return current.value & 0xFF  # 有些显示器会在高字节重复一遍
            time.sleep(0.05)
        return None

    def _read_capabilities(self, handle):
        length = wintypes.DWORD()
        if not self.dxva2.GetCapabilitiesStringLength(handle, ctypes.byref(length)):
            return ""
        buffer = ctypes.create_string_buffer(length.value + 1)
        if not self.dxva2.CapabilitiesRequestAndCapabilitiesReply(handle, buffer, length):
            return ""
        return buffer.value.decode("ascii", "ignore")

    def scan(self):
        monitors = []
        for key, name, handle in self._open():
            current = self._read_input(handle)
            inputs = ()
            if current is not None:
                inputs = tuple(parse_inputs(self._read_capabilities(handle)))
            monitors.append(Monitor(key, name, current, inputs))
        return monitors

    def apply(self, targets):
        """targets: {显示器 key: 输入源数值}。返回失败的显示器名称。"""
        failed, seen = [], set()
        for key, name, handle in self._open():
            if key not in targets:
                continue
            seen.add(key)
            for _ in range(3):
                if self.dxva2.SetVCPFeature(handle, INPUT_SOURCE, targets[key]):
                    break
                time.sleep(0.05)
            else:
                failed.append(name)
        failed += ["未连接的显示器"] * len(set(targets) - seen)
        return failed
