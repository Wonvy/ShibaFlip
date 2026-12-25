"""ShibaFlip 电路：唯一的数据来源。运行后先检查接线，再生成 output 里的文件。

运行： python hardware/circuit.py      
"""
import csv
import sys
from collections import defaultdict
from html import escape
from pathlib import Path

import layout as L

OUT = Path(__file__).parent / "output"
NC = None  # 故意不接


def usb_c(vbus, dp, dm, cc1, cc2):
    return {"VBUS": vbus, "GND": "GND", "SHIELD": "GND", "CC1": cc1, "CC2": cc2,
            "DP1": dp, "DP2": dp, "DN1": dm, "DN2": dm, "SBU1": NC, "SBU2": NC}


def mux(use, select, common, low, high, swap=False):
    """FSUSB42：SEL 低电平接 low，高电平接 high。

    swap：三组 D+ 和 D- 同时对调。开关本身不分正负，这样电路板上的线不用交叉。
    """
    p, n = ("DM", "DP") if swap else ("DP", "DM")
    return ("FSUSB42MUX", "MSOP-10", use, {
        "1 VCC": "3V3", "2 SEL": select, "3 D+": f"{common}_{p}", "4 D-": f"{common}_{n}", "5 GND": "GND",
        "6 HSD1-": f"{low}_{n}", "7 HSD1+": f"{low}_{p}", "8 HSD2-": f"{high}_{n}", "9 HSD2+": f"{high}_{p}",
        "10 /OE": "MUX_OE_N"})


def usb_a(dp, dm):
    return {"1 VBUS": "VOUT", "2 D-": dm, "3 D+": dp, "4 GND": "GND", "SHIELD": "GND"}


def esd(dp, dm, vbus):
    # 1/6 是同一条线，3/4 是同一条线：信号从芯片下方直接穿过
    return {"1 IO1": dm, "2 GND": "GND", "3 IO2": dp, "4 IO2": dp, "5 VBUS": vbus, "6 IO1": dm}


def link(use, right):
    """拼接口。两个排母面对面，引脚编号方向相反，所以左右两侧分别列出。

    从下往上四排（上层针, 下层针）：USB、地、串口、5V。带电的都是母座，不会外露。
    """
    n = "LR" if right else "LL"
    upper_talks = ("RIGHT_TX", "RIGHT_RX") if right else ("LEFT_RX", "LEFT_TX")
    rows = [(f"{n}_DM", f"{n}_DP"), ("GND", "GND"), upper_talks, ("5V", "5V")]
    pins = [net for row in (rows if right else rows[::-1]) for net in row]
    return ("2x4 弯脚排母 2.54mm", "弯脚插件，塑料壳深 8.5mm", use, {str(i): net for i, net in enumerate(pins, 1)})


def two(a, b):
    return {"1": a, "2": b}


def diode(anode, cathode):
    return {"A": anode, "K": cathode}


