"""Mac 和 Linux 串口（只用 Python 自带的 termios）。"""
import glob
import os
import plistlib
import select
import subprocess
import sys
import termios
import tty
from pathlib import Path

USB_VENDOR = 0x2E8A  # 树莓派 Pico
_mac_seen = (None, [])


def ports_in_tree(nodes, vendor=None):
    """在 Mac 的 USB 设备树里，找出属于 Pico 的串口。"""
    ports = []
    for node in nodes:
        owner = node.get("idVendor", vendor)
        if owner == USB_VENDOR and "IOCalloutDevice" in node:
            ports.append(node["IOCalloutDevice"])
        ports += ports_in_tree(node.get("IORegistryEntryChildren", []), owner)
    return list(dict.fromkeys(ports))


def find_ports():
    """只列出 Pico，不去碰其他串口设备。"""
    global _mac_seen
    if sys.platform != "darwin":
        ports = []
        for path in glob.glob("/sys/class/tty/ttyACM*"):
            try:
                vendor = (Path(path, "device").resolve().parent / "idVendor").read_text()
            except OSError:
                continue
            if int(vendor, 16) == USB_VENDOR:
                ports.append("/dev/" + os.path.basename(path))
        return ports
    present = sorted(glob.glob("/dev/cu.usbmodem*"))
    if not present:
        _mac_seen = (None, [])
    elif present != _mac_seen[0]:  # 设备有变化时才查一次，平时不占资源
        try:
            tree = subprocess.run(["/usr/sbin/ioreg", "-a", "-l", "-r", "-c", "IOUSBHostDevice"],
                                  capture_output=True, timeout=10).stdout
            _mac_seen = (present, ports_in_tree(plistlib.loads(tree)) if tree else [])
        except (OSError, subprocess.TimeoutExpired, plistlib.InvalidFileException, ValueError):
            return []
    return [p for p in _mac_seen[1] if p in present]


class SerialPort:
    def __init__(self, name):
        self.fd = os.open(name, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        try:
            tty.setraw(self.fd)
            options = termios.tcgetattr(self.fd)
            options[2] |= termios.CLOCAL | termios.CREAD
            options[4] = options[5] = termios.B115200
            termios.tcsetattr(self.fd, termios.TCSANOW, options)
        except termios.error as error:
            self.close()
            raise OSError(str(error)) from error

    def read(self):
        if not select.select([self.fd], [], [], 0.05)[0]:
            return b""
        data = os.read(self.fd, 128)
        if not data:
            raise OSError("设备已断开")
        return data

    def write(self, data):
        while data:
            if not select.select([], [self.fd], [], 0.5)[1]:
                raise OSError("串口写入超时")
            data = data[os.write(self.fd, data):]

    def close(self):
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None
