"""切换流程和设置，不含界面，方便测试。"""
import json
import re
import time
from pathlib import Path

BOX_SIDES = "ABCDEF"   # 一块盒子三台，拼两块六台； 盒子上有接口的电脑；没有盒子时所有电脑都只切显示器
HEIGHTS = (0, 2160, 1440, 1080, 720)
CONFIG_PATH = Path.home() / ".shibaflip.json"


def side_id(index):
    """第几台电脑的代号：A B … Z AA AB …，数量不限。"""
    text = ""
    index += 1
    while index:
        index, rest = divmod(index - 1, 26)
        text = chr(65 + rest) + text
    return text


def is_side(text):
    return isinstance(text, str) and re.fullmatch(r"[A-Z]{1,4}", text) is not None


def clean_place(data):
    """悬浮条的位置 [横向比例, 纵向比例, 改动时间]；不合格时返回 None。"""
    try:
        x, y, changed = (float(v) for v in data)
    except (TypeError, ValueError):
        return None
    return [x, y, changed] if 0 <= x <= 1 and 0 <= y <= 1 and 0 <= changed < 1e11 else None


class Settings:
    def __init__(self, path=CONFIG_PATH):
        self.path = Path(path)
        self.this_pc = "A"
        self.count = 3
        self.names = {}
        self.lan_code = ""  # 空 = 关闭局域网联动
        self.inputs = {}    # {显示器 key: {"A": 17, "B": 15}}
        self.toolbar = {"show": True, "x": None, "y": None}  # 悬浮条在本机的坐标
        self.remote = False       # 允许别的电脑看到并操作本机
        self.view = {"height": 0, "full": True}   # 远程画面：高度上限（0 = 自动）、是否全屏
        self.place = None   # 各台电脑共用的悬浮条位置，见 clean_place
        try:
            data = json.loads(self.path.read_text("utf-8"))
            self.count = max(2, int(data.get("count", 3)))
            self.lan_code = str(data.get("lan_code", ""))
            self.names = {k: str(v) for k, v in data.get("names", {}).items() if is_side(k)}
            self.inputs = {key: {side: int(v) for side, v in value.items() if is_side(side)}
                           for key, value in data.get("inputs", {}).items()}
            bar = data.get("toolbar", {})
            self.toolbar = {"show": bool(bar.get("show", True)),
                            **{k: bar[k] if isinstance(bar.get(k), int) else None for k in "xy"}}
            self.place = clean_place(data.get("place"))
            self.remote = data.get("remote") is True
            view = data.get("view", {})
            self.view = {"height": view.get("height") if view.get("height") in HEIGHTS else 0,
                         "full": view.get("full") is not False}
            if data.get("this_pc") in self.sides:
                self.this_pc = data["this_pc"]
        except FileNotFoundError:
            pass
        except (ValueError, AttributeError, TypeError):
            # 设置文件损坏：留一份备份，用默认值启动
            self.path.replace(self.path.with_suffix(".broken.json"))
            self.count, self.names, self.lan_code, self.inputs = 3, {}, "", {}

    def save(self):
        temporary = self.path.with_suffix(".tmp")
        temporary.write_text(json.dumps(
            {"this_pc": self.this_pc, "count": self.count, "names": self.names,
             "lan_code": self.lan_code, "inputs": self.inputs, "toolbar": self.toolbar,
             "place": self.place, "remote": self.remote, "view": self.view},
            ensure_ascii=False, indent=2), "utf-8")
        temporary.replace(self.path)

    @property
    def sides(self):
        return [side_id(i) for i in range(self.count)]

    def move_place(self, x, y):
        """本机拖动了悬浮条。时间只增不减，电脑时钟有误差时也以最后一次拖动为准。"""
        last = self.place[2] if self.place else 0
        self.place = [x, y, max(time.time(), last + 0.001)]

    def accept_place(self, data):
        """别的电脑送来的位置，比自己的新才采用。"""
        place = clean_place(data)
        if place and (not self.place or place[2] > self.place[2]):
            self.place = place
            return True
        return False

    def name(self, side):
        return self.names.get(side) or f"电脑 {side}"

    def targets(self, side):
        return {key: value[side] for key, value in self.inputs.items() if side in value}


class Switcher:
    """先切显示器，再切键鼠。顺序不能反：键鼠一走，这台电脑就联系不上盒子了。"""

    def __init__(self, settings, monitors, device=None):
        self.settings, self.monitors, self.device = settings, monitors, device
        self.lan = None
        self.power = {side: True for side in BOX_SIDES}

    def flip(self, target, relay=True):
        """返回给用户看的一句话。relay=False 表示这是局域网传来的，不再转发。"""
        name = self.settings.name(target)
        connected = bool(self.device and self.device.connected)
        has_box = connected and target in self.power
        if has_box and not self.power[target]:
            return f"{name} 没有通电或没接线，已取消切换"
        targets = self.settings.targets(target)
        # 先通知别人：键鼠或画面切走后，这台电脑可能马上休眠
        helpers = self.lan.peer_count if self.lan and relay else 0
        if self.lan and relay:
            self.lan.flip(target)
        if not targets and not has_box:
            if helpers:
                return f"已通知局域网里的 {helpers} 台电脑切到 {name}"
            if self.lan and relay:
                return "已在局域网发出切换通知，但还没有发现其他电脑"
            return "请先在设置里选择显示器接口"
        failed = self.monitors.apply(targets) if targets else []
        if has_box:
            self.device.switch(target)
        if failed:
            return "这些显示器没有切换成功：" + "、".join(failed)
        if not has_box and helpers:
            return f"显示器已切到 {name}，并通知了 {helpers} 台电脑"
        if connected and not has_box:
            return f"显示器已切到 {name}（它没接在盒子上，键鼠不变）"
        if not has_box:
            return f"显示器已切到 {name}（键鼠不变）"
        if not targets:
            return f"键鼠已切到 {name}（还没设置显示器接口）"
        return f"已切到 {name}"
