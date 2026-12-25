"""ShibaFlip 外壳：模块、端盖和遥控器的可 3D 打印零件 + 网页预览。

运行： python case/case.py      （需要 numpy 和 shapely）
尺寸单位是毫米。板子和接口的位置来自 hardware/layout.py。
"""
import base64
import json
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from shapely.geometry import box

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "hardware"))
import layout as L
import remote
from case_shapes import Space, both, check_overlap, cut, inspect, mesh, union, write_stl

OUT = HERE / "output"
HEIGHT, WALL, FLOOR = 26.0, 2.4, 2.4
TOP_R, BOTTOM_R = 7.0, 1.5
PLATE_GAP = 0.25       # 底板和机身之间的间隙
LED_SKIN = 0.8         # 指示灯处的壁厚：灯灭时看不见，亮时透光
BUTTON_R, GAP = 15.0, 0.4
CORNER = 12.0
PILOT = 2.1            # M2.5 自攻螺丝底孔


def outline(m, stretch=0):
    """俯视轮廓：外侧是圆角，拼接的一侧是直角。stretch 把拼接侧继续向外延长。"""
    left, right = -m.half_w, m.half_w
    left -= 60 if -1 in m.flat else 0
    right += 60 if 1 in m.flat else 0
    shape = box(left + CORNER, -m.half_d + CORNER, right - CORNER, m.half_d - CORNER).buffer(CORNER, quad_segs=48)
    if stretch:
        return shape
    return shape.intersection(box(-m.half_w, -m.half_d, m.half_w, m.half_d))


def make_space(step, m):
    return Space(step, outline(m), (m.half_w, m.half_d, HEIGHT), m, outline(m, stretch=1))


def openings(s):
    m, rear = s.m, s.m.half_d
    holes = [s.port(x, L.USB_C_CENTER_Z, 13, 7.4, 3, 34, rear + 3) for x in m.usb_c.values()]
    holes += [s.port(x, L.USB_A_CENTER_Z, 15.6, 8.2, 1.5, 34, rear + 3) for x in m.usb_a.values()]
    for side in m.flat:  # 拼接口的小窗：排针从这里穿过去
        low, high = sorted((side * (m.half_w - 6), side * (m.half_w + 3)))
        holes.append(s.port_left(L.LINK_Y, L.LINK_Z, L.LINK_SIZE[0] + 1.0, L.LINK_SIZE[1] + 1.0, 1.0, low, high))
    return holes


def magnets(s):
    """侧壁内侧的磁铁座：从里面放入 6x2 圆磁铁，外面看不到。返回（实体，孔）。"""
    solid, holes = [], []
    for side in s.m.flat:
        for y in L.MAGNETS_Y:
            low, high = sorted((side * (s.m.half_w - 4.2), side * (s.m.half_w - 1.0)))
            solid.append(s.pin(y, L.MAGNET_Z, 4.7, low, high))
            low, high = sorted((side * (s.m.half_w - 6), side * (s.m.half_w - 0.8)))
            holes.append(s.pin(y, L.MAGNET_Z, 3.1, low, high))
    return solid, holes


def make_base(s):
    """底板：嵌在机身里面，从侧面看不到分缝。"""
    solid = [both(s.d + WALL + PLATE_GAP, s.slab(0, FLOOR), r=0.3)]
    holes = []
    for x, y in s.m.screws:
        solid.append(s.rod(x, y, 3.7, 1, L.BOARD_BOTTOM_Z))
        holes += [s.rod(x, y, L.SCREW_HOLE / 2, -2, 10), s.rod(x, y, 2.8, -2, 2.5)]
    if s.m.button:  # 按钮下方的支撑柱，防止按压时板子弯曲
        for x in (-9, 9):
            solid.append(s.rod(s.m.button[0] + x, s.m.button[1], 2, 1, L.BOARD_BOTTOM_Z - 0.1))
    foot = s.m.half_w - 16
    for x, y in ((-foot * 0.62, -31), (foot * 0.62, -31), (-foot, 25), (foot, 25)):  # 8mm 防滑脚垫
        holes.append(s.rod(x, y, 4.2, -2, 0.8))
    for count, center in enumerate(s.m.usb_c.values(), 1):  # 底面的点数：一到三个点 = 电脑 1 到 3
        holes += [s.rod(center + (i - (count - 1) / 2) * 2.6, 34, 0.7, -2, 0.7) for i in range(count)]
    return cut(union(*solid), *holes)


