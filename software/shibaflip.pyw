"""ShibaFlip 桌面软件，支持 Windows、Mac、Linux。双击运行，每台电脑都要装。

不打开窗口、直接切换：  python shibaflip.pyw --switch B
"""
import argparse
import queue
import sys
import threading
import tkinter as tk
from tkinter import messagebox, ttk

import control
import hotkeys
from core import Settings, Switcher, is_side, side_id
from device import DeviceLink
from host import Host, make_desktop
from lan import MIN_CODE, Lan, local_addresses
from link import new_code, strong, supported, tidy_code
from monitors import INPUT_NAMES, input_name, make_controller
from toolbar import Toolbar
from viewer import Stream, ViewWindow

# 极简：只用黑、白、灰。深色表示"这台电脑"和主要按钮
PAPER, SOFT, INK, MUTED = "#FFFFFF", "#F3F3F3", "#1A1A1A", "#767676"
MAC = sys.platform == "darwin"
FONT = {"win32": "Microsoft YaHei UI", "darwin": "PingFang SC"}.get(sys.platform, "Noto Sans CJK SC")
KEEP = "不切换"


def round_rect(canvas, x1, y1, x2, y2, r, **options):
    points = (x1 + r, y1, x1 + r, y1, x2 - r, y1, x2 - r, y1, x2, y1, x2, y1 + r,
              x2, y1 + r, x2, y2 - r, x2, y2 - r, x2, y2, x2 - r, y2, x2 - r, y2,
              x1 + r, y2, x1 + r, y2, x1, y2, x1, y2 - r, x1, y2 - r, x1, y1 + r,
              x1, y1 + r, x1, y1)
    return canvas.create_polygon(points, smooth=True, **options)


def wheel_steps(event):
    """各系统的滚轮数值不同，统一成向下为正的格数。"""
    if event.num in (4, 5):
        return 1 if event.num == 5 else -1
    return -event.delta if MAC else -event.delta // 120


def bind_wheel(window, handler):
    for name in ("<MouseWheel>", "<Button-4>", "<Button-5>"):
        window.bind(name, handler)


