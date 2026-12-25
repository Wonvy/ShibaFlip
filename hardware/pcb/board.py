"""用 KiCad 自带的 Python 运行（由 make_pcb.py 调用）。

build：放元件，导出焊盘位置给布线程序。   finish：写入走线、铺地，保存。
"""
import json
import sys
from pathlib import Path

import pcbnew

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import layout as L
import placement

MM = 1e6
COPPER = [pcbnew.F_Cu, pcbnew.In1_Cu, pcbnew.In2_Cu, pcbnew.B_Cu]
FOOTPRINTS = {
    "USB-C 母座 16P": "Connector_USB/USB_C_Receptacle_HRO_TYPE-C-31-M-12",
    "USB-A 母座 2.0": "Connector_USB/USB_A_Molex_67643_Horizontal",
    "2x4 弯脚排母 2.54mm": "Connector_PinSocket_2.54mm/PinSocket_2x04_P2.54mm_Horizontal",
    "FSUSB42MUX": "Package_SO/MSOP-10_3x3mm_P0.5mm", "CH334R": "Package_SO/QSOP-16_3.9x4.9mm_P0.635mm",
    "树莓派 Pico W（带蓝牙）": "Module/RaspberryPi_Pico_W_SMD", "USBLC6-2SC6": "Package_TO_SOT_SMD/SOT-23-6",
    "12MHz 晶振": "Crystal/Crystal_SMD_3225-4Pin_3.2x2.5mm", "SS34 肖特基": "Diode_SMD/D_SMA",
    "1N5819WS 肖特基": "Diode_SMD/D_SOD-323", "自恢复保险丝 0.75A": "Fuse/Fuse_1206_3216Metric",
    "轻触开关 6x6，总高 9.5mm": "Button_Switch_THT/SW_PUSH_6mm_H9.5mm", "LED 白色": "LED_SMD/LED_0805_2012Metric",
}
USB_C_PADS = {"VBUS": ("A4", "A9", "B4", "B9"), "GND": ("A1", "A12", "B1", "B12"), "SHIELD": ("SH",),
              "CC1": ("A5",), "CC2": ("B5",), "DP1": ("A6",), "DP2": ("B6",), "DN1": ("A7",), "DN2": ("B7",),
              "SBU1": ("A8",), "SBU2": ("B8",)}
NAMED = {"SHIELD": "SH", "K": "1", "A": "2", "+": "1", "-": "2", "1/2": "1", "3/4": "2"}
PICO_GROUND = ("3", "8", "13", "18", "23", "28", "33", "38")


def point(x, y):
    return pcbnew.VECTOR2I(round((100 + x) * MM), round((100 - y) * MM))


def footprint_name(value, package):
    if value in FOOTPRINTS:
        return FOOTPRINTS[value]
    if "电解" in package:
        return "Capacitor_SMD/CP_Elec_6.3x5.4"
    kind = "Capacitor_SMD/C" if "F " in value else "Resistor_SMD/R"
    return f"{kind}_{package}_" + {"0603": "1608Metric", "0805": "2012Metric"}[package]


def pad_nets(value, pins):
    result = {}
    for pin, net in pins.items():
        if value.startswith("USB-C"):
            result.update(dict.fromkeys(USB_C_PADS[pin], net))
        else:
            result[NAMED.get(pin, pin.split()[0])] = net
    if "Pico" in value:
        result.update(dict.fromkeys(PICO_GROUND, "GND"))
    return result


def pico_solder_holes(footprint):
    """Pico 底部的 USB 测试点改成镀铜通孔：手工焊接时可以从板子背面灌锡。"""
    for pad in footprint.Pads():
        if pad.GetNumber() in ("TP1", "TP2", "TP3"):
            pad.SetAttribute(pcbnew.PAD_ATTRIB_PTH)
            pad.SetDrillSize(pcbnew.VECTOR2I(round(0.9 * MM), round(0.9 * MM)))
            pad.SetLayerSet(pad.PTHMask())
    for zone in footprint.Zones():      # 天线附近不能有铜；锡膏层不影响天线
        layers = zone.GetLayerSet()
        layers.RemoveLayer(pcbnew.F_Paste)
        layers.RemoveLayer(pcbnew.B_Paste)
        zone.SetLayerSet(layers)


