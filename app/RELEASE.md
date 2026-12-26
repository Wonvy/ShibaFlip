**新功能**

- **跨屏拖拽传文件（Windows）**：拖着文件悬停到悬浮条目标电脑上自动切换画面，移到对方任意桌面/文件夹/聊天窗松手即自动传输并粘贴；也可直接把文件松手到悬浮条对应字母上同步至对方剪贴板
- **实时声音同步（Windows）**：通过 WASAPI 环回采集实时同步对方系统声音，自动静音抑制，右键悬浮条可随时开关“声音”
- **双向剪贴板与文件共享（Windows）**：支持跨电脑直接复制粘贴文本、图片截图以及文件/文件夹（单次最高 256 MB），走低优先级加密队列不卡顿键鼠和 60 FPS 画面
- **主窗口实时屏幕预览 & 焕新设置页**：主窗口每张电脑卡片实时显示本机与在线电脑的屏幕缩略图；设置窗口重构为三大分组卡片（电脑与显示器、局域网与远程、偏好设置），整齐直观
- **全新图标与悬浮条交互**：更新全平台应用与窗口图标（Windows / macOS）；悬浮条悬停字母时卡片从中心平滑放大弹出
- **运行日志**：自动写入 `~/.shibaflip.log`（超 2 MB 自动轮转，不记录配对码），设置页新增“日志”按钮一键打开排查

**修复与优化**

- **多屏鼠标精度与防闪退加固**：改用 `SetCursorPos` 精准映射负数坐标/多显示器鼠标位置；远程画面增量补丁严格边界校验、跨显示器搬移窗口复用 GL 上下文并加入全局 panic 日志捕获，彻底消除偶发闪退
- **彻底防止无限嵌套**：远程窗口启用 `WDA_EXCLUDEFROMCAPTURE` 排除截屏捕获，双向互连时自动断开反向窗口
- **双屏 + 单屏切换优化**：修复 DXGI 副屏静止时切屏卡死问题；右键菜单、远程右上角多屏小条与 `Ctrl+Alt+←/→` 支持切换对方多屏或将单屏远程窗口移到本机另一块显示器
- **局域网连接稳定性**：修复配对或保存设置后端口未释放导致 `AddrInUse` 离线的问题；增加子网定向广播绕开 TUN/VPN 虚拟网卡对 `255.255.255.255` 的劫持

<!-- English -->

**New**

- **Cross-Screen Drag-and-Drop File Transfer (Windows)**: Drag files onto any PC badge on the floating bar to auto-switch to its screen, aim directly over a folder, desktop, or chat window on the remote PC, and drop to transfer and paste automatically
- **Real-Time Audio Sync (Windows)**: Streams system audio via WASAPI loopback (48 kHz stereo PCM with silence suppression) and adds a Sound toggle to the floating bar menu
- **Bidirectional Clipboard & File Copy/Paste (Windows)**: Copy and paste text, screenshots, and files/folders (up to 256 MB) directly between PCs over a low-priority encrypted queue without stuttering video or input
- **Live Screen Preview Cards & Organized Settings**: Main window cards now display live thumbnails of your local and paired screens; Settings is reorganized into three crisp card sections (Computers & Monitors, Network & Remote, Preferences)
- **New App Icon & Center-Zoom Bar**: Updated icons across Windows and macOS; hovering over floating bar badges smoothly scales them outward from the center
- **Troubleshooting Logs**: Rolling log file at `~/.shibaflip.log` (never logs pairing codes) with a one-click **Log** button in Settings

**Fixes & Improvements**

- **Multi-Monitor Cursor Accuracy & Crash Hardening**: Switched Windows cursor injection to exact `SetCursorPos` across mixed/negative-coordinate monitors; added bounds checks on video delta patches, single-context window relocation, deferred viewport actions, and a global panic log hook
- **Anti-Nesting Protection**: Remote view windows are excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), and mutual remote loops automatically close the reverse window
- **Multi-Monitor & Single-Monitor Switching**: Fixed DXGI stall when switching to an idle secondary display; right-click menu, top-right display switcher pill, and `Ctrl+Alt+←/→` switch remote displays or move a single-screen remote view to your next local monitor
- **LAN Discovery & Reconnect Reliability**: Fixed `AddrInUse` port-release races when restarting LAN/Host after pairing, and added subnet-directed broadcasts to bypass VPN/TUN capture of `255.255.255.255`
