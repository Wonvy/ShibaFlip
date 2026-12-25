# ShibaFlip 主机固件（MicroPython，树莓派 Pico W；普通 Pico 也能用，只是没有遥控）
# 用 Thonny 把本文件保存到 Pico 上，文件名必须是 main.py，上电后自动运行。
# 要用无线遥控器，再把 remote_link.py 和 key.txt 也放进去。
#
# 与电脑的通信协议（USB 串口，每行一条文本）：
#   电脑 -> 设备   ID?        设备 -> 电脑   SHIBAFLIP 3
#   电脑 -> 设备   STATUS     设备 -> 电脑   STATE A 1 1 0   （当前电脑，然后每台是否有电；拼了两块就是 6 个数）
#   电脑 -> 设备   SWITCH B   设备 -> 电脑   OK B  或  ERR NOPOWER / ERR ARG
#   短按按钮时                设备 -> 电脑   REQ B  （请软件先切显示器，再回复 SWITCH B）

#
# 两块模块完全一样，固件也一样。拼起来以后，左边那块自动当"主"，右边那块听它的：
#   主 -> 右边   T0 / T1 / T2 / T-   （接通右边的第几台电脑，- 表示都不接），每 0.1 秒一次
#   右边 -> 主   R1100               （三台电脑是否有电 + 按钮是否按着）

SIDES = "ABCDEF"         # 左边一块是 A B C，右边一块是 D E F
OWN = 3                  # 每块接三台电脑
PIN_SEL0, PIN_OE_N, PIN_HUB_RST_N, PIN_BUTTON = 2, 3, 4, 5
PIN_LED_A, PIN_LED_B, PIN_LED_C = 6, 7, 12
PIN_SEL1, PIN_SEL_OUT, PIN_SEL_IN = 10, 11, 13
PIN_SENSE_A, PIN_SENSE_B, PIN_SENSE_C = 18, 19, 20
PIN_RIGHT_TX, PIN_RIGHT_RX, PIN_LEFT_TX, PIN_LEFT_RX = 0, 1, 8, 9

DEBOUNCE_MS = 25
LONG_PRESS_MS = 800      # 长按：只切键鼠，不动显示器
REPLY_TIMEOUT_MS = 2500  # 软件没回应时，也照样切键鼠
POLL_MS = 100
LOST_MS = 600            # 这么久没消息，就当作旁边的模块已经拿走


def select_bits(index, follower=False):
    """四个开关的电平：(SEL0, SEL1, SEL_OUT, SEL_IN)。index 是本块第几台电脑；None 表示用右边那块的。"""
    if index is None:
        return 0, 0, 0, 1            # 集线器接右边的模块
    pick = ((1, 1), (0, 1), (0, 0))[index]
    return pick + ((0, 1) if follower else (1, 0))


class Neighbours:
    """和左右相邻的模块对话。left、right 是串口（有 read() 和 write()）。"""

    def __init__(self, left, right, elapsed):
        self.ports = {"left": left, "right": right}
        self.text = {"left": b"", "right": b""}
        self.elapsed = elapsed
        self.told_at = self.heard_at = self.polled_at = None
        self.order = None            # 主模块要求接通本块的第几台
        self.want = None             # 要求右边接通第几台
        self.power = (False,) * OWN
        self.button = False

    def _lines(self, name):
        self.text[name] += self.ports[name].read() or b""
        *lines, rest = self.text[name].split(b"\n")
        self.text[name] = rest[-16:]
        return lines

    def tick(self, now, power, button):
        """power、button 是本块自己的状态。"""
        for line in self._lines("left"):
            if len(line) == 2 and line[:1] == b"T" and line[1:] in (b"-", b"0", b"1", b"2"):
                self.told_at = now
                self.order = None if line == b"T-" else int(line[1:])
                self.ports["left"].write(("R%d%d%d%d\n" % (tuple(power) + (button,))).encode())
        if self.told_at is not None and self.elapsed(now, self.told_at) >= LOST_MS:
            self.told_at = self.order = None
        for line in self._lines("right"):
            if len(line) == 5 and line[:1] == b"R" and all(c in b"01" for c in line[1:]):
                self.heard_at = now
                self.power = tuple(c == 49 for c in line[1:4])
                self.button = line[4] == 49
        if self.heard_at is not None and self.elapsed(now, self.heard_at) >= LOST_MS:
            self.heard_at, self.power, self.button = None, (False,) * OWN, False
        if not self.follower and (self.polled_at is None or self.elapsed(now, self.polled_at) >= POLL_MS):
            self.polled_at = now
            self.tell(self.want)

    def tell(self, index):
        self.want = index
        self.ports["right"].write(b"T-\n" if index is None else ("T%d\n" % index).encode())

    @property
    def follower(self):
        """左边有模块在指挥，自己就听它的。"""
        return self.told_at is not None

    @property
    def sides(self):
        return SIDES if self.heard_at is not None else SIDES[:OWN]