def outline(board, m):
    (x1, x2), (y1, y2), r = m.board_x, m.board_y, L.BOARD_RADIUS
    k = r * (1 - 0.70710678)
    steps = [("L", (x1 + r, y1), (x2 - r, y1)), ("A", (x2 - r, y1), (x2 - k, y1 + k), (x2, y1 + r)),
             ("L", (x2, y1 + r), (x2, y2 - r)), ("A", (x2, y2 - r), (x2 - k, y2 - k), (x2 - r, y2)),
             ("L", (x2 - r, y2), (x1 + r, y2)), ("A", (x1 + r, y2), (x1 + k, y2 - k), (x1, y2 - r))]
    end = (x1, y1 + r)
    steps.append(("L", (x1, y2 - r), end))
    steps.append(("A", end, (x1 + k, y1 + k), (x1 + r, y1)))
    for kind, *points in steps:
        shape = pcbnew.PCB_SHAPE(board)
        if kind == "L":
            shape.SetShape(pcbnew.SHAPE_T_SEGMENT)
            shape.SetStart(point(*points[0]))
            shape.SetEnd(point(*points[1]))
        else:
            shape.SetShape(pcbnew.SHAPE_T_ARC)
            shape.SetArcGeometry(*[point(*p) for p in points])
        shape.SetLayer(pcbnew.Edge_Cuts)
        shape.SetWidth(round(0.1 * MM))
        board.Add(shape)


def screw_hole(board, x, y, number):
    footprint = pcbnew.FOOTPRINT(board)
    footprint.SetReference(f"H{number}")
    footprint.Reference().SetVisible(False)
    footprint.SetAttributes(pcbnew.FP_EXCLUDE_FROM_BOM | pcbnew.FP_EXCLUDE_FROM_POS_FILES)
    pad = pcbnew.PAD(footprint)
    size = pcbnew.VECTOR2I(round(L.SCREW_HOLE * MM), round(L.SCREW_HOLE * MM))
    pad.SetShape(pcbnew.PAD_SHAPE_CIRCLE)
    pad.SetAttribute(pcbnew.PAD_ATTRIB_NPTH)
    pad.SetSize(size)
    pad.SetDrillSize(size)
    pad.SetLayerSet(pad.UnplatedHoleMask())
    footprint.Add(pad)
    board.Add(footprint)
    footprint.SetPosition(point(x, y))


def text(board, words, x, y, size=1.5):
    item = pcbnew.PCB_TEXT(board)
    item.SetText(words)
    item.SetPosition(point(x, y))
    item.SetLayer(pcbnew.F_SilkS)
    item.SetTextSize(pcbnew.VECTOR2I(round(size * MM), round(size * MM)))
    item.SetTextThickness(round(size * 0.15 * MM))
    board.Add(item)