def make_top(s):
    """机身：顶面和四周是一整块，没有分缝。"""
    outside = s.puck(0, 0, HEIGHT, TOP_R, BOTTOM_R)
    inside = s.puck(WALL, -20, HEIGHT - WALL, TOP_R - WALL, 0.1)
    seats, holes = magnets(s)
    solid = [cut(outside, inside), *seats]
    holes += openings(s)
    ceiling = HEIGHT - WALL + 0.8
    for x, y in s.m.screws:
        solid.append(s.rod(x, y, 3.5, L.BOARD_TOP_Z + 0.1, ceiling))
        holes.append(s.rod(x, y, PILOT / 2, 0, 17.5))
    for x, y in s.m.leds.values():  # 遮光筒，三个灯互不串光；顶上只留一层薄壁
        solid.append(s.rod(x, y, 3.4, L.BOARD_TOP_Z + 1.5, ceiling))
        holes.append(s.rod(x, y, 1.8, 0, HEIGHT - LED_SKIN))
    if s.m.button:
        bx, by = s.m.button
        solid.append(cut(s.rod(bx, by, BUTTON_R + 3.6, 19.5, ceiling), s.rod(bx, by, BUTTON_R + 2.1, 0, HEIGHT - WALL)))
        holes.append(s.rod(bx, by, BUTTON_R, HEIGHT - WALL - 1, 30))
    # 按钮和接口的边缘只倒 0.3mm，线条更利落
    return both(union(*solid), *[-hole for hole in holes], outside, r=0.3)


def make_button(s):
    bx, by = s.m.button
    r = BUTTON_R - GAP
    cap = s.rod(bx, by, r, 20.5, HEIGHT, 0.4)
    flange = s.rod(bx, by, BUTTON_R + 1.6, 21.0, HEIGHT - WALL - 0.3)
    stem = s.rod(bx, by, 3.0, L.BOARD_TOP_Z + L.BUTTON_SWITCH_HEIGHT + 0.1, 22)
    return union(cap, flange, stem)


def make_cap(s):
    """端盖：实心的圆角收尾，平面朝下打印。前后对称，转半圈就能装到另一头。"""
    body = s.puck(0, 0, HEIGHT, TOP_R, BOTTOM_R)
    edge = -s.m.half_w
    return both(body, *[-s.pin(y, L.MAGNET_Z, 3.1, edge - 2, edge + 2.1) for y in L.MAGNETS_Y], r=0.2)


def check_fit(s, parts):
    top = L.BOARD_TOP_Z
    m, rear = s.m, s.m.board_y[1]

    def block(x, y, w, d, z0, z1):
        return both(np.abs(s.x - x) - w / 2, np.abs(s.y - y) - d / 2, s.slab(z0, z1))

    cx, cy = sum(m.board_x) / 2, sum(m.board_y) / 2
    board = block(cx, cy, np.ptp(m.board_x), np.ptp(m.board_y), L.BOARD_BOTTOM_Z, top)
    corner = L.BOARD_RADIUS
    qx = np.abs(s.x - cx) - np.ptp(m.board_x) / 2 + corner
    qy = np.abs(s.y - cy) - np.ptp(m.board_y) / 2 + corner
    board = both(board, np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) - corner)
    board = cut(board, *[s.rod(x, y, L.SCREW_HOLE / 2, 0, 20) for x, y in s.m.screws])
    items = {"电路板": board}
    if m.button:
        items["Pico"] = block(*m.pico, *L.PICO_SIZE, top, top + 4.5)
        items["按钮开关"] = block(*m.button, 6, 6, top, top + L.BUTTON_SWITCH_HEIGHT)
    front = m.half_w - L.LINK_RECESS
    for ref, side in m.links.items():   # 排母，以及穿过小窗的排针
        items[ref] = block(side * (front - L.SOCKET_BODY / 2), L.LINK_Y, L.SOCKET_BODY, L.LINK_SIZE[0], top, top + L.LINK_SIZE[1])
        items[f"{ref} 排针"] = block(side * (front + 3), L.LINK_Y, 5.8, 10.2, L.LINK_Z - 2.54, L.LINK_Z + 2.54)
    items |= {ref: block(x, rear - 3.65, 9, 7.3, top, top + 3.3) for ref, x in m.usb_c.items()}
    items |= {ref: block(x, rear - 7, 14.6, 14, top, top + 7.1) for ref, x in m.usb_a.items()}
    # 插头：确认线能插进来
    items |= {f"{ref} 插头": s.port(x, L.USB_C_CENTER_Z, 12.4, 6.6, 2.5, rear, rear + 10)
              for ref, x in m.usb_c.items()}
    items |= {f"{ref} 插头": block(x, rear + 5, 12.2, 10, L.USB_A_CENTER_Z - 2.3, L.USB_A_CENTER_Z + 2.3)
              for ref, x in m.usb_a.items()}
    check_overlap(m.name, s, parts, items)


