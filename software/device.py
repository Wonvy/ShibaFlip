"""与 ShibaFlip 盒子的串口通信。没有盒子时它只是安静地等着，不影响其他功能。"""
import queue
import re
import sys
import threading
import time

if sys.platform == "win32":
    from serial_windows import SerialPort, find_ports
else:
    from serial_posix import SerialPort, find_ports


class DeviceLink(threading.Thread):
    """后台保持连接，自动重连。事件通过 on_event(名称, 数据) 送出。

    事件：connected、disconnected、state(当前, {电脑: 是否有电})、
          request(目标)、switched(目标)、error(原因)
    """

    def __init__(self, on_event, ports=find_ports, open_port=SerialPort):
        super().__init__(daemon=True)
        self.on_event, self.ports, self.open_port = on_event, ports, open_port
        self.outgoing = queue.Queue()
        self.stopping = threading.Event()
        self.connected = False

    def switch(self, target):
        self.outgoing.put(f"SWITCH {target}")

    def stop(self):
        self.stopping.set()

    def run(self):
        while not self.stopping.is_set():
            for name in self.ports():
                try:
                    port = self.open_port(name)
                except OSError:
                    continue
                try:
                    self._session(port)
                except OSError:
                    pass  # 切换后设备会从这台电脑消失，属于正常情况
                finally:
                    port.close()
                    if self.connected:
                        self.connected = False
                        self.on_event("disconnected", None)
            self.stopping.wait(1)

    def _session(self, port):
        port.write(b"\nID?\n")
        started = last_status = time.monotonic()
        pending = b""
        while not self.stopping.is_set():
            pending += port.read()
            *lines, pending = pending.split(b"\n")
            for line in lines:
                self._on_line(line.decode("ascii", "ignore").strip(), port)
            now = time.monotonic()
            if not self.connected:
                if now - started > 2:
                    return  # 不是 ShibaFlip
                continue
            while not self.outgoing.empty():
                port.write((self.outgoing.get() + "\n").encode())
            if now - last_status > 2:
                last_status = now
                port.write(b"STATUS\n")

    def _on_line(self, line, port):
        if line == "SHIBAFLIP 3":
            while not self.outgoing.empty():  # 丢掉断线期间积压的旧命令
                self.outgoing.get()
            self.connected = True
            self.on_event("connected", None)
            port.write(b"STATUS\n")
        elif not self.connected:
            return
        elif match := re.fullmatch(r"STATE ([A-F])((?: [01]){3}|(?: [01]){6})", line):
            self.on_event("state", (match[1], {s: v == "1" for s, v in zip("ABCDEF", match[2].split())}))
        elif match := re.fullmatch(r"REQ ([A-F])", line):
            self.on_event("request", match[1])
        elif match := re.fullmatch(r"OK ([A-F])", line):
            self.on_event("switched", match[1])
        elif line.startswith("ERR "):
            self.on_event("error", line[4:])
