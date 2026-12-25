"""运行： python -m unittest discover tests"""
import queue
import sys
import tempfile
import time
import unittest
import unittest.mock
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "software"), str(ROOT / "firmware")]

import main as firmware
import remote_link
import control
import screens
from core import Settings, Switcher, side_id
from device import DeviceLink
from lan import Lan
from monitors import parse_inputs
from monitors_tools import Ddcutil, M1ddc


class FakeHardware:
    def __init__(self):
        self.power = {"A": True, "B": True, "C": False, "D": False, "E": False, "F": False}
        self.joined = False
        self.down = False
        self.sent, self.routes, self.log, self.errors = [], [], [], 0

    def elapsed(self, now, then): return now - then
    def has_power(self, side): return self.power[side]
    def sides(self): return "ABCDEF" if self.joined else "ABC"
    def button_down(self): return self.down
    def send(self, text): self.sent.append(text); self.log.append(text)
    def route(self, side): self.routes.append(side); self.log.append("route " + side)
    def blink_error(self, side): self.errors += 1


class FirmwareTest(unittest.TestCase):
    def setUp(self):
        self.hw = FakeHardware()
        self.box = firmware.Flipper(self.hw)
        self.box.start()
        self.now = 0

    def hold(self, down, ms):
        self.hw.down = down
        for _ in range(0, ms, 5):
            self.now += 5
            self.box.tick(self.now)

    def test_starts_on_powered_pc(self):
        self.hw.power["A"] = False
        box = firmware.Flipper(self.hw)
        box.start()
        self.assertEqual(box.active, "B")

    def test_reply_before_switch(self):
        self.box.command("SWITCH B")
        self.assertEqual(self.hw.log[-2:], ["OK B", "route B"])

    def test_refuses_unpowered(self):
        self.hw.power["B"] = False
        self.box.command("SWITCH B")
        self.assertEqual((self.hw.sent, self.box.active), (["ERR NOPOWER"], "A"))

    def test_short_press_asks_software_and_software_answers(self):
        self.hold(True, 100); self.hold(False, 100)
        self.assertEqual((self.hw.sent, self.box.active), (["REQ B"], "A"))
        self.box.command("SWITCH B")
        self.hold(False, 4000)
        self.assertEqual(self.hw.routes, ["A", "B"])  # 超时逻辑不能再切回去

    def test_falls_back_without_software(self):
        self.hold(True, 100); self.hold(False, 3000)
        self.assertEqual(self.hw.routes, ["A", "B"])

    def test_long_press_switches_once(self):
        self.hold(True, 3000); self.hold(False, 3000)
        self.assertEqual((self.hw.routes, self.hw.sent), (["A", "B"], []))

    def test_button_skips_unpowered_and_wraps(self):
        self.hw.power.update(B=False, C=True)
        for expected in ("C", "A"):
            self.hold(True, 100); self.hold(False, 3000)
            self.assertEqual(self.box.active, expected)

    def test_remote_goes_straight_to_target(self):
        self.hw.power["D"] = True
        self.box.request("D", 0)                 # 还没拼第二块
        self.assertEqual((self.hw.sent, self.hw.errors), ([], 1))
        self.hw.joined, self.hw.errors = True, 0
        self.box.request("D", 0)
        self.assertEqual(self.hw.sent, ["REQ D"])
        self.box.request("B", 0)                 # 还在等软件，忽略
        self.box.command("SWITCH D")
        self.box.request("D", 0)                 # 已经在 D
        self.box.request("C", 0)                 # C 没电
        self.assertEqual((self.box.active, self.hw.sent, self.hw.errors), ("D", ["REQ D", "OK D"], 1))

    def test_only_powered_pc_left(self):
        self.hw.power["B"] = False
        self.hold(True, 100); self.hold(False, 3000)
        self.assertEqual((self.box.active, self.hw.errors), ("A", 1))

    def test_bounce_ignored(self):
        for _ in range(20):
            self.hold(True, 10); self.hold(False, 10)
        self.assertEqual(self.hw.sent, [])

    def test_bad_input(self):
        for line in ("", "SWITCH", "SWITCH D", "SWITCH AB", "????"):
            self.box.command(line)
        self.assertEqual(self.hw.sent, ["ERR ARG"] * 4)


class Wire:
    """两块模块之间的一对串口线。"""
    def __init__(self): self.inbox, self.other, self.cut = b"", None, False
    def read(self): data, self.inbox = self.inbox, b""; return data or None
    def write(self, data):
        if not self.cut:
            self.other.inbox += data