def for_printing(name, vertices, triangles):
    """转成适合打印的朝向，并放到平台上。"""
    v = vertices.copy()
    if name == "cap":  # 平直的一面朝下
        v = np.stack([-v[:, 2], v[:, 1], v[:, 0]], axis=1)
    if name in ("top", "button"):  # 翻过来，平整的顶面朝下
        v[:, 1:] *= -1
    v -= [v[:, 0].mean(), v[:, 1].mean(), v[:, 2].min()]
    return v, triangles


def check_link():
    """两块贴紧时，排针左右滑动到哪里都要插得够深，又不能顶到底。"""
    gap, plastic = 2 * L.LINK_RECESS, 2.54
    pin = (L.LINK_PIN_LENGTH - plastic) / 2
    shallow, deep = pin - (gap - plastic), pin
    assert shallow >= 4.0 and deep <= 8.0, f"排针插入 {shallow:.1f}-{deep:.1f} mm 不合适"
    assert L.MAGNETS_Y[0] == -L.MAGNETS_Y[1], "磁铁要前后对称，端盖才能两头通用"
    print(f"拼接检查通过：排针插入 {shallow:.1f}-{deep:.1f} mm")


def write_preview(meshes):
    def pack(array, kind):
        return base64.b64encode(np.asarray(array, dtype=kind).tobytes()).decode()

    data = [{"part": part, "x": x, "order": order, "p": pack(np.round(v * 100), "<i2"),
             "n": pack(np.round(n * 127), "i1"), "i": pack(t, "<u4")} for part, order, x, (v, t, n) in meshes]
    page = (HERE / "preview.template.html").read_text("utf-8")
    (OUT / "外壳预览.html").write_text(page.replace("__MESHES__", json.dumps(data)), "utf-8")


MAKERS = {"base": make_base, "top": make_top, "button": make_button}
NAMES = {"base": "底板", "top": "机身", "button": "按钮", "cap": "整体"}


def export(name, s, fields, pieces={}):
    for part, field in fields.items():
        vertices, triangles, _ = mesh(field, s)
        file = f"{name}-{NAMES[part]}.stl"
        inspect(file, vertices, triangles, pieces.get(part, 1))
        write_stl(OUT / file, *for_printing(part, vertices, triangles))


def build_module():
    fine, rough = make_space(0.4, L.MODULE), make_space(0.6, L.MODULE)
    fields = {part: maker(fine) for part, maker in MAKERS.items()}
    check_fit(fine, fields)
    export(L.MODULE.name, fine, fields)
    meshes = {part: mesh(maker(rough), rough) for part, maker in MAKERS.items()}
    return [(part, i, 2 * L.MODULE.half_w * i, data) for i in (0, 1) for part, data in meshes.items()]


def build_cap():
    fine, rough = make_space(0.3, L.CAP), make_space(0.6, L.CAP)
    export(L.CAP.name, fine, {"cap": make_cap(fine)})
    vertices, triangles, normals = mesh(make_cap(rough), rough)
    x, turn = L.MODULE.half_w + L.CAP.half_w, [-1, -1, 1]
    return [("cap", -1, -x, (vertices * turn, triangles, normals * turn)),
            ("cap", 2, 2 * L.MODULE.half_w + x, (vertices, triangles, normals))]


def build_remote():
    m = remote.MODULE
    fine = m.space(0.25)
    fields = {part: maker(fine) for part, maker in m.makers.items()}
    check_overlap(m.name, fine, fields, m.contents(fine))
    export(m.name, fine, fields, {"button": len(remote.BUTTONS_X)})
    rough, result = m.space(0.5), []
    for part, maker in m.makers.items():
        vertices, triangles, normals = mesh(maker(rough), rough)
        result.append((part, 0, 0, (vertices + [L.MODULE.half_w, -72, 0], triangles, normals)))
    return result


def main():
    OUT.mkdir(exist_ok=True)
    check_link()
    with ProcessPoolExecutor(3) as pool:  # 各个模块同时生成
        jobs = [pool.submit(build) for build in (build_module, build_cap, build_remote)]
        write_preview([item for job in jobs for item in job.result()])


if __name__ == "__main__":
    main()