# 位号: (型号, 封装, 用途, {引脚: 网络})
# 信号走向：电脑 -> U1/U2（三选一）-> U3 -> U4 -> 集线器 -> 键盘、鼠标、主控
#   U3 决定把选中的电脑交给自己的集线器，还是交给左边的模块；
#   U4 决定集线器用自己的电脑，还是用右边模块送来的电脑。
MODULE = {
    **{f"J{i}": ("USB-C 母座 16P", "HRO TYPE-C-31-M-12", f"接电脑 {i}",
                 usb_c(f"VBUS_{s}", f"{s}_DP", f"{s}_DM", f"{s}_CC1", f"{s}_CC2")) for i, s in enumerate("ABC", 1)},
    "J4": ("USB-A 母座 2.0", "卧式插件，尺寸同 Molex 67643", "接键盘", usb_a("K_DP", "K_DM")),
    "J5": ("USB-A 母座 2.0", "卧式插件，尺寸同 Molex 67643", "接鼠标", usb_a("M_DP", "M_DM")),
    "J6": link("左侧拼接口", False),
    "J7": link("右侧拼接口", True),
    "U1": mux("选电脑 1 或 2", "SEL0", "AB", "B", "A"),
    "U2": mux("选前两台或电脑 3", "SEL1", "PC", "C", "AB"),
    "U3": mux("交给左边模块或自己", "SEL_OUT", "PC", "LL", "LOC", swap=True),
    "U4": mux("用自己的或右边模块的电脑", "SEL_IN", "UP", "LOC", "LR"),
    "U5": ("CH334R", "QSOP-16", "USB 集线器", {
        "1 DM4": NC, "2 DP4": NC, "3 DM3": "PICO_DM", "4 DP3": "PICO_DP",
        "5 DM2": "M_DM", "6 DP2": "M_DP", "7 DM1": "K_DM", "8 DP1": "K_DP",
        "9 RESET#": "HUB_RESET", "10 DMU": "UP_DM", "11 DPU": "UP_DP", "12 V5": "5V",
        "13 VDD33": "HUB_3V3", "14 GND": "GND", "15 XO": "XO", "16 XI": "XI"}),
    "U6": ("树莓派 Pico W（带蓝牙）", "模块，贴在板上", "主控", {
        "1 GP0": "RIGHT_TX_R", "2 GP1": "RIGHT_RX", "4 GP2": "SEL0", "5 GP3": "MUX_OE_N", "6 GP4": "HUB_RST_N",
        "7 GP5": "BUTTON", "9 GP6": "LED_A", "10 GP7": "LED_B", "11 GP8": "LEFT_TX_R", "12 GP9": "LEFT_RX",
        "14 GP10": "SEL1", "15 GP11": "SEL_OUT", "16 GP12": "LED_C", "17 GP13": "SEL_IN",
        "24 GP18": "SENSE_A", "25 GP19": "SENSE_B", "26 GP20": "SENSE_C",
        "36 3V3": "3V3", "38 GND": "GND", "39 VSYS": "5V", "40 VBUS": NC,
        "TP1 GND": "GND", "TP2 USB_DM": "PICO_DM", "TP3 USB_DP": "PICO_DP"}),
    **{f"U{6 + i}": ("USBLC6-2SC6", "SOT-23-6", f"电脑 {i} 口防静电", esd(f"{s}_DP", f"{s}_DM", f"VBUS_{s}"))
       for i, s in enumerate("ABC", 1)},
    "U10": ("USBLC6-2SC6", "SOT-23-6", "键盘口防静电", esd("K_DP", "K_DM", "VOUT")),
    "U11": ("USBLC6-2SC6", "SOT-23-6", "鼠标口防静电", esd("M_DP", "M_DM", "VOUT")),
    "Y1": ("12MHz 晶振", "3225 四脚", "集线器时钟", {"1": "XI", "2 GND": "GND", "3": "XO", "4 GND": "GND"}),
    **{f"D{i}": ("SS34 肖特基", "SMA", "防止 5V 倒灌进电脑", diode(f"VBUS_{s}", "5V")) for i, s in enumerate("ABC", 1)},
    "D4": ("1N5819WS 肖特基", "SOD-323", "主控复位集线器", diode("HUB_RESET", "HUB_RST_N")),
    "F1": ("自恢复保险丝 0.75A", "1206", "键鼠口过流保护", two("5V", "VOUT")),
    "SW1": ("轻触开关 6x6，总高 9.5mm", "插件四脚", "顶部大按钮", {"1/2": "BUTTON", "3/4": "GND"}),
    **{f"LED{i}": ("LED 白色", "0805", "指示灯", diode(f"LED_{s}_R", "GND")) for i, s in enumerate("ABC", 1)},
    **{f"R{i}": ("1k 1%", "0603", "LED 限流", two(f"LED_{s}", f"LED_{s}_R")) for i, s in enumerate("ABC", 1)},
    **{f"R{10 + 2 * i + j}": ("5.1k 1%", "0603", "USB-C 识别", two(f"{s}_CC{j + 1}", "GND"))
       for i, s in enumerate("ABC") for j in (0, 1)},
    **{f"R{20 + 2 * i}": ("10k 1%", "0603", "供电检测分压", two(f"VBUS_{s}", f"SENSE_{s}")) for i, s in enumerate("ABC")},
    **{f"R{21 + 2 * i}": ("15k 1%", "0603", "供电检测分压", two(f"SENSE_{s}", "GND")) for i, s in enumerate("ABC")},
    "R30": ("10k 1%", "0603", "上电时保持断开", two("3V3", "MUX_OE_N")),
    **{f"R{31 + i}": ("10k 1%", "0603", "上电时电平确定", two(net, "GND"))
       for i, net in enumerate(("SEL0", "SEL1", "SEL_OUT", "SEL_IN"))},
    "R35": ("1k 1%", "0603", "串口保护", two("LEFT_TX_R", "LEFT_TX")),
    "R36": ("1k 1%", "0603", "串口保护", two("RIGHT_TX_R", "RIGHT_TX")),
    "R37": ("10k 1%", "0603", "没拼接时保持安静", two("3V3", "LEFT_RX")),
    "R38": ("10k 1%", "0603", "没拼接时保持安静", two("3V3", "RIGHT_RX")),
    "C1": ("1uF 16V", "0603", "集线器 V5", two("5V", "GND")),
    "C2": ("0.1uF 16V", "0603", "集线器 VDD33", two("HUB_3V3", "GND")),
    "C3": ("10uF 16V", "0805", "集线器 VDD33", two("HUB_3V3", "GND")),
    **{f"C{i}": ("0.1uF 16V", "0603", "开关芯片电源", two("3V3", "GND")) for i in (4, 5, 6, 7)},
    "C8": ("10uF 16V", "0805", "5V 总线", two("5V", "GND")),
    "C9": ("100uF 10V", "6.3x5.4 贴片电解", "键鼠口储能", {"+": "VOUT", "-": "GND"}),
}