class NeighboursTest(unittest.TestCase):
    def setUp(self):
        self.wires = [Wire() for _ in range(4)]    # 左模块的左、右，右模块的左、右
        left, middle, far, right = self.wires
        middle.other, far.other, left.other, right.other = far, middle, Wire(), Wire()
        minus = lambda now, then: now - then
        self.left, self.right = firmware.Neighbours(left, middle, minus), firmware.Neighbours(far, right, minus)
        self.now = 0

    def run_for(self, ms, power=(1, 0, 1), button=0):
        for _ in range(0, ms, 5):
            self.now += 5
            self.left.tick(self.now, (1, 1, 0), 0)
            self.right.tick(self.now, power, button)

    def test_left_one_leads(self):
        self.run_for(300, button=1)
        self.assertEqual((self.left.follower, self.right.follower), (False, True))
        self.assertEqual((self.left.sides, self.left.power, self.left.button), ("ABCDEF", (True, False, True), True))
        self.left.tell(2)
        self.run_for(20)
        self.assertEqual(self.right.order, 2)

    def test_pulled_apart_and_joined_again(self):
        self.run_for(300)
        for wire in self.wires: wire.cut = True
        self.run_for(700)
        self.assertEqual((self.left.sides, self.left.power, self.right.follower), ("ABC", (False,) * 3, False))
        for wire in self.wires: wire.cut = False
        self.run_for(300)
        self.assertEqual((self.left.sides, self.right.follower), ("ABCDEF", True))

    def test_noise_ignored(self):
        self.wires[2].inbox = b"\xff\x00T9\nT\nT00\n" + b"x" * 500
        self.wires[1].inbox = b"R12\nR11x0\n\xff\n"
        self.left.tick(5, (1, 1, 0), 0); self.right.tick(5, (1, 0, 1), 0)
        self.assertEqual((self.left.sides, self.right.follower), ("ABC", False))
        self.run_for(300)
        self.assertEqual(self.left.sides, "ABCDEF")

    def test_box_returns_when_active_module_removed(self):
        hw = FakeHardware()
        hw.joined = hw.power["E"] = True
        box = firmware.Flipper(hw)
        box.start(); box.command("SWITCH E")
        hw.joined = False
        box.tick(5)
        self.assertEqual((box.active, hw.routes), ("A", ["A", "E", "A"]))


class RemoteTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.key = b"k" * 32

    def counter(self, name):
        return remote_link.Counter(str(self.dir / name))

    def test_packet(self):
        packet = remote_link.pack(self.key, 70000, 3)
        self.assertLessEqual(len(packet), 31)  # 蓝牙广播最多 31 字节
        self.assertEqual(remote_link.unpack(self.key, packet), (70000, 3))
        self.assertIsNone(remote_link.unpack(b"x" * 32, packet))
        for i in range(8, len(packet)):
            broken = bytearray(packet)
            broken[i] ^= 1
            self.assertIsNone(remote_link.unpack(self.key, bytes(broken)))
        for junk in (b"", b"\x05", b"\x00" * 31, b"\xff" * 31, packet[:-1]):
            self.assertIsNone(remote_link.unpack(self.key, junk))

    def test_signature_is_standard_hmac(self):
        import hashlib, hmac
        self.assertEqual(remote_link.sign(self.key, b"abc"),
                         hmac.new(self.key, b"abc", hashlib.sha256).digest()[:8])

    def test_counter_never_goes_back_after_power_loss(self):
        sent = self.counter("remote")
        used = [sent.next() for _ in range(40)]
        again = self.counter("remote").next()      # 换电池
        self.assertGreater(again, max(used))
        got = self.counter("box")
        self.assertTrue(all(got.accept(v) for v in used))
        self.assertFalse(got.accept(used[-1]))     # 重放
        self.assertTrue(got.accept(again))
        self.assertTrue(self.counter("box").accept(again + 1))  # 主机重启后仍能用

    def test_receiver_counts_one_press_once(self):
        class Ble:
            def active(self, on): pass
            def irq(self, handler): self.handler = handler
            def gap_scan(self, *args): pass

        ble, folder = Ble(), self.dir

        class Link:
            MARK = remote_link.MARK
            unpack = staticmethod(remote_link.unpack)
            Counter = staticmethod(lambda: remote_link.Counter(str(folder / "c")))

        receiver = firmware.RemoteReceiver(ble, Link, self.key)
        packet = remote_link.pack(self.key, 5, 2)
        results = []
        for _ in range(4):
            ble.handler(5, (0, b"", 3, -50, memoryview(packet)))
            results.append(receiver.pressed())
        self.assertEqual(results, ["C", None, None, None])
        ble.handler(5, (0, b"", 3, -50, memoryview(b"\x03\xff\x01\x02")))
        self.assertIsNone(receiver.pressed())

    def test_key(self):
        path = self.dir / "key.txt"
        self.assertIsNone(remote_link.load_key(str(path)))
        path.write_text("short")
        self.assertIsNone(remote_link.load_key(str(path)))
        path.write_text("long enough key\n")
        self.assertEqual(len(remote_link.load_key(str(path))), 32)


