"""悬浮条：极小的一条，点一下切换，拖动换位置，停在上面显示那台电脑的画面。"""
import ctypes
import sys
import tkinter as tk

from core import HEIGHTS
from viewer import NO_PICTURE
from screens import containing, from_ratio, screens, to_ratio

PER_ROW = 12
CELL, HEIGHT = 18, 14
PREVIEW = (320, 180)


def float_window(root, colour):
    """没有边框、一直在最前、不抢焦点的小窗口。"""
    window = tk.Toplevel(root, bg=colour)
    window.withdraw()
    window.title("ShibaFlip-bar")   # Mac 截屏时靠这个名字排除它
    if sys.platform == "darwin":
        # 必须在窗口显示之前设置
        root.tk.call("::tk::unsupported::MacWindowStyle", "style", window, "help", "noActivates")
    else:
        window.overrideredirect(True)
    window.attributes("-topmost", True)
    return window


def window_handle(window):
    user32 = ctypes.WinDLL("user32")
    user32.GetParent.argtypes, user32.GetParent.restype = [ctypes.c_void_p], ctypes.c_void_p
    return user32.GetParent(window.winfo_id())


def soften(window, corner):
    """Windows：不抢焦点、不进任务栏；Windows 11 上再加圆角（2 大圆角，3 小圆角）。"""
    if sys.platform != "win32":
        return
    user32, handle = ctypes.WinDLL("user32"), window_handle(window)
    user32.GetWindowLongW.argtypes = [ctypes.c_void_p, ctypes.c_int]
    user32.SetWindowLongW.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_long]
    user32.SetWindowLongW(handle, -20, user32.GetWindowLongW(handle, -20) | 0x08000000 | 0x80)
    try:
        value = ctypes.c_int(corner)
        ctypes.WinDLL("dwmapi").DwmSetWindowAttribute(ctypes.c_void_p(handle), 33, ctypes.byref(value), 4)
    except OSError:
        pass


