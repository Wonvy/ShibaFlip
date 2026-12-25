"""通过 DDC/CI 读取和切换显示器输入源。这里是公共部分，各系统的做法在另外两个文件。"""
import re
import sys
from dataclasses import dataclass

INPUT_SOURCE = 0x60  # VESA MCCS 里"输入源"的编号
INPUT_NAMES = {
    0x01: "VGA 1", 0x02: "VGA 2", 0x03: "DVI 1", 0x04: "DVI 2",
    0x0F: "DisplayPort 1", 0x10: "DisplayPort 2",
    0x11: "HDMI 1", 0x12: "HDMI 2",
    0x1B: "USB-C（常见值，非标准）",
}


def input_name(value):
    return f"{INPUT_NAMES.get(value, '其他接口')} [{value}]"


def parse_inputs(capabilities):
    """从能力字符串里取出 60(0F 11 12) 这一段。"""
    vcp = re.search(r"vcp\s*\((.*)", capabilities, re.I | re.S)
    if not vcp:
        return []
    # 只在 vcp(...) 的最外层找 60，避免误认其他功能括号里的数值
    depth, token, tokens = 0, "", vcp.group(1)
    for i, char in enumerate(tokens):
        if char == "(":
            if depth == 0 and token.upper().endswith("60") and len(token) % 2 == 0:
                body = tokens[i + 1:].split(")", 1)[0]
                return [int(v, 16) for v in re.findall(r"[0-9A-Fa-f]{2}", body)]
            depth += 1
            token = ""
        elif char == ")":
            if depth == 0:
                break
            depth -= 1
            token = ""
        elif depth == 0:
            token = "" if char.isspace() else token + char
    return []


@dataclass
class Monitor:
    key: str
    name: str
    current: int | None = None
    inputs: tuple = ()

    @property
    def supported(self):
        return self.current is not None


def make_controller():
    """按当前系统选择控制方式。三种都有 scan() 和 apply(targets)。"""
    if sys.platform == "win32":
        from monitors_windows import MonitorController
        return MonitorController()
    from monitors_tools import Ddcutil, M1ddc
    return M1ddc() if sys.platform == "darwin" else Ddcutil()