class FakePort:
    """把真正的固件逻辑接到电脑端的通信代码上。"""
    def __init__(self, box, hw):
        self.box, self.hw, self.lost = box, hw, False

    def write(self, data):
        for line in data.decode().split("\n"):
            self.box.command(line)

    def read(self):
        if self.lost:
            raise OSError("unplugged")
        if not self.hw.sent:
            time.sleep(0.01)
            return b""
        text = self.hw.sent.pop(0)
        self.lost = text.startswith("OK ")
        return (text + "\r\n").encode()

    def close(self): pass


class LinkTest(unittest.TestCase):
    def test_full_conversation(self):
        hw = FakeHardware()
        box = firmware.Flipper(hw)
        box.start()
        events, opened = queue.Queue(), []

        def ports(): return [] if opened else ["COM9"]
        def open_port(name): opened.append(name); return FakePort(box, hw)

        link = DeviceLink(lambda n, d: events.put((n, d)), ports, open_port)
        link.start()
        self.assertEqual(events.get(timeout=3), ("connected", None))
        self.assertEqual(events.get(timeout=3), ("state", ("A", {"A": True, "B": True, "C": False})))
        link.switch("B")
        self.assertEqual(events.get(timeout=3), ("switched", "B"))
        self.assertEqual(events.get(timeout=3), ("disconnected", None))
        self.assertEqual(box.active, "B")
        link.stop()


class FakeMonitors:
    def __init__(self, log, failed=()): self.log, self.failed = log, list(failed)
    def apply(self, targets): self.log.append(("ddc", targets)); return self.failed


class FakeDevice:
    connected = True
    def __init__(self, log): self.log = log
    def switch(self, target): self.log.append(("usb", target))


class SwitcherTest(unittest.TestCase):
    def setUp(self):
        self.path = Path(tempfile.mkdtemp()) / "s.json"
        self.settings = Settings(self.path)
        self.settings.inputs = {"m1": {"A": 17, "B": 15}, "m2": {"A": 17}}
        self.log = []

    def test_monitor_first_then_usb(self):
        Switcher(self.settings, FakeMonitors(self.log), FakeDevice(self.log)).flip("B")
        self.assertEqual(self.log, [("ddc", {"m1": 15}), ("usb", "B")])

    def test_nothing_moves_when_target_off(self):
        switcher = Switcher(self.settings, FakeMonitors(self.log), FakeDevice(self.log))
        switcher.power["B"] = False
        self.assertIn("取消", switcher.flip("B"))
        self.assertEqual(self.log, [])

    def test_unlimited_computers(self):
        self.assertEqual([side_id(i) for i in (0, 25, 26, 701, 702)], ["A", "Z", "AA", "ZZ", "AAA"])
        self.settings.count = 60
        self.settings.this_pc = side_id(59)
        self.settings.inputs["m1"][side_id(59)] = 18
        self.settings.save()
        again = Settings(self.path)
        self.assertEqual((again.this_pc, len(set(again.sides)), again.targets("BH")), ("BH", 60, {"m1": 18}))

    def test_computer_without_box_port_keeps_keyboard(self):
        self.settings.inputs["m1"]["E"] = 18
        switcher = Switcher(self.settings, FakeMonitors(self.log), FakeDevice(self.log))
        switcher.power = {"A": True, "B": True, "C": True}   # 只有一块盒子
        text = switcher.flip("E")
        self.assertEqual(self.log, [("ddc", {"m1": 18})])
        self.assertIn("键鼠不变", text)

    def test_failure_reported(self):
        text = Switcher(self.settings, FakeMonitors(self.log, ["Dell"])).flip("B")
        self.assertIn("Dell", text)

    def test_settings_round_trip_and_broken_file(self):
        self.settings.this_pc = "B"
        self.settings.save()
        again = Settings(self.path)
        self.assertEqual((again.this_pc, again.inputs), ("B", self.settings.inputs))
        self.path.write_text("{oops", "utf-8")
        self.assertEqual(Settings(self.path).this_pc, "A")
        self.assertTrue(self.path.with_suffix(".broken.json").exists())


