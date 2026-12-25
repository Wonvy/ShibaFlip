"""Windows 串口（只用系统自带接口，不需要装 pyserial）。"""
import ctypes
import winreg
from ctypes import wintypes

USB_VENDOR = "VID_2E8A"  # 树莓派 Pico


def find_ports():
    """列出当前插着的、属于 Pico 的 COM 口，不去碰其他串口设备。"""
    try:
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DEVICEMAP\SERIALCOMM") as key:
            present = {winreg.EnumValue(key, i)[1] for i in range(winreg.QueryInfoKey(key)[1])}
    except OSError:
        return []
    ports = []
    root = r"SYSTEM\CurrentControlSet\Enum\USB"
    try:
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, root) as usb:
            for i in range(winreg.QueryInfoKey(usb)[0]):
                product = winreg.EnumKey(usb, i)
                if not product.upper().startswith(USB_VENDOR):
                    continue
                with winreg.OpenKey(usb, product) as instances:
                    for j in range(winreg.QueryInfoKey(instances)[0]):
                        path = winreg.EnumKey(instances, j) + r"\Device Parameters"
                        try:
                            with winreg.OpenKey(instances, path) as parameters:
                                name = winreg.QueryValueEx(parameters, "PortName")[0]
                        except OSError:
                            continue
                        if name in present and name not in ports:
                            ports.append(name)
    except OSError:
        pass
    return ports


class _DCB(ctypes.Structure):
    _fields_ = [("length", wintypes.DWORD), ("baud", wintypes.DWORD),
                ("flags", wintypes.DWORD), ("reserved", wintypes.WORD),
                ("xon_lim", wintypes.WORD), ("xoff_lim", wintypes.WORD),
                ("byte_size", ctypes.c_ubyte), ("parity", ctypes.c_ubyte),
                ("stop_bits", ctypes.c_ubyte), ("chars", ctypes.c_char * 5),
                ("reserved1", wintypes.WORD)]


class _Timeouts(ctypes.Structure):
    _fields_ = [(n, wintypes.DWORD) for n in
                ("read_interval", "read_multiplier", "read_constant",
                 "write_multiplier", "write_constant")]


class SerialPort:
    def __init__(self, name):
        self.k32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self.k32.CreateFileW.restype = wintypes.HANDLE
        self.k32.CreateFileW.argtypes = [
            wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
            wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
        for function in ("ReadFile", "WriteFile"):
            getattr(self.k32, function).argtypes = [
                wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p]
        self.k32.CloseHandle.argtypes = [wintypes.HANDLE]
        self.k32.GetCommState.argtypes = [wintypes.HANDLE, ctypes.POINTER(_DCB)]
        self.k32.SetCommState.argtypes = [wintypes.HANDLE, ctypes.POINTER(_DCB)]
        self.k32.SetCommTimeouts.argtypes = [wintypes.HANDLE, ctypes.POINTER(_Timeouts)]
        self.handle = self.k32.CreateFileW(
            "\\\\.\\" + name, 0xC0000000, 0, None, 3, 0, None)
        if self.handle == wintypes.HANDLE(-1).value:
            self.handle = None
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            dcb = _DCB(length=ctypes.sizeof(_DCB))
            self._check(self.k32.GetCommState(self.handle, ctypes.byref(dcb)))
            dcb.baud, dcb.byte_size, dcb.parity, dcb.stop_bits = 115200, 8, 0, 0
            dcb.flags = 0x1 | 0x10  # 二进制模式 + DTR 开启（告诉设备电脑已连接）
            self._check(self.k32.SetCommState(self.handle, ctypes.byref(dcb)))
            self._check(self.k32.SetCommTimeouts(
                self.handle, ctypes.byref(_Timeouts(10, 0, 50, 0, 500))))
        except OSError:
            self.close()
            raise

    @staticmethod
    def _check(ok):
        if not ok:
            raise ctypes.WinError(ctypes.get_last_error())

    def read(self):
        buffer, count = ctypes.create_string_buffer(128), wintypes.DWORD()
        self._check(self.k32.ReadFile(self.handle, buffer, 128, ctypes.byref(count), None))
        return buffer.raw[:count.value]

    def write(self, data):
        count = wintypes.DWORD()
        self._check(self.k32.WriteFile(self.handle, data, len(data), ctypes.byref(count), None))
        if count.value != len(data):
            raise OSError("串口写入超时")

    def close(self):
        if self.handle is not None:
            self.k32.CloseHandle(self.handle)
            self.handle = None