# 遥控器：不需要电路板，几根线直接焊在成品小板上。
REMOTE = {
    "U21": ("Seeed XIAO ESP32C3", "成品模块", "蓝牙主控，自带充电和 USB-C", {
        "D1 GPIO3": "BUTTON_A", "D2 GPIO4": "BUTTON_B", "D3 GPIO5": "BUTTON_C", "D0 GPIO2": "BUTTON_D",
        "D4 GPIO6": "BUTTON_E", "D5 GPIO7": "BUTTON_F",
        "GND": "GND", "BAT+": "BAT", "BAT-": "GND"}),
    **{f"SW2{i}": ("轻触开关 6x6，总高 5mm", "插件四脚", f"切到电脑 {s}", {"1/2": f"BUTTON_{s}", "3/4": "GND"})
       for i, s in enumerate("ABCDEF", 1)},
    "BT21": ("3.7V 锂电池 602040 500mAh", "必须带保护板", "供电", {"+": "BAT", "-": "GND"}),
}

EXTRA = {  # 不在电路里、但要一起买的东西
    "模块": [("M2.5x12 自攻螺丝", 4, "固定外壳"), ("圆磁铁 6x2mm", 4, "模块吸合（注意极性）"),
           (f"2x4 双头排针 2.54mm，总长 {L.LINK_PIN_LENGTH:.0f}mm", 1, "拼接两块时插在中间；两块共用一条")],
    "遥控器": [("圆磁铁 6x2mm", 3, "吸在键盘前沿"), ("带背胶薄铁片 125x8x0.5mm", 1, "贴在键盘前沿")],
}