class LanTest(unittest.TestCase):
    def lan(self, code, events=None, port=0):
        lan = Lan(code, lambda n, d: events.put((n, d)), port, "127.0.0.1")
        self.addCleanup(lan.socket.close)
        return lan

    def test_only_trusts_same_code_once(self):
        a, b, stranger = self.lan("secret1"), self.lan("secret1"), self.lan("other12")
        packet = a.pack("FLIP", "B")
        self.assertIsNone(stranger.unpack(packet))
        self.assertIsNone(a.unpack(packet))             # 自己发的
        self.assertEqual(b.unpack(packet)["target"], "B")
        self.assertIsNone(b.unpack(packet))             # 重放
        self.assertIsNone(b.unpack(packet.replace(b"FLIP", b"FLOP")))
        for junk in (b"", b"{}", b"[]", b"null", b"\xff", b'{"body":1,"sign":2}'):
            self.assertIsNone(b.unpack(junk))

    def test_expired(self):
        a, b = self.lan("secret1"), self.lan("secret1")
        with unittest.mock.patch("lan.time.time", return_value=time.time() - 600):
            packet = a.pack("FLIP", "B")
        self.assertIsNone(b.unpack(packet))

    def test_over_real_socket(self):
        events = queue.Queue()
        receiver = self.lan("secret1", events)
        sender = self.lan("secret1")
        sender.port = receiver.socket.getsockname()[1]
        receiver.start()
        sender.flip("B")
        self.assertEqual(events.get(timeout=3), ("peers", 1))
        self.assertEqual(events.get(timeout=3), ("lan_flip", "B"))
        time.sleep(0.3)
        self.assertTrue(events.empty())  # 三次重发只算一次
        sender.share_place([0.5, 0.1, 9])
        self.assertEqual(events.get(timeout=3), ("place", [0.5, 0.1, 9]))
        receiver.stop()
        receiver.join(2)

    def test_relay_rules(self):
        log = []

        class FakeLan:
            peer_count = 1
            def flip(self, target): log.append(("lan", target))

        settings = Settings(Path(tempfile.mkdtemp()) / "s.json")
        switcher = Switcher(settings, FakeMonitors(log), FakeDevice(log))
        switcher.lan = FakeLan()
        switcher.flip("B")
        self.assertEqual(log, [("lan", "B"), ("usb", "B")])
        log.clear()
        switcher.flip("B", relay=False)          # 不能来回转发
        self.assertEqual(log, [("usb", "B")])
        log.clear()
        switcher.power["B"] = False
        switcher.flip("B")                       # 取消时也不通知别人
        self.assertEqual(log, [])


class ToolbarPlaceTest(unittest.TestCase):
    def settings(self): return Settings(Path(tempfile.mkdtemp()) / "s.json")

    def test_same_relative_place_on_different_screens(self):
        big, small, bar = (1920, 0, 3840, 2160), (0, 0, 1920, 1080), (400, 60)
        for corner in ((1920, 0), (1920 + 3440, 2100)):   # 贴边的，换台电脑仍贴边
            ratio = screens.to_ratio(big, bar, *corner)
            x, y = screens.from_ratio(small, bar, *ratio)
            self.assertIn((x, y), ((0, 0), (1520, 1020)))
        self.assertEqual(screens.to_ratio(small, bar, -50, 5000), (0.0, 1.0))
        self.assertEqual(screens.containing([small, big], 2000, 10), big)
        self.assertEqual(screens.containing([small, big], 9000, 10), big)

    def test_newest_drag_wins_even_with_wrong_clock(self):
        a, b = self.settings(), self.settings()
        with unittest.mock.patch("core.time.time", return_value=2000):
            a.move_place(0.1, 0.2)
        self.assertTrue(b.accept_place(a.place))
        with unittest.mock.patch("core.time.time", return_value=1950):  # b 的时钟慢 50 秒
            b.move_place(0.9, 0.8)
        self.assertTrue(a.accept_place(b.place))
        self.assertFalse(b.accept_place(a.place))
        self.assertEqual(a.place[:2], [0.9, 0.8])

    def test_bad_place_ignored_and_good_one_saved(self):
        s = self.settings()
        for bad in (None, "", [], [1, 2], [2, 0, 1], ["a", 0, 1], {"x": 1}, [float("nan"), 0, 1], [0, 0, float("inf")]):
            self.assertFalse(s.accept_place(bad), bad)
        s.accept_place([0.5, 0.25, 10])
        s.toolbar.update(show=False, x=-7, y=3)
        s.save()
        again = Settings(s.path)
        self.assertEqual((again.place, again.toolbar), ([0.5, 0.25, 10], {"show": False, "x": -7, "y": 3}))

    def test_xrandr(self):
        text = "Monitors: 2\n 0: +*DP-1 2560/597x1440/336+1920+0  DP-1\n 1: +HDMI-1 1920/509x1080/286+0+0  HDMI-1\n"
        self.assertEqual(screens.parse_xrandr(text), [(1920, 0, 2560, 1440), (0, 0, 1920, 1080)])


