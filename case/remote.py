"""无线遥控器外壳：一条圆润的小长条，背面藏磁铁，吸在键盘前沿。

由 case.py 调用。从左到右：XIAO ESP32C3、六个直达键（A B C，D E F）、500mAh 电池。
"""
from types import SimpleNamespace

import numpy as np
from shapely.geometry import box

from case_shapes import Space, both, cut, union

HALF_W, HALF_D, HEIGHT = 68.0, 13.0, 13.5
WALL, BACK_WALL, FLOOR, ROOF = 2.0, 3.0, 1.6, 1.8
PLATE_GAP = 0.12               # 底板紧配合，再点少量胶
CORNER = 7.0
XIAO = (-53.9, 0.0)            # 21 x 17.8 mm，USB-C 朝左
XIAO_Z = FLOOR + 1.2           # 架空一点，给背面的电池焊点留位置
USB_Z = XIAO_Z + 1.0 + 1.6
BATTERY = (43.0, -0.3)         # 40 x 20 x 6 mm
BUTTONS_X, BUTTON_Y = (-39.4, -28.4, -17.4, -3.4, 7.6, 18.6), -0.5   # 三个一组，中间稍宽，摸得出来
SEAT_Z, SWITCH_HEIGHT = 4.2, 5.0
CAP_R = 4.4
MAGNETS_X, MAGNET_Z = (-52.0, 0.0, 52.0), 4.8


def space(step):
    shape = box(-HALF_W + CORNER, -HALF_D + CORNER, HALF_W - CORNER, HALF_D - CORNER)
    return Space(step, shape.buffer(CORNER, quad_segs=48), (HALF_W, HALF_D, HEIGHT))


def block(s, x, y, w, d, z0, z1):
    return both(np.abs(s.x - x) - w / 2, np.abs(s.y - y) - d / 2, s.slab(z0, z1), r=0)


def make_base(s):
    """底板：所有零件都装在上面，再整个推进机身。"""
    solid = [both(s.d + WALL + PLATE_GAP, s.y - (HALF_D - BACK_WALL - PLATE_GAP), s.slab(0, FLOOR), r=0.3)]
    for side in (-1, 1):       # 托住 XIAO 两侧
        solid.append(block(s, XIAO[0] + 2, side * 8.2, 15, 1.6, 1, XIAO_Z))
    for x in BUTTONS_X:        # 按钮座：两道墙，中间走线
        for side in (-1, 1):
            solid.append(block(s, x, BUTTON_Y + side * 3.4, 7.4, 2.0, 1, SEAT_Z))
            solid.append(block(s, x, BUTTON_Y + side * 4.0, 7.4, 1.4, 1, SEAT_Z + 1.6))
    return union(*solid)


def make_top(s):
    """机身：一整块，磁铁藏在后壁里。"""
    outside = s.puck(0, 0, HEIGHT, 3.5, 1.2)
    inside = both(s.puck(WALL, -20, HEIGHT - ROOF, 1.7, 0.1), s.y - (HALF_D - BACK_WALL), r=0)
    holes = [both(np.abs(s.y) - 6.4, np.abs(s.z - USB_Z) - 3.6, s.x + HALF_W - WALL - 1.5)]
    holes += [s.rod(x, BUTTON_Y, CAP_R + 0.35, 6, 20) for x in BUTTONS_X]
    for x in MAGNETS_X:
        holes.append(both(np.hypot(s.x - x, s.z - MAGNET_Z) - 3.1, HALF_D - 6 - s.y,
                          s.y - (HALF_D - 0.8), r=0.3))
    return both(cut(outside, inside), *[-hole for hole in holes], outside, r=0.3)


def make_button(s):
    parts = []
    for x in BUTTONS_X:
        parts += [s.rod(x, BUTTON_Y, CAP_R, 10.0, HEIGHT + 0.3, 0.4),
                  s.rod(x, BUTTON_Y, CAP_R + 0.85, 9.9, HEIGHT - ROOF - 0.3),
                  s.rod(x, BUTTON_Y, 2.0, SEAT_Z + SWITCH_HEIGHT + 0.1, 11)]
    return union(*parts)


def contents(s):
    items = {
        "XIAO 主控": block(s, *XIAO, 21, 17.8, XIAO_Z, XIAO_Z + 3.2),
        "XIAO 的 USB-C": block(s, XIAO[0] - 8, 0, 8, 9, XIAO_Z + 1, XIAO_Z + 4.3),
        "电池": block(s, *BATTERY, 40, 20, FLOOR, FLOOR + 6.2),
        "充电线插头": s.port_left(0, USB_Z, 12.2, 6.6, 2.5, -HALF_W - 10, -HALF_W + 1),
    }
    for name, x in zip("ABCDEF", BUTTONS_X):
        items[f"按键 {name}"] = union(block(s, x, BUTTON_Y, 6, 6, SEAT_Z, SEAT_Z + 3.6),
                                    s.rod(x, BUTTON_Y, 1.75, SEAT_Z, SEAT_Z + SWITCH_HEIGHT))
    return items


MODULE = SimpleNamespace(name="遥控器", space=space, contents=contents, makers={
    "base": make_base, "top": make_top, "button": make_button})