BOARDS = [
    ("模块", L.MODULE, MODULE, [
        ("1  接电脑（USB-C）", ["J1", "J2", "J3", "U7", "U8", "U9", *(f"R{i}" for i in range(10, 16))]),
        ("2  供电与检测", ["D1", "D2", "D3", "C8", *(f"R{i}" for i in range(20, 26))]),
        ("3  USB 切换", ["U1", "U2", "U3", "U4", *(f"R{i}" for i in range(30, 35)), "C4", "C5", "C6", "C7"]),
        ("4  集线器", ["U5", "Y1", "D4", "C1", "C2", "C3"]),
        ("5  主控、按钮、指示灯", ["U6", "SW1", "R1", "R2", "R3", "LED1", "LED2", "LED3"]),
        ("6  键盘、鼠标口", ["J4", "J5", "U10", "U11", "F1", "C9"]),
        ("7  拼接口", ["J6", "J7", "R35", "R36", "R37", "R38"])]),
    ("遥控器", None, REMOTE, [("全部接线", ["U21", *(f"SW2{i}" for i in range(1, 7)), "BT21"])]),
]


def nets(parts):
    result = defaultdict(list)
    for ref, (_v, _f, _u, pins) in parts.items():
        for pin, net in pins.items():
            if net:
                result[net].append((ref, pin))
    return result


def check_board(parts):
    problems = []
    for net, pins in nets(parts).items():
        if len({ref for ref, _ in pins}) < 2:
            problems.append(f"网络 {net} 只连到一个元件：{pins}")
    pin_count = {"FSUSB42MUX": 10, "CH334R": 16, "USBLC6-2SC6": 6}
    for ref, (value, _f, _u, pins) in parts.items():
        if value in pin_count:
            numbers = sorted(int(pin.split()[0]) for pin in pins)
            if numbers != list(range(1, pin_count[value] + 1)):
                problems.append(f"{ref} 引脚不完整：{numbers}")
        if value in ("USBLC6-2SC6", "FSUSB42MUX"):   # 不分正负；整条通路的正负由 trace() 检查
            continue
        # D+ 和 D- 不能接反：带 + 的引脚必须接 _DP 网络
        for pin, net in pins.items():
            name = pin.split()[-1]
            plus = name in ("D+", "HSD1+", "HSD2+", "USB_DP") or name.startswith("DP")
            minus = name in ("D-", "HSD1-", "HSD2-", "USB_DM") or name.startswith(("DM", "DN"))
            if net and ((plus and not net.endswith("_DP")) or (minus and not net.endswith("_DM"))):
                problems.append(f"{ref} {pin} 接到了 {net}，正负可能接反")
    return problems


def firmware_pins(file):
    """读出固件里 PIN_XXX = 数字 的定义。"""
    pins = {}
    for line in (Path(__file__).parent.parent / "firmware" / file).read_text("utf-8").splitlines():
        if line.startswith("PIN_"):
            left, right = line.split("=")
            pins.update(zip([s.strip() for s in left.split(",")], [int(v) for v in right.split(",")]))
    return pins


def reach(joined, active):
    """按固件给出的电平，从左边模块的集线器一路找，看最后通到哪台电脑。"""
    sys.path.insert(0, str(Path(__file__).parent.parent / "firmware"))
    from main import OWN, SIDES, select_bits
    index = SIDES.index(active)
    bits = {0: select_bits(index if index < OWN else None)}
    if joined and index >= OWN:
        bits[1] = select_bits(index - OWN, True)
    wires = defaultdict(set)
    for module, levels in bits.items():
        level = dict(zip(("SEL0", "SEL1", "SEL_OUT", "SEL_IN"), levels))
        for value, _f, _u, pins in MODULE.values():
            if value == "FSUSB42MUX":
                channel = level[pins["2 SEL"]] + 1
                for common, sign in (("3 D+", "+"), ("4 D-", "-")):
                    a = (module, pins[common])
                    b = (module, next(net for pin, net in pins.items() if pin.endswith(f"HSD{channel}{sign}")))
                    wires[a].add(b)
                    wires[b].add(a)
    for sign in ("DP", "DM"):                     # 两块之间的排针
        wires[0, f"LR_{sign}"].add((1, f"LL_{sign}"))
        wires[1, f"LL_{sign}"].add((0, f"LR_{sign}"))
    result = []
    for sign in ("DP", "DM"):
        seen, todo = set(), [(0, f"UP_{sign}")]
        while todo:
            node = todo.pop()
            if node not in seen:
                seen.add(node)
                todo += wires[node]
        result.append(sorted(SIDES["ABC".index(net[0]) + OWN * module] + net[1:]
                             for module, net in seen if net[:2] in ("A_", "B_", "C_")))
    return result