class ControlTest(unittest.TestCase):
    def test_commands(self):
        events = queue.Queue()
        server = control.Control(lambda n, d: events.put((n, d)), 0)
        port = server.socket.getsockname()[1]
        server.start()
        self.assertTrue(control.ask("FLIP B", port))
        self.assertTrue(control.ask("SHOW", port))
        self.assertFalse(control.ask("FLIP b;rm", port))
        self.assertEqual([events.get(timeout=1), events.get(timeout=1)], [("flip", "B"), ("show", None)])
        server.stop()
        self.assertFalse(control.ask("SHOW", port))


DETECT = """Display 1
   I2C bus:  /dev/i2c-{bus}
   DRM connector:           card1-HDMI-A-2
   EDID synopsis:
      Mfg id:               DEL - Dell Inc.
      Model:                DELL U3818DW
      Product code:         41202  (0xa0f2)
      Serial number:        97F8P87C0D0L
      Binary serial number: 809775180 (0x3044304c)
   VCP version:         2.1

Invalid display
   I2C bus:  /dev/i2c-9
   EDID synopsis:
      Model:
      Serial number:
"""


class ToolsTest(unittest.TestCase):
    """用官方文档里的输出格式测试，没有接过真实的 Mac 和 Linux。"""

    def test_ddcutil(self):
        calls, bus = [], ["2"]

        def run(_tool, *args):
            calls.append(args)
            if "detect" in args: return True, DETECT.format(bus=bus[0])
            if "getvcp" in args: return True, "VCP 60 SNC x0f\n"
            if "capabilities" in args:
                return True, "   Feature: 60 (Input Source)\n      Values:\n         0f: DisplayPort-1\n         11: HDMI-1\n   Feature: D6 (Power mode)\n      Values:\n         01: On\n"
            return args[1] == bus[0], ""

        tool = Ddcutil(run)
        monitor, = tool.scan()
        self.assertEqual((monitor.name, monitor.current, monitor.inputs), ("DELL U3818DW", 15, (15, 17)))
        calls.clear()
        self.assertEqual(tool.apply({monitor.key: 17}), [])
        self.assertEqual(calls, [("--bus", "2", "--noverify", "setvcp", "60", "17")])
        bus[0] = "5"                                       # 重新插拔后总线号变了
        self.assertEqual(tool.apply({monitor.key: 17}), [])
        self.assertEqual(tool.apply({"gone": 17}), ["未连接的显示器"])

    def test_m1ddc(self):
        uuid, inner = "10ACB8A0-0000-0000-1419-0104A2435078", "37D8832A-2D66-02CA-B9F7-8F30A301B230"

        def run(_tool, *args):
            if args[1] == "list": return True, f"[1] (null) ({inner})\n[2] DELL U2720Q ({uuid})\n"
            if args[1] == inner: return False, "DDC communication failure: no valid reply\n"
            return True, "15\n" if args[2] == "get" else "Writing 17\n"

        tool = M1ddc(run)
        self.assertEqual([(m.name, m.supported) for m in tool.scan()], [("(null)", False), ("DELL U2720Q", True)])
        self.assertEqual(tool.apply({uuid: 17, inner: 17}), ["(null)"])


class CapabilitiesTest(unittest.TestCase):
    def test_parse(self):
        text = "(prot(monitor)type(LCD)cmds(01 02)vcp(02 04 14(05 08 60) 16 60(0F 11 12) AA(01 02))mccs_ver(2.1))"
        self.assertEqual(parse_inputs(text), [15, 17, 18])
        self.assertEqual(parse_inputs(text.replace("16 60(", "1660(").replace("0F 11", "0F11")), [15, 17, 18])
        self.assertEqual(parse_inputs("(vcp(02 60 AA(01)))"), [])
        self.assertEqual(parse_inputs(""), [])


if __name__ == "__main__":
    unittest.main()
