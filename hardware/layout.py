"""电路板和外壳共用的尺寸（毫米）。改这里，两边会一起变。

坐标：从上往下看，原点是模块外壳的中心，+y 指向后面（插线的一侧）。
只有一种模块：左右两侧都是平直的拼接面，里面各藏一个母座，拼接时中间插一条双头排针。
"""
from dataclasses import dataclass, field

BOARD_RADIUS = 4.0
BOARD_THICKNESS = 1.6
BOARD_BOTTOM_Z = 6.4              # 板子底面离外壳底面的高度
BOARD_TOP_Z = BOARD_BOTTOM_Z + BOARD_THICKNESS
SCREW_HOLE = 2.9                  # M2.5 过孔
USB_C_CENTER_Z = BOARD_TOP_Z + 1.6
USB_A_CENTER_Z = BOARD_TOP_Z + 3.5
BUTTON_SWITCH_HEIGHT = 9.5        # 6x6 轻触开关，从板面到按柱顶的总高
PICO_SIZE = (51.0, 21.0)

# 拼接口：左右各一个 2.54mm 间距 2x4 弯脚排母
LINK_Y = 6.2
LINK_Z = BOARD_TOP_Z + 2.6
LINK_SIZE = (10.4, 5.2)           # 排母外形：宽、高
LINK_RECESS = 2.7                 # 排母前端缩在外壳表面里面多少
LINK_PIN_LENGTH = 17.0            # 双头排针的总长，中间的塑料厚 2.54
SOCKET_DEPTH, SOCKET_BODY = 12.57, 8.51   # 前端到第一排引脚、塑料壳深度（来自官方封装）
MAGNETS_Y = (-20.0, 20.0)         # 6x2 mm 圆磁铁，每个拼接面两颗，前后对称
MAGNET_Z = 8.2


@dataclass
class Module:
    name: str
    half_w: float
    board_x: tuple = (0, 0)
    board_y: tuple = (0, 0)
    screws: list = field(default_factory=list)
    usb_a: dict = field(default_factory=dict)
    usb_c: dict = field(default_factory=dict)
    links: dict = field(default_factory=dict)   # 排母位号 -> 朝向：1 右，-1 左
    leds: dict = field(default_factory=dict)
    button: tuple | None = None
    pico: tuple | None = None
    half_d: float = 40.0
    flat: tuple = (1, -1)         # 哪几侧是平直的拼接面


MODULE = Module(
    name="模块", half_w=48.5, board_x=(-39.5, 39.5), board_y=(-33.0, 37.0),
    screws=[(-36.5, -27.5), (36.5, -27.5), (-35.5, 15.0), (35.5, 15.0)],
    usb_c={"J1": -31.7, "J2": -17.3, "J3": -2.9}, usb_a={"J4": 13.2, "J5": 30.6},
    links={"J6": -1, "J7": 1}, leds={"LED1": (-8.0, 17.0), "LED2": (0.0, 17.0), "LED3": (8.0, 17.0)},
    button=(0.0, -5.0), pico=(0.0, -20.5))

CAP = Module(name="端盖", half_w=7.0, flat=(-1,))   # 可选：把最外侧收成圆角，左右通用