def check():
    problems = []
    for name, board, parts, sections in BOARDS:
        problems += [f"[{name}] {p}" for p in check_board(parts)]
        assert sorted(sum((s[1] for s in sections), [])) == sorted(parts)
        if board:
            placed = [*board.usb_a, *board.usb_c, *board.leds, *board.links]
            problems += [f"[{name}] {ref} 不在电路里" for ref in placed if ref not in parts]
    # 面对面拼上时，左边模块右侧的第 n 排，对着右边模块左侧的倒数第 n 排
    left, right = list(MODULE["J7"][3].values()), list(MODULE["J6"][3].values())
    facing = [net for row in range(3, -1, -1) for net in right[2 * row:2 * row + 2]]
    partner = {"LR_DP": "LL_DP", "LR_DM": "LL_DM", "RIGHT_TX": "LEFT_RX", "RIGHT_RX": "LEFT_TX", "GND": "GND", "5V": "5V"}
    if [partner[net] for net in left] != facing:
        problems.append("两块拼起来时，针脚对不上")
    # 固件里的引脚号必须和电路一致
    pins = firmware_pins("main.py")
    expected = {"PIN_SEL0": "SEL0", "PIN_SEL1": "SEL1", "PIN_SEL_OUT": "SEL_OUT", "PIN_SEL_IN": "SEL_IN",
                "PIN_OE_N": "MUX_OE_N", "PIN_HUB_RST_N": "HUB_RST_N", "PIN_BUTTON": "BUTTON",
                "PIN_RIGHT_TX": "RIGHT_TX_R", "PIN_RIGHT_RX": "RIGHT_RX", "PIN_LEFT_TX": "LEFT_TX_R", "PIN_LEFT_RX": "LEFT_RX"}
    for s in "ABC":
        expected |= {f"PIN_LED_{s}": f"LED_{s}", f"PIN_SENSE_{s}": f"SENSE_{s}"}
    actual = {pin.split()[1]: net for pin, net in MODULE["U6"][3].items()}
    for name, net in expected.items():
        if actual.get(f"GP{pins.get(name)}") != net:
            problems.append(f"固件 {name}=GP{pins.get(name)} 与电路 {net} 不一致")
    remote_pins = firmware_pins("remote/main.py")
    wired = {pin.split()[-1]: net for pin, net in REMOTE["U21"][3].items()}
    for s in "ABCDEF":
        if wired.get(f"GPIO{remote_pins.get(f'PIN_BUTTON_{s}')}") != f"BUTTON_{s}":
            problems.append(f"遥控器固件的按键 {s} 与电路不一致")
        if (found := reach(s in "DEF", s)) != [[f"{s}_DP"], [f"{s}_DM"]]:
            problems.append(f"固件选择电脑 {s} 时，实际接通的是 {found}")
    return problems


def write_tables(name, parts):
    groups = defaultdict(list)
    for ref, (value, footprint, use, _pins) in parts.items():
        groups[value, footprint].append((ref, use))
    with open(OUT / f"{name}-物料清单.csv", "w", newline="", encoding="utf-8-sig") as file:
        writer = csv.writer(file)
        writer.writerow(["型号", "封装", "数量", "位号", "用途"])
        for (value, footprint), items in groups.items():
            uses = list(dict.fromkeys(use for _, use in items))
            writer.writerow([value, footprint, len(items), " ".join(r for r, _ in items), "；".join(uses)])
        for value, count, use in EXTRA[name]:
            writer.writerow([value, "-", count, "-", use])
    with open(OUT / f"{name}-接线表.csv", "w", newline="", encoding="utf-8-sig") as file:
        writer = csv.writer(file)
        writer.writerow(["网络", "连接的引脚"])
        for net, pins in sorted(nets(parts).items()):
            writer.writerow([net, "，".join(f"{ref}.{pin}" for ref, pin in pins)])