class Flipper:
    """全部切换逻辑。硬件操作由 hw 提供，所以可以在电脑上测试。"""

    def __init__(self, hw):
        self.hw = hw
        self.active = "A"
        self.raw = False
        self.pressed = False
        self.changed_at = 0
        self.pressed_at = 0
        self.long_done = False
        self.pending = None
        self.pending_at = 0

    def start(self):
        self.pending = None
        if self.active not in self.hw.sides():
            self.active = "A"
        if not self.hw.has_power(self.active):
            self.active = self.next_side() or "A"
        self.hw.route(self.active)

    def next_side(self):
        """按顺序找下一台有电的电脑，没有则返回 None。"""
        sides = self.hw.sides()
        start = sides.index(self.active)
        for step in range(1, len(sides)):
            side = sides[(start + step) % len(sides)]
            if self.hw.has_power(side):
                return side
        return None

    def switch(self, target):
        self.pending = None
        if target != self.active:
            self.active = target
            self.hw.route(target)

    def command(self, line):
        parts = line.strip().upper().split()
        if not parts:
            return
        if parts[0] == "ID?":
            self.hw.send("SHIBAFLIP 3")
        elif parts[0] == "STATUS":
            self.hw.send("STATE %s %s" % (
                self.active, " ".join(str(int(self.hw.has_power(s))) for s in self.hw.sides())))
        elif parts[0] == "SWITCH" and len(parts) == 2 and len(parts[1]) == 1 and parts[1] in self.hw.sides():
            if not self.hw.has_power(parts[1]):
                self.pending = None
                self.hw.send("ERR NOPOWER")
            else:
                # 必须先回复再切换：切换后这台电脑就收不到消息了
                self.hw.send("OK " + parts[1])
                self.switch(parts[1])
        else:
            self.hw.send("ERR ARG")

    def tick(self, now):
        if self.active not in self.hw.sides():   # 正在用的那块被拿走了
            self.start()
        raw = self.hw.button_down()
        if raw != self.raw:
            self.raw = raw
            self.changed_at = now
        elif raw != self.pressed and self.hw.elapsed(now, self.changed_at) >= DEBOUNCE_MS:
            self.pressed = raw
            if raw:
                self.pressed_at = now
                self.long_done = False
            elif not self.long_done:
                self.request(self.next_side(), now)
        if (self.pressed and not self.long_done
                and self.hw.elapsed(now, self.pressed_at) >= LONG_PRESS_MS):
            self.long_done = True
            self.manual_switch(self.next_side())
        if self.pending and self.hw.elapsed(now, self.pending_at) >= REPLY_TIMEOUT_MS:
            self.manual_switch(self.pending)

    def request(self, target, now):
        """请电脑软件切换到 target（主机按钮和遥控器都走这里）。"""
        if self.pending or target == self.active:
            return
        if not target or target not in self.hw.sides() or not self.hw.has_power(target):
            self.hw.blink_error(self.active)
            return
        self.pending = target
        self.pending_at = now
        self.hw.send("REQ " + target)

    def manual_switch(self, target):
        self.pending = None
        if target and target in self.hw.sides() and self.hw.has_power(target):
            self.switch(target)
        else:
            self.hw.blink_error(self.active)


class RemoteReceiver:
    """一直监听遥控器的蓝牙广播。"""

    def __init__(self, ble, link, key):
        self.link, self.key = link, key
        self.counter = link.Counter()
        self.heard = None
        ble.active(True)
        ble.irq(self.on_event)
        ble.gap_scan(0, 30000, 30000)

    def on_event(self, event, data):
        # 中断里只挑出可能的数据，签名留到主循环再算
        if event == 5 and self.heard is None:
            packet = bytes(data[4])
            if self.link.MARK in packet:
                self.heard = packet

    def pressed(self):
        """返回遥控器要切到的电脑，没有则返回 None。"""
        packet, self.heard = self.heard, None
        message = packet and self.link.unpack(self.key, packet)
        if message and self.counter.accept(message[0]) and message[1] < len(SIDES):
            return SIDES[message[1]]
        return None


def make_receiver():
    """没有蓝牙（普通 Pico）或没放密钥时返回 None，其他功能照常。"""
    try:
        import bluetooth
        import remote_link
    except ImportError:
        return None
    key = remote_link.load_key()
    return RemoteReceiver(bluetooth.BLE(), remote_link, key) if key else None


