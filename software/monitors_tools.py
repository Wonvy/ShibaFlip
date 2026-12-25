"""Mac 和 Linux：借助免费的命令行工具 m1ddc、ddcutil 控制显示器。"""
import os
import re
import shutil
import subprocess

from monitors import Monitor

# 从桌面图标启动时，系统给的 PATH 里常常没有这些目录
EXTRA_PATH = "/opt/homebrew/bin:/usr/local/bin:/usr/bin"


class ToolError(Exception):
    pass


def run_tool(name, *args):
    """返回 (是否成功, 输出文字)。没有安装时抛出 ToolError。"""
    path = shutil.which(name, path=os.environ.get("PATH", "") + ":" + EXTRA_PATH)
    if not path:
        raise ToolError(f"没有找到 {name}，请先安装它")
    try:
        done = subprocess.run([path, *args], capture_output=True, text=True, errors="replace", timeout=30)
    except subprocess.TimeoutExpired:
        return False, ""
    return done.returncode == 0, done.stdout


class ToolController:
    """子类提供 _list()、_read(地址)、_inputs(地址)、_write(地址, 数值)。"""

    def __init__(self, run=run_tool):
        self.run = run
        self.known = {}  # {显示器 key: (名称, 地址)}

    def _refresh(self):
        self.known = {key: (name, address) for key, name, address in self._list()}

    def scan(self):
        self._refresh()
        monitors = []
        for key, (name, address) in self.known.items():
            current = self._read(address)
            inputs = tuple(self._inputs(address)) if current is not None else ()
            monitors.append(Monitor(key, name, current, inputs))
        return monitors

    def apply(self, targets):
        """targets: {显示器 key: 输入源数值}。返回失败的显示器名称。"""
        # 查找显示器要好几秒，所以先用上次的结果，不成功才重新找
        waiting = {k: v for k, v in targets.items() if k not in self.known or not self._write(self.known[k][1], v)}
        if not waiting:
            return []
        self._refresh()
        failed = []
        for key, value in waiting.items():
            if key not in self.known:
                failed.append("未连接的显示器")
            elif not self._write(self.known[key][1], value):
                failed.append(self.known[key][0])
        return failed


class Ddcutil(ToolController):
    """Linux。地址是 I2C 总线号，重新插拔后可能会变，所以 key 用型号和序列号。"""

    def _list(self):
        _, text = self.run("ddcutil", "detect")
        found, used = [], set()
        for block in re.split(r"(?m)^(?=\S)", text):
            bus = re.search(r"/dev/i2c-(\d+)", block)
            if not re.match(r"Display \d+", block) or not bus:
                continue  # 笔记本内屏等，会写成 Invalid display

            def field(name):
                match = re.search(rf"(?m)^\s*{name}:[ \t]*(.*)$", block)
                return match[1].strip() if match else ""

            model = field("Model") or "显示器"
            key = ":".join((field("Mfg id")[:3], model, field("Serial number"), field("Binary serial number")))
            if key in used:
                key += f"#{bus[1]}"
            used.add(key)
            found.append((key, model, bus[1]))
        return found

    def _read(self, bus):
        ok, text = self.run("ddcutil", "--bus", bus, "--terse", "getvcp", "60")
        match = re.search(r"VCP 60 \w*NC((?: x[0-9a-fA-F]{2})+)", text)
        return int(match[1].split()[-1][1:], 16) if ok and match else None

    def _inputs(self, bus):
        _, text = self.run("ddcutil", "--bus", bus, "capabilities")
        block = re.search(r"Feature: 60\b.*?(?=Feature:|\Z)", text, re.S)
        return [int(v, 16) for v in re.findall(r"(?m)^\s+([0-9a-fA-F]{2}):", block[0])] if block else []

    def _write(self, bus, value):
        # 切走以后读不回来，所以不能让它检查结果
        return self.run("ddcutil", "--bus", bus, "--noverify", "setvcp", "60", str(value))[0]


class M1ddc(ToolController):
    """Apple 芯片的 Mac。地址和 key 都是系统给显示器的 UUID。"""

    def _list(self):
        _, text = self.run("m1ddc", "display", "list")
        return [(uuid, name.strip() or "显示器", uuid)
                for name, uuid in re.findall(r"(?m)^\[\d+\] (.*) \(([0-9A-Fa-f-]{36})\)\s*$", text)]

    def _read(self, uuid):
        ok, text = self.run("m1ddc", "display", uuid, "get", "input")
        return int(text) & 0xFF if ok and text.strip().isdigit() else None

    def _inputs(self, uuid):
        return ()  # m1ddc 不提供接口列表，设置里会列出所有常见接口

    def _write(self, uuid, value):
        return self.run("m1ddc", "display", uuid, "set", "input", str(value))[0]