def build(job):
    m, places = L.MODULE, placement.module()
    board = pcbnew.CreateEmptyBoard()
    board.SetCopperLayerCount(4)
    settings = board.GetDesignSettings()
    settings.SetBoardThickness(round(L.BOARD_THICKNESS * MM))
    outline(board, m)
    names = sorted({net for _v, _p, _u, pins in job["parts"].values() for net in pins.values() if net})
    nets = {}
    for name in names:
        nets[name] = pcbnew.NETINFO_ITEM(board, name)
        board.Add(nets[name])
    if missing := set(job["parts"]) ^ set(places):
        raise SystemExit(f"位置表和电路对不上：{sorted(missing)}")
    pads, zones = [], []
    for ref, (value, package, _use, pins) in job["parts"].items():
        library, name = footprint_name(value, package).split("/")
        footprint = pcbnew.FootprintLoad(str(Path(job["library"]) / f"{library}.pretty"), name)
        footprint.SetFPID(pcbnew.LIB_ID(library, name))
        footprint.SetReference(ref)
        footprint.SetValue(value)
        if "Pico" in value:
            pico_solder_holes(footprint)
        if ref[0] in "RCLDYF" or ref.startswith("LED"):
            footprint.Reference().SetVisible(False)
        board.Add(footprint)
        x, y, angle = places[ref]
        footprint.SetPosition(point(x, y))
        footprint.SetOrientationDegrees(angle)
        wanted = pad_nets(value, pins)
        found = {pad.GetNumber() for pad in footprint.Pads()}
        if not set(wanted) <= found:
            raise SystemExit(f"{ref} 的封装里没有焊盘 {set(wanted) - found}")
        for pad in footprint.Pads():
            net = wanted.get(pad.GetNumber())
            if net:
                pad.SetNet(nets[net])
            if value.startswith("USB-C") and pad.GetNumber() == "SH":   # 工厂焊接，实心接地更牢
                pad.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_FULL)
            if not (pad.IsOnLayer(pcbnew.F_Cu) or pad.IsOnLayer(pcbnew.B_Cu) or pad.GetDrillSize().x):
                continue
            box = pad.GetBoundingBox()
            pads.append({"ref": ref, "pad": pad.GetNumber(), "net": net, "x": pad.GetPosition().x / MM - 100,
                         "y": 100 - pad.GetPosition().y / MM, "w": box.GetWidth() / MM, "h": box.GetHeight() / MM,
                         "round": pad.GetShape() == pcbnew.PAD_SHAPE_CIRCLE, "through": pad.GetDrillSize().x > 0})
        for zone in footprint.Zones():
            line = zone.Outline().Outline(0)
            zones.append({"front": zone.IsOnLayer(pcbnew.F_Cu), "back": zone.IsOnLayer(pcbnew.B_Cu), "points": [
                (line.CPoint(i).x / MM - 100, 100 - line.CPoint(i).y / MM) for i in range(line.PointCount())]})
    for i, (x, y) in enumerate(m.screws, 1):
        screw_hole(board, x, y, i)
        pads.append({"ref": f"H{i}", "pad": "", "net": None, "x": x, "y": y, "w": L.SCREW_HOLE, "h": L.SCREW_HOLE,
                     "round": True, "through": True})
    for side, x in zip("123", m.usb_c.values()):
        text(board, side, x, 22.2, 1.2)
    text(board, "ShibaFlip V0.2", 32, -20.5, 1)
    board.Save(job["board"])
    Path(job["pads"]).write_text(json.dumps({
        "board": [*m.board_x, *m.board_y], "radius": L.BOARD_RADIUS,
        "pads": pads, "keepouts": zones, "pairs": placement.PAIRS}), "utf-8")


def finish(job):
    board = pcbnew.LoadBoard(job["board"])
    routes = json.loads(Path(job["routes"]).read_text("utf-8"))
    layer = {"F": pcbnew.F_Cu, "B": pcbnew.B_Cu}
    for net, side, width, x1, y1, x2, y2 in routes["tracks"]:
        track = pcbnew.PCB_TRACK(board)
        track.SetStart(point(x1, y1))
        track.SetEnd(point(x2, y2))
        track.SetWidth(round(width * MM))
        track.SetLayer(layer[side])
        track.SetNet(board.FindNet(net))
        board.Add(track)
    for net, x, y in routes["vias"]:
        via = pcbnew.PCB_VIA(board)
        via.SetPosition(point(x, y))
        via.SetWidth(round(0.6 * MM))
        via.SetDrill(round(0.3 * MM))
        via.SetNet(board.FindNet(net))
        board.Add(via)
    box = board.GetBoardEdgesBoundingBox()
    for copper in COPPER:
        zone = pcbnew.ZONE(board)
        zone.SetLayer(copper)
        zone.SetNet(board.FindNet("GND"))
        zone.SetLocalClearance(round(0.2 * MM))
        zone.SetMinThickness(round(0.2 * MM))
        zone.SetThermalReliefGap(round(0.25 * MM))
        zone.SetThermalReliefSpokeWidth(round(0.35 * MM))
        zone.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
        zone.AddPolygon(pcbnew.VECTOR_VECTOR2I([pcbnew.VECTOR2I(x, y) for x, y in (
            (box.GetLeft(), box.GetTop()), (box.GetRight(), box.GetTop()),
            (box.GetRight(), box.GetBottom()), (box.GetLeft(), box.GetBottom()))]))
        board.Add(zone)
    pcbnew.ZONE_FILLER(board).Fill(board.Zones())
    board.Save(job["board"])


if __name__ == "__main__":
    job = json.loads(Path(sys.argv[2]).read_text("utf-8"))
    {"build": build, "finish": finish}[sys.argv[1]](job)
