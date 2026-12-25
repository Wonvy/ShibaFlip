"""观看的一方：接收画面，并把本机的键鼠操作送过去。"""
import io
import json
import struct
import sys
import threading
import tkinter as tk

from link import Channel, connect
from screens import containing

FRAME = struct.Struct(">HHHH")
NO_PICTURE = "对方锁屏了，或没有录屏权限"
WINDOWS = sys.platform == "win32"


class Stream(threading.Thread):
    """收画面。界面线程用 take() 取最新的一帧；state 是 connecting、live、closed。"""

    def __init__(self, address, code, mode, size, fps):
        super().__init__(daemon=True)
        self.address, self.code = address, code
        self.first = {"mode": mode, "size": size, "fps": fps}
        self.channel, self.picture, self.changed = None, None, False
        self.state, self.stopping = "connecting", False
        self.screen, self.screens = 0, 1
        self.blocked = False      # 对方截不了屏
        self.lock = threading.Lock()

    def run(self):
        try:
            sock = connect(*self.address, self.code)
            self.channel = Channel(sock, 64 * 1024 * 1024)
            if self.stopping:
                self.channel.close()
            self.send(**self.first)
            self.channel.run(self.on_message)
        except (OSError, ValueError):
            pass
        self.state = "closed"

    def send(self, **message):
        if self.channel:
            self.channel.send(b"J", json.dumps(message).encode())

    def on_message(self, kind, payload):
        from PIL import Image
        if kind == b"J":
            message = json.loads(payload)
            if message.get("blocked"):
                self.blocked = True
            else:
                self.screen, self.screens = int(message["screen"]), int(message["screens"])
        elif kind == b"F":
            width, height, x, y = FRAME.unpack_from(payload)
            part = Image.open(io.BytesIO(payload[FRAME.size:]), formats=("JPEG",))
            part.load()
            with self.lock:
                if self.picture is None or self.picture.size != (width, height):
                    self.picture = Image.new("RGB", (width, height))
                self.picture.paste(part, (x, y))
                self.changed, self.blocked = True, False
            self.state = "live"
            self.channel.send(b"A")

    def take(self):
        """有新画面时返回它的一份副本，否则返回 None。"""
        with self.lock:
            if not self.changed:
                return None
            self.changed = False
            return self.picture.copy()

    def stop(self):
        self.stopping = True
        if self.channel:
            self.channel.close()


def place_picture(picture, window):
    """画面在窗口里等比例居中，返回 (左, 上, 宽, 高)。"""
    scale = min(window[0] / picture[0], window[1] / picture[1])
    width, height = max(1, round(picture[0] * scale)), max(1, round(picture[1] * scale))
    return (window[0] - width) // 2, (window[1] - height) // 2, width, height


def wanted_size(window, height):
    """向对方要多大的画面。height 为 0 时跟着窗口走。"""
    return [round(height * 16 / 9) if height else window[0], height or window[1]]


