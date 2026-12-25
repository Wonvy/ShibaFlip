"""远程画面的测试。用假桌面代替真实屏幕和键鼠，不会动到正在用的电脑。"""
import json
import sys
import time
import unittest
import unittest.mock
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "software"))

import link
from host import Host, fit, number
from viewer import Stream, place_picture, wanted_size

try:
    from PIL import Image
except ImportError:
    Image = None


class FakeDesktop:
    """画面颜色可以随时改；键鼠操作只记下来。"""

    def __init__(self):
        self.colour, self.log, self.locked, desktop = (200, 30, 30), [], False, self

        class Grabber:
            def grab(self, area, fast=False):
                if desktop.locked: raise OSError
                return Image.new("RGB", area[2:], desktop.colour)
            def close(self): pass

        class Injector:
            def move(self, x, y): desktop.log.append(("move", x, y))
            def button(self, n, down): desktop.log.append(("button", n, down))
            def wheel(self, dx, dy): desktop.log.append(("wheel", dx, dy))
            def key(self, vk, name, char, down): desktop.log.append(("key", vk, name, char, down))
            def release_all(self): desktop.log.append("release")

        self.Grabber, self.Injector = Grabber, Injector

    def list_screens(self): return [(0, 0, 1600, 900), (1600, 0, 800, 600)]


def wait(check, seconds=5):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(0.01)
    raise AssertionError("等不到结果")


class CodeTest(unittest.TestCase):
    def test_codes(self):
        code = link.new_code()
        self.assertTrue(link.strong(code))
        self.assertEqual(link.tidy_code(" " + code.lower().replace("-", " ")), code)
        self.assertEqual(link.tidy_code(" 我的 code "), "我的 code")
        for weak in ("", "123456", "A" * 20, "ABABABABABABABABABAB", code[:-1]):
            self.assertFalse(link.strong(weak), weak)


class MathTest(unittest.TestCase):
    def test_sizes(self):
        self.assertEqual(fit((3840, 2160), (1920, 1200)), (1920, 1080))
        self.assertEqual(fit((800, 600), (1920, 1080)), (800, 600))
        self.assertEqual(place_picture((1600, 900), (1920, 1200)), (0, 60, 1920, 1080))
        self.assertEqual((wanted_size((1000, 700), 0), wanted_size((1000, 700), 1080)), ([1000, 700], [1920, 1080]))
        for bad in (True, "1", None, float("nan")):
            self.assertRaises(ValueError, number, bad, 0, 1)