def net_colour(net):
    if net is None:
        return "#8a8a8a"
    if net == "GND":
        return "#444444"
    if net.startswith("VBUS") or net in ("5V", "VOUT", "3V3", "HUB_3V3"):
        return "#b3261e"
    return "#1257a8" if net.endswith(("_DP", "_DM")) else "#2d6a2d"


def write_schematic(title, parts, sections):
    """按功能分区的原理图：同名标签就是连在一起的。"""
    width, box, label, row, body = 1500, 150, 92, 20, []
    slot = box + 2 * label + 16
    y = 90
    for heading, refs in sections:
        body.append(f'<text x="30" y="{y}" class="h">{escape(heading)}</text>')
        y += 20
        x, tallest = 30, 0
        for ref in refs:
            value, _f, use, pins = parts[ref]
            items = list(pins.items())
            half = (len(items) + 1) // 2
            height = 50 + half * row
            if x + slot > width:
                x, y, tallest = 30, y + tallest + 24, 0
            left = x + label
            body.append(f'<rect x="{left}" y="{y}" width="{box}" height="{height}" rx="8" class="b"/>')
            body.append(f'<text x="{left + box / 2}" y="{y + 17}" class="r">{escape(ref)}</text>')
            body.append(f'<text x="{left + box / 2}" y="{y + 32}" class="v">{escape(value)}</text>')
            for i, (pin, net) in enumerate(items):
                on_left = i < half
                py = y + 50 + (i if on_left else i - half) * row
                edge = left if on_left else left + box
                tip = edge - 14 if on_left else edge + 14
                colour = net_colour(net)
                body.append(f'<line x1="{edge}" y1="{py}" x2="{tip}" y2="{py}" stroke="{colour}"/>')
                body.append(f'<text x="{edge + (6 if on_left else -6)}" y="{py + 4}" class="p" '
                            f'text-anchor="{"start" if on_left else "end"}">{escape(pin)}</text>')
                body.append(f'<text x="{tip + (-4 if on_left else 4)}" y="{py + 4}" class="n" style="fill:{colour}" '
                            f'text-anchor="{"end" if on_left else "start"}">{escape(net or "不接")}</text>')
            body.append(f'<text x="{left + box / 2}" y="{y + height + 14}" class="v">{escape(use)}</text>')
            x += slot
            tallest = max(tallest, height + 16)
        y += tallest + 50
    style = ("text{font-family:'Microsoft YaHei UI',sans-serif;fill:#222}.h{font-size:18px;font-weight:700}"
             ".b{fill:#fffaf2;stroke:#b9631b;stroke-width:1.5}.r{font-size:14px;font-weight:700;text-anchor:middle}"
             ".v{font-size:11px;fill:#555;text-anchor:middle}.p{font-size:11px}.n{font-size:11px;font-weight:600}")
    (OUT / f"{title}-原理图.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {y}" width="{width}" height="{y}">'
        f'<style>{style}</style><rect width="100%" height="100%" fill="white"/>'
        f'<text x="30" y="42" style="font-size:24px;font-weight:700">ShibaFlip {title}原理图 V0.2（草案，未打样验证）</text>'
        f'<text x="30" y="62" class="p">标签名字相同的引脚，就是用导线连在一起的。红：电源　蓝：USB 数据　绿：控制信号　灰：地</text>'
        + "".join(body) + "</svg>", "utf-8")


if __name__ == "__main__":
    errors = check()
    if errors:
        raise SystemExit("接线检查没有通过：\n" + "\n".join(errors))
    OUT.mkdir(exist_ok=True)
    for name, board, parts, sections in BOARDS:
        write_tables(name, parts)
        write_schematic(name, parts, sections)
        print(f"{name}接线检查通过：{len(parts)} 个元件，{len(nets(parts))} 个网络")