class ViewWindow:
    def __init__(self, app):
        self.app, root = app, app.root
        self.window = window = tk.Toplevel(root, bg="black")
        window.withdraw()
        window.title("ShibaFlip")
        self.canvas = tk.Canvas(window, bg="black", highlightthickness=0, takefocus=True)
        self.canvas.pack(fill="both", expand=True)
        self.item = self.canvas.create_image(0, 0, anchor="nw")
        self.text = self.canvas.create_text(0, 0, fill="#767676", font=(app.font, 11))
        self.stream = self.side = self.photo = self.last = None
        self.box, self.held, self.pointer, self.asked = (0, 0, 1, 1), {}, None, None
        self.hook = None
        if WINDOWS:
            from keyboard_windows import KeyboardHook
            self.hook = KeyboardHook(self.hook_key, lambda number: app.events.put(("hotkey", number)))
            self.hook.start()
        window.protocol("WM_DELETE_WINDOW", self.close)
        window.bind("<Configure>", self.resized)
        window.bind("<FocusIn>", lambda _e: self.focus(True))
        window.bind("<FocusOut>", lambda _e: self.focus(False))
        window.bind("<KeyPress>", lambda e: self.key(e, True))
        window.bind("<KeyRelease>", lambda e: self.key(e, False))
        self.canvas.bind("<Motion>", self.move)
        for number in (1, 2, 3):
            # Mac 上 2 是右键、3 是中键，和其他系统相反
            other = {2: 3, 3: 2}.get(number, 1) if sys.platform == "darwin" else number
            self.canvas.bind(f"<ButtonPress-{number}>", lambda e, n=other: self.button(e, n, True))
            self.canvas.bind(f"<ButtonRelease-{number}>", lambda e, n=other: self.button(e, n, False))
            self.canvas.bind(f"<B{number}-Motion>", self.move)
        app.bind_wheel(self.canvas, self.wheel)
        self.canvas.bind("<Shift-MouseWheel>", lambda e: self.wheel(e, True))

    @property
    def open(self):
        return self.side is not None

    def show(self, side, address, code):
        """切到另一台电脑。窗口不关，只换画面，所以切换很快。"""
        first = not self.open
        self.release()
        if self.stream:
            self.stream.stop()
        self.side, self.last = side, None
        self.window.title(self.app.settings.name(side))
        if first:
            self.arrange()
        self.window.update_idletasks()
        size = self.window_size()
        self.asked = wanted_size(size, self.app.settings.view["height"])
        self.stream = Stream(address, code, "view", self.asked, 60)
        self.stream.start()
        self.canvas.itemconfig(self.item, image="")
        self.message("正在连接…")
        self.window.lift()
        self.window.focus_force()
        self.canvas.focus_set()
        if first:
            self.pump()

    def window_size(self):
        return max(64, self.window.winfo_width()), max(64, self.window.winfo_height())

    def arrange(self):
        """出现在悬浮条所在的那台显示器上。"""
        full, bar = self.app.settings.view["full"], self.app.toolbar
        x, y, width, height = containing(bar.areas(), bar.window.winfo_x(), bar.window.winfo_y())
        self.window.attributes("-fullscreen", False)
        w, h = width * 2 // 3, height * 2 // 3
        self.window.geometry(f"{w}x{h}+{x + (width - w) // 2}+{y + (height - h) // 2}")
        self.window.deiconify()
        self.window.update_idletasks()
        self.window.attributes("-fullscreen", full)
        self.window.update()
        if WINDOWS:
            self.disable_ime()
        bar.window.lift()

    def disable_ime(self):
        """本机的输入法会截住按键，所以关掉，打字由对方的输入法处理。"""
        import ctypes
        associate = ctypes.WinDLL("imm32").ImmAssociateContextEx
        associate.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint]
        for widget in (self.window, self.canvas):
            associate(widget.winfo_id(), None, 0)

    def set_view(self, height=None, full=None):
        view = self.app.settings.view
        if height is not None:
            view["height"] = height
        if full is not None:
            view["full"] = full
        self.app.save_settings()
        if self.open:
            if full is not None:
                self.arrange()
                self.window.focus_force()
            self.ask_size()

    def ask_size(self):
        size = wanted_size(self.window_size(), self.app.settings.view["height"])
        if self.stream and size != self.asked:
            self.asked = size
            self.stream.send(size=size)

    def next_screen(self):
        if self.stream and self.stream.screens > 1:
            self.stream.send(screen=(self.stream.screen + 1) % self.stream.screens)

    def message(self, text):
        width, height = self.window_size()
        self.canvas.coords(self.text, width // 2, height // 2)
        self.canvas.itemconfig(self.text, text=text)

    def resized(self, event):
        if event.widget is self.window and self.open:
            self.draw()
            if getattr(self, "timer", None):
                self.window.after_cancel(self.timer)
            self.timer = self.window.after(200, self.ask_size)   # 拖动边框时别一直请求

    def pump(self):
        if not self.open:
            return
        picture = self.stream.take()
        if picture:
            self.last = picture
            self.message("")
            self.draw()
        elif self.stream.blocked:
            self.message(NO_PICTURE)
        if self.pointer:
            self.stream.send(m=self.pointer)
            self.pointer = None
        if self.stream.state == "closed":
            self.app.say("远程画面已断开")
            self.close()
            return
        self.window.after(8, self.pump)

    def draw(self):
        if not self.last:
            return
        from PIL import Image, ImageTk
        self.box = x, y, width, height = place_picture(self.last.size, self.window_size())
        picture = self.last if self.last.size == (width, height) else self.last.resize((width, height), Image.BILINEAR)
        if self.photo and (self.photo.width(), self.photo.height()) == picture.size:
            self.photo.paste(picture)
        else:
            self.photo = ImageTk.PhotoImage(picture, master=self.window)
        self.canvas.itemconfig(self.item, image=self.photo)
        self.canvas.coords(self.item, x, y)

    # ---- 键鼠 ----
    def spot(self, event):
        x, y, width, height = self.box
        return [min(1, max(0, (event.x - x) / max(1, width - 1))), min(1, max(0, (event.y - y) / max(1, height - 1)))]

    def move(self, event):
        self.pointer = self.spot(event)   # 由 pump 统一发送，鼠标再快也不会堆积

    def button(self, event, number, down):
        self.canvas.focus_set()
        if self.stream:
            self.pointer = None
            self.stream.send(m=self.spot(event), b=[number, down])

    def wheel(self, event, sideways=False):
        if self.stream:
            if event.num in (4, 5):
                amount = 120 if event.num == 4 else -120
            else:
                amount = event.delta * (1 if WINDOWS else 40)
            self.stream.send(w=[-amount, 0] if sideways else [0, amount])

    def hook_key(self, vk, down):
        """来自键盘接管线程。Channel.send 可以在任何线程调用。"""
        stream = self.stream
        if stream:
            stream.send(k=[vk, "", "", down])

    def key(self, event, down):
        if self.hook or not self.stream:
            return
        if down:
            self.held[event.keycode] = (event.keysym, event.char)
        name, char = self.held.get(event.keycode, (event.keysym, event.char)) if down else \
            self.held.pop(event.keycode, (event.keysym, event.char))
        # 按着 Ctrl 时 char 是控制字符，改用键名里的字母
        if len(char) != 1 or not char.isprintable():
            char = name if len(name) == 1 else ""
        self.stream.send(k=[None, name, char, down])

    def focus(self, on):
        if self.hook:
            self.hook.filter.activate(on and self.open)
        if not on:
            self.release()

    def release(self):
        self.held.clear()
        if self.hook:
            self.hook.filter.down.clear()
        if self.stream:
            self.stream.send(release=True)

    def close(self):
        if not self.open:
            return
        self.release()
        self.side = None
        if self.hook:
            self.hook.filter.activate(False)
        self.stream.stop()
        self.stream = self.last = None
        self.window.attributes("-fullscreen", False)
        self.window.withdraw()
        self.app.viewing_changed()