@unittest.skipUnless(Image and link.supported(), "需要 pillow 和 Python 3.13")
class RemoteTest(unittest.TestCase):
    def setUp(self):
        self.code, self.desktop, self.events = link.new_code(), FakeDesktop(), []
        self.host = Host(self.code, self.desktop, lambda n, d: self.events.append(d), 0, "127.0.0.1")
        self.host.start()
        self.addCleanup(self.host.stop)

    def stream(self, mode="view", code=None, size=(800, 800)):
        stream = Stream(("127.0.0.1", self.host.port), code or self.code, mode, list(size), 60)
        self.addCleanup(stream.stop)
        stream.start()
        return stream

    def test_picture_size_and_changes(self):
        stream = self.stream()
        picture = wait(stream.take)
        self.assertEqual((picture.size, stream.screens), ((800, 450), 2))
        self.desktop.colour = (20, 30, 220)
        self.assertGreater(wait(stream.take).getpixel((5, 5))[2], 200)
        time.sleep(0.2)
        self.assertIsNone(stream.take())          # 画面不变就不发
        stream.send(size=[1600, 900])
        self.assertEqual(wait(stream.take).size, (1600, 900))
        stream.send(screen=1)
        self.assertEqual(wait(stream.take).size, (800, 600))
        self.assertEqual(stream.screen, 1)

    def test_resize_never_lost_when_picture_is_still(self):
        """快速截屏在画面不变时会给回同一个对象，这时改尺寸也必须生效。"""
        still = Image.new("RGB", (1600, 900), (9, 9, 9))
        self.desktop.Grabber.grab = lambda _self, area, fast=False: still
        stream = self.stream()
        wait(stream.take)
        for i in range(60):
            size = (640, 360) if i % 2 else (320, 180)
            stream.send(size=list(size))
            wait(lambda: (stream.take() or still).size == size)

    def test_locked_screen_is_reported_and_recovers(self):
        self.desktop.locked = True
        stream = self.stream()
        wait(lambda: stream.blocked)
        self.desktop.locked = False
        self.assertTrue(wait(stream.take))
        self.assertFalse(stream.blocked)

    def test_control_and_release(self):
        stream = self.stream()
        wait(stream.take)
        stream.send(m=[1, 1], b=[1, True])
        stream.send(w=[0, 120])
        stream.send(k=[65, "", "", True])
        wait(lambda: len(self.desktop.log) >= 4)
        self.assertEqual(self.desktop.log, [("move", 1599, 899), ("button", 1, True), ("wheel", 0, 120),
                                            ("key", 65, "", "", True)])
        self.assertIn((1, 1), self.events)
        stream.stop()
        wait(lambda: self.desktop.log[-1] == "release")   # 断线时松开所有键
        wait(lambda: self.events[-1] == (0, 0))

    def test_peek_cannot_control(self):
        stream = self.stream("peek", size=(320, 180))
        self.assertEqual(wait(stream.take).size, (320, 180))
        stream.send(m=[0, 0], b=[1, True])
        stream.send(mode="view")
        stream.send(k=[65, "", "", True])
        time.sleep(0.3)
        self.assertEqual(self.desktop.log, [])
        self.assertEqual(self.events[-1], (0, 1))

    def test_wrong_code_gets_nothing(self):
        stream = self.stream(code=link.new_code())
        wait(lambda: stream.state == "closed")
        self.assertIsNone(stream.take())
        self.assertEqual(self.events, [])
        self.assertRaises(ValueError, link.connect, "127.0.0.1", self.host.port, "123456")

    def test_plain_connection_gets_nothing(self):
        import socket
        with socket.create_connection(("127.0.0.1", self.host.port), 2) as sock:
            sock.sendall(link.HEAD.pack(b"J", 15) + b'{"mode":"view"}')
            sock.settimeout(3)
            try:
                data = sock.recv(100)
            except OSError:
                data = b""
        self.assertNotIn(b"F", data[:1])
        self.assertEqual(self.events, [])

    def test_bad_messages_disconnect_only_that_viewer(self):
        for bad in ({"m": [1]}, {"m": "x"}, {"b": [1]}, {"k": 5}, {"size": [1, None]}):
            stream = self.stream()
            wait(stream.take)
            stream.send(**bad)
            wait(lambda: stream.state == "closed")
        self.assertTrue(wait(self.stream().take))

    def test_stop_disconnects(self):
        stream = self.stream()
        wait(stream.take)
        self.host.stop()
        wait(lambda: stream.state == "closed")


class FakeGraphics:
    """记下送给苹果系统的每个事件。"""

    def __init__(self): self.made, self.posted, self.flags = [], [], {}
    def _new(self, *what): self.made.append(what); return len(self.made)
    def CGEventSourceCreate(self, state): return 99
    def CGEventCreateMouseEvent(self, source, kind, point, button): return self._new("mouse", kind, point.x, point.y, button)
    def CGEventCreateKeyboardEvent(self, source, code, down): return self._new("key", code, down)
    def CGEventCreateScrollWheelEvent2(self, source, unit, count, *amounts): return self._new("wheel", *amounts)
    def CGEventSetIntegerValueField(self, event, field, value): self.made[event - 1] += (("clicks", value),)
    def CGEventGetFlags(self, event): return 0xA00100
    def CGEventSetFlags(self, event, flags): self.flags[event] = flags
    def CGEventPost(self, tap, event): self.posted.append(self.made[event - 1] + (self.flags[event],))