class Preview:
    """悬停时的小画面。鼠标离开就断开，平时不占网络。"""

    def __init__(self, app, colours, font):
        self.app = app
        self.window = float_window(app.root, "black")
        self.size = tuple(app.px(v) for v in PREVIEW)
        self.canvas = tk.Canvas(self.window, bg="black", highlightthickness=0, width=self.size[0], height=self.size[1])
        self.canvas.pack()
        self.item = self.canvas.create_image(self.size[0] // 2, self.size[1] // 2)
        self.text = self.canvas.create_text(self.size[0] // 2, self.size[1] // 2, fill=colours["muted"], font=(font, 9))
        self.side = self.stream = self.photo = None
        self.canvas.bind("<Button-1>", lambda _e: self.pick())

    def show(self, side, bar, area):
        if side == self.side:
            return
        self.hide()
        self.side = side
        self.canvas.itemconfig(self.item, image="")
        stream, reason = self.app.peek(side, self.size)
        self.stream = stream
        self.canvas.itemconfig(self.text, text=reason or "…")
        # 放在悬浮条下面；下面放不下就放上面。留在同一台显示器里
        gap, (width, height) = self.app.px(4), self.size
        x = bar.winfo_x() + (bar.winfo_width() - width) // 2
        y = bar.winfo_y() + bar.winfo_height() + gap
        if y + height > area[1] + area[3]:
            y = bar.winfo_y() - height - gap
        x = max(area[0], min(x, area[0] + area[2] - width))
        self.window.geometry(f"{width}x{height}+{x}+{y}")
        self.window.deiconify()
        self.window.lift()
        soften(self.window, 2)
        self.pump(side)

    def pump(self, side):
        if self.side != side or not self.stream:
            return
        picture = self.stream.take()
        if picture:
            from PIL import ImageTk
            self.photo = ImageTk.PhotoImage(picture, master=self.window)
            self.canvas.itemconfig(self.item, image=self.photo)
            self.canvas.itemconfig(self.text, text="")
        elif self.stream.blocked:
            self.canvas.itemconfig(self.item, image="")
            self.canvas.itemconfig(self.text, text=NO_PICTURE)
        elif self.stream.state == "closed":
            self.canvas.itemconfig(self.item, image="")
            self.canvas.itemconfig(self.text, text="连接不上")
            return
        self.window.after(60, self.pump, side)

    def pick(self):
        side = self.side
        self.hide()
        if side:
            self.app.view(side)

    def hide(self):
        if self.stream:
            self.stream.stop()
        self.side = self.stream = None
        self.window.withdraw()


class Toolbar:
    def __init__(self, app, colours, font):
        self.app, self.colours, self.font = app, colours, font
        self.window = window = float_window(app.root, colours["paper"])
        self.canvas = tk.Canvas(window, bg=colours["paper"], highlightthickness=0)
        self.canvas.pack()
        self.preview = Preview(app, colours, font)
        self.menu = tk.Menu(window, tearoff=False)
        self.full, self.height = tk.BooleanVar(window), tk.IntVar(window)
        self.menu.add_checkbutton(label="全屏", variable=self.full,
                                  command=lambda: app.viewer.set_view(full=self.full.get()))
        sizes = tk.Menu(self.menu, tearoff=False)
        for value in HEIGHTS:
            sizes.add_radiobutton(label=f"{value}p" if value else "自动", value=value, variable=self.height,
                                  command=lambda: app.viewer.set_view(height=self.height.get()))
        self.menu.add_cascade(label="分辨率", menu=sizes)
        self.menu.add_command(label="下一个屏幕", command=app.viewer_next_screen)
        self.menu.add_separator()
        self.menu.add_command(label="主窗口", command=app.show)
        self.menu.add_command(label="设置", command=app.open_settings)
        self.menu.add_command(label="隐藏", command=app.toggle_toolbar)
        self.menu.add_command(label="退出", command=app.quit)
        for button in ("<Button-2>", "<Button-3>"):
            self.canvas.bind(button, self.popup)
        self.canvas.bind("<ButtonPress-1>", self.press)
        self.canvas.bind("<B1-Motion>", self.drag)
        self.canvas.bind("<ButtonRelease-1>", self.release)
        self.canvas.bind("<Motion>", self.hover)
        self.canvas.bind("<Leave>", lambda _e: self.leave())
        self.preview.canvas.bind("<Enter>", lambda _e: self.cancel())
        self.preview.canvas.bind("<Leave>", lambda _e: self.leave())
        self.start = self.timer = self.pointed = None
        self.moved = False
        self.draw()

    def draw(self):
        c, p, colours = self.canvas, self.app.px, self.colours
        sides, shown = self.app.settings.sides, self.app.shown_side
        c.delete("all")
        columns, rows = min(len(sides), PER_ROW), -(-len(sides) // PER_ROW)
        c.config(width=p(columns * CELL), height=p(rows * HEIGHT))
        self.cells = []
        for number, side in enumerate(sides):
            x, y = number % PER_ROW * CELL, number // PER_ROW * HEIGHT
            box, active = (p(x), p(y), p(x + CELL), p(y + HEIGHT)), side == shown
            if active:
                c.create_rectangle(*box, fill=colours["ink"], outline="")
            c.create_text(p(x + CELL / 2), p(y + HEIGHT / 2), text=side, font=(self.font, 7),
                          fill=colours["paper"] if active else colours["ink"])
            self.cells.append((box, side))
        if self.app.watched_by:   # 有人正在操作这台电脑：底边一条线
            c.create_line(0, p(rows * HEIGHT) - 1, p(columns * CELL), p(rows * HEIGHT) - 1, fill="#D03030", width=p(2))
        self.window.update_idletasks()

    def areas(self):
        return screens() or [(0, 0, self.window.winfo_screenwidth(), self.window.winfo_screenheight())]

    def show(self):
        window, saved = self.window, self.app.settings.toolbar
        width, height = window.winfo_reqwidth(), window.winfo_reqheight()
        # 留在原来那台显示器上，位置按共用的比例算；拔掉显示器后会回到看得见的地方
        area = containing(self.areas(), (saved["x"] or 0) + width // 2, (saved["y"] or 0) + height // 2)
        place = self.app.settings.place or (0.5, 0)
        x, y = from_ratio(area, (width, height), place[0], place[1])
        window.geometry(f"{width}x{height}+{x}+{y}")
        window.deiconify()
        window.lift()
        soften(window, 3)

    def hide(self):
        self.leave(0)
        self.window.withdraw()

    def hide_from_capture(self, hidden):
        if sys.platform == "win32":
            from desktop_windows import hide_from_capture
            for window in (self.window, self.preview.window):
                hide_from_capture(window_handle(window), hidden)

    def side_at(self, event):
        for (x1, y1, x2, y2), side in self.cells:
            if x1 <= event.x < x2 and y1 <= event.y < y2:
                return side
        return None

    # ---- 悬停 ----
    def cancel(self):
        if self.timer:
            self.window.after_cancel(self.timer)
            self.timer = None

    def hover(self, event):
        side = self.side_at(event)
        if side == self.pointed:
            if side == self.preview.side:
                self.cancel()
            return
        self.pointed = side
        self.cancel()
        if side and not self.start:
            # 已经在看别的小画面时，换得快一点
            self.timer = self.window.after(80 if self.preview.side else 250, self.reveal, side)

    def reveal(self, side):
        self.timer = None
        if side == self.app.shown_side:   # 眼前就是它，不用再看小画面
            self.preview.hide()
            return
        area = containing(self.areas(), self.window.winfo_x(), self.window.winfo_y())
        self.preview.show(side, self.window, area)

    def leave(self, delay=200):
        """稍等一下再收起，让鼠标来得及移到小画面上。"""
        self.pointed = None
        self.cancel()
        if delay:
            self.timer = self.window.after(delay, self.preview.hide)
        else:
            self.preview.hide()

    # ---- 点击和拖动 ----
    def popup(self, event):
        self.leave(0)
        view = self.app.settings.view
        self.full.set(view["full"])
        self.height.set(view["height"])
        try:
            self.menu.tk_popup(event.x_root, event.y_root)
        finally:
            self.menu.grab_release()

    def press(self, event):
        self.leave(0)
        self.start = (event.x_root, event.y_root, self.window.winfo_x(), self.window.winfo_y())
        self.moved = False

    def drag(self, event):
        if not self.start:
            return
        dx, dy = event.x_root - self.start[0], event.y_root - self.start[1]
        if self.moved or abs(dx) + abs(dy) > self.app.px(5):  # 手抖一点点仍算点击
            self.moved = True
            self.window.geometry(f"+{self.start[2] + dx}+{self.start[3] + dy}")

    def release(self, event):
        if not self.start:
            return
        self.start = None
        if self.moved:
            x, y = self.window.winfo_x(), self.window.winfo_y()
            size = self.window.winfo_width(), self.window.winfo_height()
            area = containing(self.areas(), x + size[0] // 2, y + size[1] // 2)
            self.app.settings.toolbar.update(x=x, y=y)
            self.app.toolbar_moved(*to_ratio(area, size, x, y))
        else:
            side = self.side_at(event)
            if side:
                self.app.go(side)
