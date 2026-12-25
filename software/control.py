"""本机控制口：重复打开时唤出已有窗口，也让命令行 --switch 能指挥正在运行的软件。

只监听 127.0.0.1，其他电脑连不进来。
"""
import socket
import threading

from core import is_side

PORT = 47654
REPLY = b"SHIBAFLIP OK"


def ask(command, port=PORT):
    """把命令交给正在运行的软件；没有在运行时返回 False。"""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
        client.settimeout(0.5)
        try:
            client.sendto(command.encode(), ("127.0.0.1", port))
            return client.recv(64) == REPLY
        except OSError:
            return False


class Control(threading.Thread):
    """收到命令时调用 on_event("flip", 目标) 或 on_event("show", None)。"""

    def __init__(self, on_event, port=PORT):
        super().__init__(daemon=True)
        self.on_event = on_event
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            self.socket.bind(("127.0.0.1", port))
        except OSError:
            self.socket.close()
            raise

    def run(self):
        while True:
            try:
                packet, sender = self.socket.recvfrom(64)
            except ConnectionResetError:
                continue  # Windows：上一个提问的程序已经退出
            except OSError:
                return
            command, _, target = packet.decode("ascii", "ignore").partition(" ")
            if command == "SHOW":
                self.on_event("show", None)
            elif command == "FLIP" and is_side(target):
                self.on_event("flip", target)
            else:
                continue
            try:
                self.socket.sendto(REPLY, sender)
            except OSError:
                pass

    def stop(self):
        self.socket.close()