@unittest.skipUnless(Image, "需要 pillow")
class MacTest(unittest.TestCase):
    """只测逻辑：没有真实的 Mac，系统接口用假的代替。"""

    def setUp(self):
        import desktop_mac
        self.mac, self.cg, self.released, self.now = desktop_mac, FakeGraphics(), [], 0
        self.hand = desktop_mac.Injector(self.cg, self.released.append, lambda: self.now)

    def test_keys(self):
        code = self.mac.key_code
        # 来自 Windows 的键码：C、回车、左箭头、F5、Win、Alt、分号
        self.assertEqual([code(vk, "", "") for vk in (0x43, 0x0D, 0x25, 0x74, 0x5B, 0xA4, 0xBA, 0xE8)],
                         [0x08, 0x24, 0x7B, 0x60, 0x37, 0x3A, 0x29, None])
        # 来自 Mac、Linux 的键名和字符
        self.assertEqual([code(None, n, c) for n, c in (("a", "a"), ("A", "A"), ("exclam", "!"), ("Return", "\r"), ("??", ""))],
                         [0x00, 0x00, 0x12, 0x24, None])

    def test_command_c(self):
        for vk, down in ((0x5B, True), (0x43, True), (0x43, False), (0x5B, False), (0x43, False)):
            self.hand.key(vk, "", "", down)
        command, extra = self.mac.COMMAND, self.mac.FN | self.mac.PAD
        self.assertEqual(self.cg.posted, [("key", 0x37, True, command | extra), ("key", 8, True, command | extra),
                                          ("key", 8, False, command | extra), ("key", 0x37, False, extra)])
        self.assertEqual(len(self.released), len(self.cg.made))   # 每个事件都释放了

    def test_double_click_and_drag(self):
        self.hand.move(10, 20)
        for _ in range(2):
            self.hand.button(1, True); self.hand.button(1, False); self.now += 0.1
        self.assertEqual([e[-2][1] for e in self.cg.posted[1:]], [1, 1, 2, 2])
        self.now += 2
        self.hand.button(1, True); self.hand.move(50, 60)
        self.assertEqual(self.cg.posted[-1][:5], ("mouse", 6, 50, 60, 0))
        self.hand.key(0x10, "", "", True)
        self.hand.release_all()
        self.assertEqual([e[1:3] for e in self.cg.posted[-2:]], [(0x38, False), (2, 50)])
        self.hand.release_all()
        self.assertEqual((self.hand.keys, self.hand.buttons), (set(), []))

    def test_right_and_middle_and_wheel(self):
        self.hand.button(3, True); self.hand.button(2, True); self.hand.wheel(0, 120)
        self.assertEqual([(e[1], e[4]) for e in self.cg.posted[:2]], [(3, 1), (25, 2)])
        self.assertEqual(self.cg.posted[2][:4], ("wheel", 48, 0, 0))

    def test_method_choice(self):
        clock = [0]
        def choose(*good): return self.mac.best_method(lambda n: (n in good, ""), lambda: clock[0])
        with unittest.mock.patch.dict(self.mac._loaded, clear=True):
            self.assertEqual((choose(), choose("kit")), ("command", "command"))
            clock[0] = 61                                    # 过一会儿重试
            self.assertEqual((choose("old"), choose()), ("old", "old"))
        self.assertTrue(self.mac.looks_blank(Image.new("RGB", (900, 600), (90, 90, 90))))
        self.assertFalse(self.mac.looks_blank(Image.linear_gradient("L").convert("RGB")))
        self.assertEqual(self.mac.fit_pixels((2880, 1800), (1920, 1080)), (1728, 1080))

    def test_block_calls_back(self):
        got = []
        block = self.mac.Block(lambda _b, value, error: got.append((value, error)), 1)
        literal = self.mac.BlockLiteral.from_address(block.pointer)
        self.mac.BLOCK_CALL(literal.invoke)(block.pointer, 7, None)
        self.assertEqual((got, literal.descriptor.contents.size), ([(7, None)], 32))


@unittest.skipUnless(sys.platform == "win32" and Image, "只在 Windows 上测试")
class WindowsKeysTest(unittest.TestCase):
    def test_key_names(self):
        from desktop_windows import key_code
        self.assertEqual([key_code(65, "", ""), key_code(None, "Return", "\r"), key_code(None, "a", "a"),
                          key_code(None, "??", ""), key_code(True and None, "F5", "")], [65, 13, 65, None, 0x74])

    def test_filter(self):
        from keyboard_windows import KeyFilter
        sent, shortcuts = [], []
        keys = KeyFilter(lambda *k: sent.append(k), shortcuts.append)
        self.assertFalse(keys.handle(65, True))            # 没在看远程，放行
        keys.activate(True)
        self.assertFalse(keys.handle(65, False))           # 之前按下的键，松开归本机
        for vk in (0xA2, 0xA4, 0x32):
            self.assertTrue(keys.handle(vk, True))
        self.assertTrue(keys.handle(0x32, True))           # 按住不放不会重复切换
        self.assertEqual((shortcuts, sent), ([2], [(0xA2, True), (0xA4, True)]))
        keys.activate(False)
        self.assertTrue(keys.handle(0x32, False))          # 按下时没给本机，松开也不给
        self.assertFalse(keys.handle(0x32, True))


if __name__ == "__main__":
    unittest.main()