class App:
    bind_wheel, font = staticmethod(bind_wheel), FONT

    def __init__(self, root):
        self.root = root
        if MAC:
            root.tk.call("tk", "scaling", 96 / 72)  # 让字和卡片的比例与 Windows 一致
        self.scale = root.winfo_fpixels("1i") / 96
        self.events = queue.Queue()  # 后台线程只往这里放消息，界面由主线程更新
        self.settings = Settings()
        self.monitors = make_controller()
        self.device = DeviceLink(lambda name, data: self.events.put((name, data)))
        self.switcher = Switcher(self.settings, self.monitors, self.device)
        self.busy = False
        self.scanned = []
        self.window = self.collect = None
        self.places = {}          # {电脑代号: (IP, 远程端口)}，来自局域网
        self.host, self.watched_by = None, 0

        root.title("ShibaFlip")
        root.configure(bg=PAPER)
        root.resizable(False, False)
        header = tk.Frame(root, bg=PAPER)
        header.pack(fill="x", padx=self.px(24), pady=(self.px(18), self.px(10)))
        tk.Button(header, text="设置", command=self.open_settings, relief="flat", bg=PAPER, fg=MUTED,
                  activebackground=PAPER, cursor="hand2", font=(FONT, 11)).pack(side="right")
        tk.Button(header, text="悬浮条", command=self.toggle_toolbar, relief="flat", bg=PAPER, fg=MUTED,
                  activebackground=PAPER, cursor="hand2", font=(FONT, 11)).pack(side="right")
        area = tk.Frame(root, bg=PAPER)
        area.pack()
        self.canvas = tk.Canvas(area, bg=PAPER, highlightthickness=0)
        self.canvas.pack(side="left")
        self.scrollbar = ttk.Scrollbar(area, command=self.canvas.yview)
        self.canvas.config(yscrollcommand=self.scrollbar.set)
        self.status = tk.Label(root, text="", bg=PAPER, fg=MUTED, font=(FONT, 10),
                               wraplength=self.px(372))
        self.status.pack(pady=(self.px(10), self.px(18)))
        self.draw()
        for number in range(1, 10):
            root.bind(f"<Key-{number}>", lambda _e, s=side_id(number - 1): self.go(s))
        bind_wheel(root, self.wheel)
        root.protocol("WM_DELETE_WINDOW", self.close)

        self.device.start()
        hotkeys.start(lambda number: self.events.put(("hotkey", number)),
                      lambda text: self.events.put(("message", text)))
        self.control = None
        try:
            self.control = control.Control(lambda name, data: self.events.put((name, data)))
            self.control.start()
        except OSError:
            pass  # 端口被别的软件占用，只影响命令行切换
        self.viewer = ViewWindow(self)
        self.toolbar = Toolbar(self, {"paper": PAPER, "ink": INK, "muted": MUTED}, FONT)
        if self.settings.toolbar["show"]:
            self.toolbar.show()
        self.start_lan()
        self.scan()
        self.pump()

    def px(self, value):
        return round(value * self.scale)

    def draw(self):
        """每行最多四张卡片；超过三行时可以滚动。"""
        c, p = self.canvas, self.px
        c.delete("all")
        sides, gap = self.settings.sides, 12
        columns = min(len(sides), 4)
        rows = -(-len(sides) // columns)
        card = {2: 180, 3: 150, 4: 130}[columns]
        height = 130 if rows == 1 else 116
        width, total = 48 + columns * (card + gap) - gap, rows * (height + gap) - gap + 4
        c.config(width=p(width), height=p(min(total, 3 * (116 + gap) + 4)), scrollregion=(0, 0, p(width), p(total)))
        self.scrollable = rows > 3
        if self.scrollable:
            self.scrollbar.pack(side="right", fill="y")
        else:
            self.scrollbar.pack_forget()
            c.yview_moveto(0)
        for number, side in enumerate(sides):
            x, y = 24 + number % columns * (card + gap), 2 + number // columns * (height + gap)
            active = side == self.settings.this_pc
            tag = f"card{side}"
            round_rect(c, p(x), p(y), p(x + card), p(y + height), p(24),
                       fill=INK if active else SOFT, outline="", tags=tag)
            colour, middle = "#FFFFFF" if active else INK, p(x + card / 2)
            c.create_text(middle, p(y + height * 0.4), text=side, fill=colour,
                          font=(FONT, 28 if rows == 1 else 22), tags=tag)
            c.create_text(middle, p(y + height * 0.72), text=self.settings.name(side),
                          fill="#FFFFFF" if active else MUTED, font=(FONT, 10), width=p(card - 16), tags=tag)
            c.tag_bind(tag, "<Button-1>", lambda _e, s=side: self.go(s))
            self.pointer(tag)

    def wheel(self, event):
        if self.scrollable and event.widget.winfo_toplevel() is self.root:
            self.canvas.yview_scroll(wheel_steps(event), "units")

    def pointer(self, tag):
        self.canvas.tag_bind(tag, "<Enter>", lambda _e: self.canvas.config(cursor="hand2"))
        self.canvas.tag_bind(tag, "<Leave>", lambda _e: self.canvas.config(cursor=""))

    def toggle_toolbar(self):
        shown = self.settings.toolbar["show"] = not self.settings.toolbar["show"]
        if shown:
            self.toolbar.show()
        else:
            self.toolbar.hide()
            self.show()  # 两个都看不见的话，就没有地方可以点了
        self.save_settings()

    def toolbar_moved(self, x, y):
        self.settings.move_place(x, y)
        self.save_settings()
        if self.switcher.lan:
            self.switcher.lan.share_place(self.settings.place)
        self.toolbar.show()  # 拖出屏幕的部分收回来，和其他电脑保持一致

    def show(self):
        self.root.deiconify()
        self.root.lift()

    def save_settings(self):
        try:
            self.settings.save()
        except OSError as error:
            self.say(f"设置保存失败：{error}")

    def say(self, text):
        self.status.config(text=text)

    def start_lan(self):
        if self.switcher.lan:
            self.switcher.lan.stop()
            self.switcher.lan = None
        if self.host:
            self.host.stop()
            self.host = None
        self.places = {}
        desktop = make_desktop() if self.settings.remote else None
        if desktop and supported() and strong(self.settings.lan_code):
            try:
                self.host = Host(self.settings.lan_code, desktop, lambda name, data: self.events.put((name, data)))
                self.host.start()
                check = getattr(desktop, "permission_problem", None)
                problem = check() if check else ""
                if problem:
                    self.events.put(("notice", problem))
            except OSError as error:
                self.say(f"远程没有启动：{error}")
        if self.settings.lan_code:
            try:
                self.switcher.lan = Lan(self.settings.lan_code,
                                        lambda name, data: self.events.put((name, data)))
                self.switcher.lan.place = self.settings.place
                self.switcher.lan.side = self.settings.this_pc
                self.switcher.lan.remote_port = self.host.port if self.host else 0
                self.switcher.lan.start()
            except OSError as error:
                self.say(f"局域网联动没有启动：{error}")

    @property
    def shown_side(self):
        """眼前显示的是哪台电脑：正在看远程时是对方，否则是本机。"""
        return self.viewer.side or self.settings.this_pc

    def viewing_changed(self):
        self.toolbar.draw()

    def why_not(self, side):
        """不能看那台电脑的原因；可以看时返回空字符串。"""
        if not supported():
            return "需要 Python 3.13"
        try:
            import PIL.ImageTk  # noqa: F401
        except ImportError:
            return "需要安装 pillow"
        if not strong(self.settings.lan_code):
            return "请在设置里生成配对码"
        if side not in self.places:
            return "离线"
        return "" if self.places[side][1] else "对方没有允许远程"

    def peek(self, side, size):
        reason = "本机" if side == self.settings.this_pc else self.why_not(side)
        if reason:
            return None, reason
        stream = Stream(self.places[side], self.settings.lan_code, "peek", list(size), 5)
        stream.start()
        return stream, ""

    def view(self, side):
        """全屏或窗口显示那台电脑，并用本机键鼠操作它。"""
        if side == self.settings.this_pc:
            self.viewer.close()
            return
        reason = self.why_not(side)
        if reason:
            self.say(f"{self.settings.name(side)}：{reason}")
        elif side != self.viewer.side:
            self.viewer.show(side, self.places[side], self.settings.lan_code)
            self.toolbar.draw()

    def viewer_next_screen(self):
        self.viewer.next_screen()

    def go(self, side):
        """点击或快捷键：给它设过显示器接口，或接着盒子，就真的切过去；否则看远程画面。"""
        if side == self.settings.this_pc and self.viewer.open:
            self.viewer.close()
        elif self.settings.targets(side) or (self.device.connected and side in self.switcher.power):
            self.viewer.close()
            self.flip(side)
        elif side != self.settings.this_pc:
            self.view(side)

    def flip(self, target, relay=True):
        # 从"另一台"把画面拉回来，有些显示器也支持，所以点当前卡片也照样执行
        if self.busy:
            return
        if target not in self.settings.sides:
            self.say(f"设置里只有 {self.settings.count} 台电脑，还没有添加 {target}")
            return
        self.busy = True
        self.say("正在切换…")

        def work():
            try:
                result = self.switcher.flip(target, relay)
            except Exception as error:  # 后台线程出错也要让用户看到
                result = f"切换失败：{error}"
            self.events.put(("done", result))

        threading.Thread(target=work, daemon=True).start()

    def scan(self):
        def work():
            try:
                self.events.put(("monitors", self.monitors.scan()))
            except Exception as error:
                self.events.put(("message", f"读取显示器失败：{error}"))

        threading.Thread(target=work, daemon=True).start()

    def pump(self):
        while not self.events.empty():
            self.handle(*self.events.get())
        self.root.after(50, self.pump)

    def handle(self, name, data):
        if name in ("flip", "request"):
            self.flip(data)
        elif name == "hotkey":
            if data == "full":
                self.viewer.set_view(full=not self.settings.view["full"])
            elif data:
                if side_id(data - 1) in self.settings.sides:
                    self.go(side_id(data - 1))
            else:
                self.toggle_toolbar()
        elif name == "show":
            self.show()
        elif name == "lan_flip":
            self.flip(data, relay=False)
        elif name == "sides":
            if self.settings.this_pc in data:
                self.say(f"局域网里还有一台也设成了 {self.settings.this_pc}，请在设置里改掉一台")
            self.places = data
        elif name == "viewers":
            operating, watching = data
            self.toolbar.hide_from_capture(watching > 0)
            if operating != self.watched_by:
                self.watched_by = operating
                self.toolbar.draw()
                self.say("有电脑正在操作本机" if operating else "")
        elif name == "place":
            if self.settings.accept_place(data):
                if self.switcher.lan:
                    self.switcher.lan.place = self.settings.place
                self.save_settings()
                if self.settings.toolbar["show"] and not self.toolbar.start:  # 正在拖动时不打扰
                    self.toolbar.show()
        elif name == "peers":
            self.say(f"局域网里有 {data} 台电脑在联动" if data else "局域网里暂时没有其他电脑")
        elif name == "done":
            self.busy = False
            self.say(data)
        elif name == "notice":
            self.show()
            messagebox.showinfo("ShibaFlip", data, parent=self.root)
        elif name == "message":
            self.say(data)
        elif name == "connected":
            self.say("盒子已连接")
        elif name == "disconnected":
            self.say("盒子不在这台电脑上（可能已切走）")
        elif name == "error":
            self.say("目标电脑没有通电或没接线" if data == "NOPOWER" else f"盒子报错：{data}")
        elif name == "state":
            active, self.switcher.power = data
            # 能和盒子说话的，一定是当前接通的那台，所以可以自动认出自己是哪一台
            if active != self.settings.this_pc:
                self.settings.this_pc = active
                self.settings.count = max(self.settings.count, "ABCDEF".index(active) + 1)
                self.save_settings()
                self.draw()
                self.toolbar.draw()
                if self.switcher.lan:
                    self.switcher.lan.side = active
                    self.switcher.lan.hello()
        elif name == "monitors":
            self.scanned = data
            usable = sum(m.supported for m in data)
            if not self.device.connected:
                self.say(f"找到 {usable} 台可切换的显示器" if usable else
                         "没有可切换的显示器，请打开它的 DDC/CI")
            if self.window and self.window.winfo_exists():
                self.build_settings(self.collect())

    def open_settings(self):
        if self.window and self.window.winfo_exists():
            self.window.lift()
            return
        s = self.settings
        self.build_settings({"this_pc": s.this_pc, "count": s.count, "names": dict(s.names), "lan_code": s.lan_code, "remote": s.remote,
                             "inputs": {key: dict(value) for key, value in s.inputs.items()}})

    def build_settings(self, draft):
        """每行一台电脑，每列一台显示器。draft 是还没保存的内容，增减电脑时不会丢。"""
        if self.window and self.window.winfo_exists():
            self.window.destroy()
        p = self.px
        window = self.window = tk.Toplevel(self.root, bg=PAPER, padx=p(24), pady=p(20))
        window.title("设置")
        window.resizable(False, False)
        if self.root.state() == "normal":  # 主窗口隐藏时，附属窗口也会跟着看不见
            window.transient(self.root)

        def label(parent, text, **options):
            return tk.Label(parent, text=text, bg=PAPER, fg=options.pop("fg", INK), font=(FONT, 10),
                            justify="left", **options)

        def button(parent, text, command, **options):
            return tk.Button(parent, text=text, command=command, relief="flat", bg=options.pop("bg", SOFT),
                             fg=options.pop("fg", INK), font=(FONT, 10), padx=p(12), pady=p(4), **options)

        usable = [m for m in self.scanned if m.supported]
        # 电脑很多时，中间的表格可以滚动
        area = tk.Frame(window, bg=PAPER)
        area.pack(fill="x", pady=p(8))
        canvas = tk.Canvas(area, bg=PAPER, highlightthickness=0)
        canvas.pack(side="left")
        table = tk.Frame(canvas, bg=PAPER)
        canvas.create_window(0, 0, window=table, anchor="nw")
        label(table, "本机", fg=MUTED).grid(row=0, column=0, sticky="w", padx=(0, p(8)))
        label(table, "名称", fg=MUTED).grid(row=0, column=1, sticky="w")
        for column, monitor in enumerate(usable, 2):
            label(table, f"{monitor.name} 接口", fg=MUTED, wraplength=p(150)).grid(row=0, column=column, sticky="w")

        this_pc = tk.StringVar(value=draft["this_pc"])
        names, choices = {}, {}
        for row in range(1, draft["count"] + 1):
            side = side_id(row - 1)
            tk.Radiobutton(table, text=side, value=side, variable=this_pc, bg=PAPER, fg=INK,
                           activebackground=PAPER, font=(FONT, 10)).grid(row=row, column=0, sticky="w", padx=(0, p(8)))
            names[side] = tk.StringVar(value=draft["names"].get(side) or f"电脑 {side}")
            ttk.Entry(table, textvariable=names[side], width=16).grid(row=row, column=1, padx=(0, p(12)), pady=p(4))
            for column, monitor in enumerate(usable, 2):
                saved = draft["inputs"].get(monitor.key, {})
                options = sorted(set(monitor.inputs or INPUT_NAMES) | {monitor.current} | set(saved.values()))
                texts = {input_name(v): v for v in options}
                value = saved.get(side)
                if not saved and side == draft["this_pc"]:
                    value = monitor.current
                variable = tk.StringVar(value=KEEP if value is None else input_name(value))
                ttk.Combobox(table, textvariable=variable, values=[KEEP, *texts], width=18,
                             state="readonly").grid(row=row, column=column, padx=(0, p(12)))
                choices[monitor.key, side] = (variable, texts)
        table.update_idletasks()
        width, height = table.winfo_reqwidth(), table.winfo_reqheight()
        canvas.config(width=width, height=min(height, p(300)), scrollregion=(0, 0, width, height))
        if height > p(300):
            bar = ttk.Scrollbar(area, command=canvas.yview)
            bar.pack(side="right", fill="y")
            canvas.config(yscrollcommand=bar.set)
            canvas.yview_moveto(draft.get("scroll", 0))
            bind_wheel(window, lambda e: canvas.yview_scroll(wheel_steps(e), "units"))

        def collect():
            """把窗口里填的内容收回来。"""
            inputs = {key: dict(value) for key, value in draft["inputs"].items()}
            for (key, side), (variable, texts) in choices.items():
                sides = inputs.setdefault(key, {})
                sides.pop(side, None)
                if variable.get() != KEEP:
                    sides[side] = texts[variable.get()]
            return {"this_pc": this_pc.get(), "count": draft["count"], "inputs": inputs, "lan_code": tidy_code(lan_code.get()),
                    "remote": remote.get(),
                    "names": draft["names"] | {side: v.get().strip() for side, v in names.items()}}

        def resize(step):
            changed = collect()
            changed["count"] = max(2, changed["count"] + step)
            for side in [s for s in changed["names"] if step < 0 and s == side_id(changed["count"])]:
                del changed["names"][side]
            for value in changed["inputs"].values():
                if step < 0:
                    value.pop(side_id(changed["count"]), None)
            if changed["this_pc"] not in [side_id(i) for i in range(changed["count"])]:
                changed["this_pc"] = "A"
            changed["scroll"] = 1
            self.build_settings(changed)

        self.collect = collect
        unusable = len(self.scanned) - len(usable)
        if not usable or unusable:
            label(window, "没有可切换的显示器，请打开它的 DDC/CI" if not usable else
                  f"另有 {unusable} 台显示器没有打开 DDC/CI", fg=MUTED).pack(anchor="w")
        tools = tk.Frame(window, bg=PAPER)
        tools.pack(fill="x", pady=p(6))
        button(tools, "＋", lambda: resize(1)).pack(side="left")
        button(tools, "－", lambda: resize(-1),
               state="normal" if draft["count"] > 2 else "disabled").pack(side="left", padx=p(8))
        button(tools, "刷新显示器", self.scan).pack(side="left")

        lan = tk.Frame(window, bg=PAPER)
        lan.pack(fill="x", pady=(p(12), 0))
        lan_code = tk.StringVar(value=draft["lan_code"])
        label(lan, "配对码").pack(side="left")
        ttk.Entry(lan, textvariable=lan_code, width=32).pack(side="left", padx=p(12))
        button(lan, "生成", lambda: lan_code.set(new_code())).pack(side="left")
        remote = tk.BooleanVar(value=draft["remote"])
        tk.Checkbutton(window, text="允许配对的电脑看到并操作本机", variable=remote, bg=PAPER, fg=INK,
                       activebackground=PAPER, font=(FONT, 10)).pack(anchor="w", pady=(p(8), 0))
        hint = label(window, "在一台上生成，抄到其他电脑", fg=MUTED)
        hint.pack(anchor="w", pady=p(4))

        def save():
            result = collect()
            if result["lan_code"] and len(result["lan_code"]) < MIN_CODE:
                hint.config(text=f"配对码至少要 {MIN_CODE} 位", fg=INK)
                return
            if result["remote"] and not strong(result["lan_code"]):
                hint.config(text="允许远程时，配对码要用“生成”的", fg=INK)
                return
            if result["remote"] and not (supported() and make_desktop()):
                hint.config(text="这台电脑还不能被远程：需要 Windows 或 Mac、Python 3.13 和 pillow", fg=INK)
                return
            restart_lan = any(result[k] != getattr(self.settings, k) for k in ("lan_code", "remote", "this_pc"))
            for key, value in result.items():
                setattr(self.settings, key, value)
            try:
                self.settings.save()
                self.say("设置已保存")
            except OSError as error:
                self.say(f"设置保存失败：{error}")
            if restart_lan:
                self.start_lan()
            self.draw()
            self.toolbar.draw()
            if self.settings.toolbar["show"]:
                self.toolbar.show()
            window.destroy()

        # Mac 的按钮不能改底色，白字会看不见
        button(window, "保存", save, bg=INK, fg=INK if MAC else "white").pack(anchor="e", pady=(p(10), 0))

    def close(self):
        """关掉主窗口时，悬浮条还在就继续运行。"""
        if self.settings.toolbar["show"]:
            self.root.withdraw()
        else:
            self.quit()

    def quit(self):
        self.viewer.close()
        if self.host:
            self.host.stop()
        if self.control:
            self.control.stop()
        self.device.stop()
        if self.switcher.lan:
            self.switcher.lan.stop()
        self.root.destroy()


def switch_once(target):
    """命令行切换。软件开着就交给它，没开就自己切。"""
    if control.ask(f"FLIP {target}"):
        return "已交给正在运行的 ShibaFlip"
    settings = Settings()
    if target not in settings.sides:
        return f"设置里还没有电脑 {target}"
    switcher = Switcher(settings, make_controller())
    if settings.lan_code:
        switcher.lan = Lan(settings.lan_code, lambda name, data: None)
        switcher.lan.sources = local_addresses()
    return switcher.flip(target)


def main():
    parser = argparse.ArgumentParser(description="ShibaFlip")
    parser.add_argument("--switch", metavar="电脑代号", type=str.upper, help="直接切换到某台电脑，例如 B")
    target = parser.parse_args().switch
    if target:
        if not is_side(target):
            parser.error("电脑代号要写成 A、B、C 这样的字母")
        text = switch_once(target)
        if sys.stdout:  # 用 pythonw 运行时没有输出窗口
            print(text)
        return
    if control.ask("SHOW"):
        return  # 已经开着了
    if sys.platform == "win32":
        import ctypes
        try:
            ctypes.WinDLL("shcore").SetProcessDpiAwareness(1)
        except OSError:
            pass
    root = tk.Tk()
    App(root)
    root.mainloop()


if __name__ == "__main__":
    main()