class PicoHardware:
    def __init__(self):
        from machine import Pin, UART
        import time
        self.time = time
        # 先断开 USB 数据线，再初始化其他引脚
        self.oe_n = Pin(PIN_OE_N, Pin.OUT, value=1)
        self.sel = [Pin(p, Pin.OUT, value=0) for p in (PIN_SEL0, PIN_SEL1, PIN_SEL_OUT, PIN_SEL_IN)]
        self.rst_n = Pin(PIN_HUB_RST_N, Pin.OUT, value=1)
        self.button = Pin(PIN_BUTTON, Pin.IN, Pin.PULL_UP)
        self.leds = [Pin(p, Pin.OUT, value=0) for p in (PIN_LED_A, PIN_LED_B, PIN_LED_C)]
        self.sense = [Pin(p, Pin.IN, Pin.PULL_DOWN) for p in (PIN_SENSE_A, PIN_SENSE_B, PIN_SENSE_C)]
        left = UART(1, 115200, tx=Pin(PIN_LEFT_TX), rx=Pin(PIN_LEFT_RX))
        right = UART(0, 115200, tx=Pin(PIN_RIGHT_TX), rx=Pin(PIN_RIGHT_RX))
        self.near = Neighbours(left, right, self.elapsed)
        self.following = "none"      # 作为右边模块时，目前接通的是第几台

    def elapsed(self, now, then):
        return self.time.ticks_diff(now, then)

    def has_power(self, side):
        index = SIDES.index(side)
        return self.sense[index].value() == 1 if index < OWN else self.near.power[index - OWN]

    def sides(self):
        return self.near.sides

    def own_button(self):
        return self.button.value() == 0

    def button_down(self):
        return self.own_button() or self.near.button    # 两块的按钮作用相同

    def talk(self):
        """和旁边的模块交换消息。返回 True 表示自己现在听左边那块的。"""
        self.near.tick(self.time.ticks_ms(), [int(p.value()) for p in self.sense], int(self.own_button()))
        return self.near.follower

    def wait(self, ms):
        started = self.time.ticks_ms()
        while self.elapsed(self.time.ticks_ms(), started) < ms:
            self.talk()              # 等待时也不能中断联络
            self.time.sleep_ms(5)

    def follow(self):
        """按左边模块的要求接通电脑。"""
        order = self.near.order
        if order == self.following:
            return
        self.following = order
        self.oe_n.value(1)
        if order is not None:
            self.set_switches(select_bits(order, True))
            self.oe_n.value(0)
        self.light(order)

    def set_switches(self, bits):
        for pin, bit in zip(self.sel, bits):
            pin.value(bit)

    def send(self, text):
        print(text)

    def route(self, side):
        index = SIDES.index(side)
        self.following = "none"
        self.wait(60)                # 给串口留时间发完 OK
        self.oe_n.value(1)           # 断开
        self.near.tell(None)
        self.rst_n.value(0)          # 复位 Hub
        self.set_switches(select_bits(index if index < OWN else None))
        self.wait(250)               # 让旧电脑确认设备已拔出
        self.rst_n.value(1)
        self.near.tell(index - OWN if index >= OWN else None)
        self.wait(30)
        self.oe_n.value(0)           # 接到新电脑
        self.show(side)

    def show(self, side):
        self.light(SIDES.index(side))    # 用的是右边的电脑时，由右边那块亮灯

    def light(self, index):
        for number, led in enumerate(self.leds):
            led.value(1 if number == index else 0)

    def blink_error(self, side):
        for _ in range(3):
            for led in self.leds:
                led.value(1)
            self.time.sleep_ms(80)
            for led in self.leds:
                led.value(0)
            self.time.sleep_ms(80)
        self.show(side)


def run():
    import select
    import sys
    import time
    hw = PicoHardware()
    hw.wait(300)                     # 先听一听旁边有没有模块
    flipper = Flipper(hw)
    leading = False
    receiver = make_receiver()
    poll = select.poll()
    poll.register(sys.stdin, select.POLLIN)
    buffer = ""
    while True:
        while poll.poll(0):
            char = sys.stdin.read(1)
            if char in ("\n", "\r"):
                flipper.command(buffer)
                buffer = ""
            elif len(buffer) < 64:
                buffer += char
        wanted = receiver and receiver.pressed()
        if hw.talk():
            hw.follow()
            leading = False
            time.sleep_ms(5)
            continue
        if not leading:              # 刚通电，或左边的模块被拿走了
            leading = True
            flipper.start()
        flipper.tick(time.ticks_ms())
        if wanted:
            flipper.request(wanted, time.ticks_ms())
        time.sleep_ms(5)


if __name__ == "__main__":
    run()
