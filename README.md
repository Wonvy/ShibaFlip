# ShibaFlip

在多台电脑之间快速切换屏幕、键盘和鼠标。免费、开源，**没有硬件也能用**。

> 早期版本。Windows 版和 Mac 版都通过了自动测试，但还没有在两台真实电脑之间试过；硬件是设计稿，还没有打样。

## 能做什么

- **局域网远程**：看到并操作另一台电脑，支持全屏和分辨率设置，连接加密
- **切显示器接口**：一键让显示器换到另一台电脑，不影响画质
- **悬浮条**：很小的一条，点一下切换，停在上面看那台电脑的实时画面
- **快捷键**：`Ctrl+Alt+1` 到 `9`
- **六位数字配对**：两台电脑都打开软件，输入对方屏幕上的数字就连上
- **中英文、浅色深色、在线更新**
- **可选的盒子**：让键盘鼠标直接跟着切换，每块接 3 台电脑，拼两块接 6 台

| | Windows | Mac | Linux |
|---|---|---|---|
| 看和操作别的电脑 | ✓ | ✓ | 只有旧版，未实测 |
| 被别的电脑操作 | ✓ | ✓ 要给权限 | 不支持 |
| 切显示器接口 | 未实测 | 未实测，限 Apple 芯片 | 只有旧版，未实测 |

## 开始使用

到 [Releases](https://github.com/Wonvy/ShibaFlip/releases) 下载，**每台电脑都要装，并且用同一个版本**：

- **Windows**：下载 `shibaflip.exe`，双击就能用。防火墙询问时，允许"专用网络"。没有数字签名，可能提示"未知发布者"。
- **Mac**（macOS 13 或更新）：下载 `ShibaFlip-mac.zip`，解压后拖进"应用程序"。第一次会被拦下，到"系统设置 → 隐私与安全性"点"仍要打开"。

### 连接两台电脑

1. 两台都打开 ShibaFlip，跟着引导走到第二页。
2. 在任意一台上，点一下找到的另一台电脑。
3. 输入另一台屏幕上的六位数字。完成。

**配对过的电脑可以互相操作，只和自己的电脑配对。**

以后要再连一台，点主窗口的"连接电脑"。完整步骤（包括 Mac 权限、制作盒子）见 [新手指南](新手指南.md)。

### 自己编译

安装 [Rust](https://www.rust-lang.org/tools/install)，在 `app` 文件夹里运行 `cargo build --release`。Mac 上运行 `bash app/mac/bundle.sh` 可以生成 `ShibaFlip-mac.zip`。

### 旧版（Python）

给 Linux 留着，不再加新功能，也不能和新版互相连接。需要 Python 3.13 或更新版本。

```
python3 -m pip install pillow
python3 software/shibaflip.pyw
```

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
