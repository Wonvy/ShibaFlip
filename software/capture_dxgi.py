"""Windows 的快速截屏（DXGI 桌面复制）。只有画面变化时才给出新的一帧。

直接按编号调用系统的 COM 接口，所以不需要安装别的东西。
任何一步失败都抛出 OSError，由调用的一方改用普通截屏。
"""
import ctypes
import uuid
from ctypes import wintypes

from PIL import Image

_P = ctypes.c_void_p
LOST = 0x887A0026       # 分辨率变化、锁屏等，需要重新开始
TIMEOUT = 0x887A0027    # 这段时间里画面没有变化


def _guid(text):
    return (ctypes.c_ubyte * 16).from_buffer_copy(uuid.UUID(text).bytes_le)


FACTORY1 = _guid("770aae78-f26f-4dba-a829-253c83d1b387")
OUTPUT1 = _guid("00cddea8-939b-4b83-a340-a685226666cc")
TEXTURE2D = _guid("6f15aaf2-d208-4e89-9ab4-489535d34f9c")


class _OutputDesc(ctypes.Structure):
    _fields_ = [("name", wintypes.WCHAR * 32), ("area", wintypes.RECT), ("attached", wintypes.BOOL),
                ("rotation", ctypes.c_int), ("monitor", _P)]


class _FrameInfo(ctypes.Structure):
    _fields_ = [("present", ctypes.c_longlong), ("mouse_time", ctypes.c_longlong), ("frames", wintypes.UINT),
                ("coalesced", wintypes.BOOL), ("masked", wintypes.BOOL), ("mouse_x", wintypes.LONG),
                ("mouse_y", wintypes.LONG), ("mouse_visible", wintypes.BOOL), ("metadata", wintypes.UINT),
                ("shape", wintypes.UINT)]


class _TextureDesc(ctypes.Structure):
    _fields_ = [(n, wintypes.UINT) for n in ("width", "height", "mips", "array", "format", "samples", "quality",
                                             "usage", "bind", "cpu", "misc")]


class _Mapped(ctypes.Structure):
    _fields_ = [("data", _P), ("row", wintypes.UINT), ("depth", wintypes.UINT)]


def _call(this, index, types, *args, result=ctypes.c_long):
    table = ctypes.cast(this, ctypes.POINTER(ctypes.POINTER(_P))).contents
    return ctypes.WINFUNCTYPE(result, _P, *types)(table[index])(this, *args)


def _check(code):
    if code < 0:
        error = OSError(f"DXGI 0x{code & 0xFFFFFFFF:08X}")
        error.code = code & 0xFFFFFFFF
        raise error


def _release(item):
    if item:
        _call(item, 2, [], result=ctypes.c_ulong)


class Duplicator:
    """area 是 (左, 上, 宽, 高)，必须正好是一台没有旋转的显示器。"""

    def __init__(self, area):
        self.area, self.items, self.last = area, [], None
        self.output = self.staging = None
        try:
            self._open()
        except BaseException:
            self.close()
            raise

    def _keep(self, item):
        self.items.append(item)
        return item

    def _open(self):
        x, y, width, height = self.area
        factory = _P()
        _check(ctypes.WinDLL("dxgi").CreateDXGIFactory1(ctypes.byref(FACTORY1), ctypes.byref(factory)))
        self._keep(factory)
        adapter, output = self._find(factory, (x, y, x + width, y + height))
        self.device, self.context = _P(), _P()
        _check(ctypes.WinDLL("d3d11").D3D11CreateDevice(
            adapter, 0, None, 0, None, 0, 7, ctypes.byref(self.device), None, ctypes.byref(self.context)))
        self._keep(self.device)
        self._keep(self.context)
        output1 = _P()
        _check(_call(output, 0, [_P, _P], ctypes.byref(OUTPUT1), ctypes.byref(output1)))
        self._keep(output1)
        duplication = _P()
        _check(_call(output1, 22, [_P, _P], self.device, ctypes.byref(duplication)))
        self.output = self._keep(duplication)
        # usage 3 = 可由处理器读取；格式 87 = BGRA
        desc = _TextureDesc(width, height, 1, 1, 87, 1, 0, 3, 0, 0x20000, 0)
        staging = _P()
        _check(_call(self.device, 5, [_P, _P, _P], ctypes.byref(desc), None, ctypes.byref(staging)))
        self.staging = self._keep(staging)

    def _find(self, factory, wanted):
        for i in range(16):
            adapter = _P()
            if _call(factory, 12, [wintypes.UINT, _P], i, ctypes.byref(adapter)) < 0:
                break
            self._keep(adapter)
            for j in range(16):
                output, desc = _P(), _OutputDesc()
                if _call(adapter, 7, [wintypes.UINT, _P], j, ctypes.byref(output)) < 0:
                    break
                self._keep(output)
                _check(_call(output, 7, [_P], ctypes.byref(desc)))
                r = desc.area
                if (r.left, r.top, r.right, r.bottom) == wanted and desc.rotation in (0, 1):
                    return adapter, output
        raise OSError("没有找到这台显示器")

    def grab(self, wait_ms):
        """画面没有变化时返回上一帧。"""
        info, resource = _FrameInfo(), _P()
        code = _call(self.output, 8, [wintypes.UINT, _P, _P], wait_ms, ctypes.byref(info), ctypes.byref(resource))
        if code & 0xFFFFFFFF == TIMEOUT:
            return self.last
        _check(code)
        try:
            if info.present or self.last is None:   # 0 表示只是鼠标动了
                texture = _P()
                _check(_call(resource, 0, [_P, _P], ctypes.byref(TEXTURE2D), ctypes.byref(texture)))
                try:
                    self.last = self._read(texture)
                finally:
                    _release(texture)
        finally:
            _release(resource)
            _call(self.output, 14, [])
        return self.last

    def _read(self, texture):
        _, _, width, height = self.area
        _call(self.context, 47, [_P, _P], self.staging, texture, result=None)
        mapped = _Mapped()
        _check(_call(self.context, 14, [_P, wintypes.UINT, ctypes.c_int, wintypes.UINT, _P],
                     self.staging, 0, 1, 0, ctypes.byref(mapped)))
        try:
            raw = ctypes.string_at(mapped.data, mapped.row * height)
        finally:
            _call(self.context, 15, [_P, wintypes.UINT], self.staging, 0, result=None)
        return Image.frombuffer("RGB", (width, height), raw, "raw", "BGRX", mapped.row, 1)

    def close(self):
        for item in reversed(self.items):
            _release(item)
        self.items, self.output, self.last = [], None, None
