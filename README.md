# ShibaFlip

在多台电脑之间快速切换屏幕、键盘和鼠标。免费、开源，**没有硬件也能用**。

> 早期版本。软件只在一台 Windows 电脑上运行过，还没有在两台真实电脑之间试过，Mac 和 Linux 也没有实测；硬件是设计稿，还没有打样。

## 能做什么

- **局域网远程**：看到并操作另一台电脑，支持全屏和分辨率设置，连接加密
- **切显示器接口**：一键让显示器换到另一台电脑，不影响画质
- **悬浮条**：很小的一条，点一下切换，停在上面看那台电脑的实时画面
- **快捷键**：`Ctrl+Alt+1` 到 `9`
- **可选的盒子**：让键盘鼠标直接跟着切换，每块接 3 台电脑，拼两块接 6 台

| | Windows | Mac | Linux |
|---|---|---|---|
| 看和操作别的电脑 | ✓ | 未实测 | 未实测 |
| 被别的电脑操作 | ✓ | 未实测 | 不支持 |
| 切显示器接口 | 未实测 | 未实测，限 Apple 芯片 | 未实测 |

## 开始使用

软件正在用 Rust 重写。**新版目前只支持 Windows**，Mac 和 Linux 先用旧版。两个版本之间不能互相远程，几台电脑要用同一个版本。

### 新版（Windows）

到 [Releases](https://github.com/Wonvy/ShibaFlip/releases) 下载 `shibaflip.exe`，双击就能用，不需要安装别的。

程序没有数字签名，Windows 可能提示"未知发布者"。防火墙询问时，只允许"专用网络"。

想自己编译：安装 [Rust](https://www.rust-lang.org/tools/install)，在 `app` 文件夹里运行 `cargo build --release`，结果在 `app/target/release/shibaflip.exe`。

### 旧版（Python）

需要 Python 3.13 或更新版本。Mac 和 Linux 把 `python` 换成 `python3`。

```
python -m pip install pillow
python software/shibaflip.pyw
```

### 设置

在设置里给每台电脑选不同的代号，在一台上生成配对码，抄到其他电脑。想被远程的电脑，再勾选"允许配对的电脑看到并操作本机"。

**有配对码的人就能操作你的电脑，不要公开它。**

完整步骤（包括 Mac 权限、制作盒子）见 [新手指南](新手指南.md)。

## 目录

| 文件夹 | 内容 |
|---|---|
| `app` | 新版电脑软件（Rust） |
| `software` | 旧版电脑软件（Python） |
| `firmware` | 盒子和遥控器的固件 |
| `hardware` | 原理图、电路板和物料清单 |
| `case` | 可以 3D 打印的外壳 |
| `tests` | 旧版和固件的测试：`python -m unittest discover tests`；新版在 `app` 里运行 `cargo test --release` |

## 许可证

[MIT](LICENSE)
