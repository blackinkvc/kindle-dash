# Kindle 看板（Rust 版）

把一台越狱的 Kindle 当墨水屏副屏用：本地服务自己采集内容、自己排版、自己渲成
一屏 8-bit 灰度位图，Kindle 每 20 秒问一次版本号，变了就拉一张新图贴上去。

**没有 Electron，没有 WebView，没有 Playwright，没有 ImageMagick。**
排版、字形轮廓、光栅化、PNG 编码全部是 Rust 自己做的（`tiny-skia` + `ttf-parser` + `png`）。

| 产物 | 大小 | 说明 |
|---|---|---|
| `dist/Kindle看板-0.2.0-arm64.dmg` | 1.0 MB | Mac：拖进 Applications |
| `dist/Kindle看板-Setup-0.2.0.exe` | 890 KB | Windows x64：双击安装，带桌面与开始菜单快捷方式 |
| `dist/Kindle 看板.app` | 1.1 MB | 未打包的 app（可直接运行） |

作为对照：同一功能的 Electron 版是 100 MB / 88 MB，启动要 2–3 秒；这一版冷启动
到能出图约 40 毫秒，常驻内存十几 MB。

---

## 一、装与开

**Mac**：双击 DMG，把「Kindle 看板」拖进 Applications。首次打开如果被 Gatekeeper
拦住，**右键点图标 → 打开**（没有做 Apple 公证，需要开发者账号；签名用的是本机
「Moshan Local Code Signing」证书，不是 ad-hoc）。

**Windows**：双击 Setup，装到 `%LOCALAPPDATA%\KindleDashboard`，不需要管理员权限。
装完桌面有快捷方式。

双击启动后会：起一个本地服务（默认 `0.0.0.0:8787`）→ 自动用默认浏览器打开控制台。
**没有主窗口**，控制台就是浏览器里的那个页面。要退出，点控制台右下角「退出应用」。

数据目录：

| 平台 | 位置 |
|---|---|
| macOS | `~/Library/Application Support/KindleDashboard/data/` |
| Windows | `%APPDATA%\KindleDashboard\data\` |

里面只有 `state.json`（全部内容与设置）和 `log.txt`（运行日志）。

---

## 二、第一次用（控制台里的六步引导）

控制台右上角「使用引导」，或首次打开自动弹出：

1. **环境自检** — 服务在跑、字体可用、Tailscale 状态
2. **选一个设备能连的地址** — 局域网 IP / Tailscale `100.x` 两张卡，选哪个就写哪个
3. **确认 Kindle 已越狱** — 这是唯一硬门槛，程序管不了
4. **插 USB → 「扫描」→「装到这台 Kindle」** — 自动把设备端脚本与 `config.sh` 拷进去
   （Mac 扫 `/Volumes`，Windows 扫 D–Z 盘符）
5. **拔线，在 Kindle 图书馆点一次「Kindle看板」** — 屏幕闪一次黑白全刷 = 第一帧到了
6. **在设备上点「‹ 返回」「刷新」验证触摸** — 心跳通了这一步才变绿

换网络（换 WiFi / 换 Tailscale 节点）后，回第 4 步重新点一次「装到这台 Kindle」即可。

---

## 三、内容由软件自己采集

内置七种来源，都在控制台里加，顺序就是屏上顺序：

| 类型 | 取什么 | 关键配置 |
|---|---|---|
| `clock` | 当前时间/日期 + 若干倒计时 | `countdown: [{label,date}]`，日期可写 `2027-02-06` 或 `12-25` |
| `system` | 本机电量/磁盘/内存/负载/运行时长/IP | `parts: [battery,disk,mem,load,uptime,ip]` |
| `list` | 自己维护的清单（可勾完成） | 直接编辑条目，`n` 是右侧小注 |
| `text` | 一段固定文字 | `opt.text`，支持换行 |
| `cmd` | 跑一条命令取前几行 | `opt.cmd`、`opt.lines` |
| `url` | 抓一个地址，JSON 可按路径取值 | `opt.url`、`opt.path`（如 `data.0.value`） |
| `file` | 读一个文件的头几行 | `opt.path`，支持 `~` |

采集层有几条硬规则：每条有 TTL 缓存（`clock` 除外，时间不能缓存）；**任何一条失败
只影响它自己那一块**（画成「！」并显示原因），绝不会整屏白掉；所有命令都有超时。

想接自己的东西，先试 `cmd` / `url` / `file`，一般不用改代码。

---

## 四、设备端是怎么工作的

- `dash-loop.sh`：每 20 秒 `wget` 一行 `/api/rev`（版本号 + 两个按钮的像素矩形）。
  版本号是「内容 hash + 时间桶 + 按钮几何」，所以改了模板、到了刷新时刻、或者
  按钮位置变了，设备都会自己拉新图 —— **不需要在电脑上点任何按钮**。600 秒兜底整刷。
- `touch-watch.sh`：读 `/dev/input/event*` 原始事件，命中矩形就回主页或重画。
  整屏是贴图、没有任何可点控件，所以「‹ 返回 / 刷新」是画在图里的，坐标由服务端
  在排版时精确算出并随版本号下发。
- 分辨率不写死：设备自报 `fb0/virtual_size` → 请求带 `?w=&h=` → 服务端按该尺寸排版
  （版式按 618 CSS px 设计宽度等比放大，1236 宽是 2 倍、1860 宽是 3 倍）。

服务端接口（设备只用前四个）：

```
GET  /screen.png?w=&h=[&fresh=1][&preview=1]   整屏 8-bit 灰度 PNG
GET  /api/rev?w=&h                            rev w h bx by bw bh rx ry rw rh
GET  /api/touch?...                           上报触点 / hello=1 心跳
GET  /health
GET  /console                                 控制台（人看）
GET  /screen                                  HTML 版看板（人用浏览器看）
GET|POST /api/state                           读/写全部状态
GET  /api/blocks                              当前采集结果（排查用）
GET  /api/net                                 局域网与 Tailscale 地址
GET  /api/env                                 版本、引擎、字体、State 路径
GET  /api/device                              在线状态、已拉帧数、按钮矩形
GET  /api/detect                              扫描已插入的 Kindle
POST /api/install                             把设备端脚本装到 Kindle
POST /api/quit                                退出服务（仅本机）
```

---

## 五、自己构建

需要 Rust（1.75+）。Windows 包可以在 mac 上交叉编译，不必去 Windows 机器。

```sh
# macOS（产出 dist/*.dmg）
./packaging/build-mac.sh

# Windows（产出 dist/*-Setup-*.exe）
#   一次性准备：rustup target add x86_64-pc-windows-gnu
#               brew install mingw-w64 nsis
./packaging/build-win.sh
```

`packaging/build-mac.sh` 做的事：`cargo build --release` → 拼 `.app`（Info.plist +
二进制 + icns）→ 用本地证书签名（没有就 ad-hoc）→ `hdiutil` 打 DMG。
`build-win.sh`：交叉编译 → `magick` 生成 ico → `makensis` 打安装器。

图标源文件：`build/icon.png`（1024×1024）。换图标后重跑打包脚本即可。

---

## 六、与旧 Electron 版的差别

| | Electron 版（已弃用） | 这一版 |
|---|---|---|
| 出图 | 隐藏 Chromium 窗口 `capturePage` | Rust 自己排版 + `tiny-skia` 光栅化 |
| 依赖 | 自带 Chromium（~100 MB） | 单二进制（1.1 MB），无运行时 |
| 界面 | 应用内窗口 | 默认浏览器打开控制台 |
| 排版 | CSS | `src/layout.rs`，数值从原样式表逐条搬过来 |
| 字体 | Chromium 字体栈 | 系统中文黑体（PingFang / Hiragino / 微软雅黑） |

排版逻辑是等价重写的，不是近似：字号/行高/边距/分隔线粗细都按 `base`（默认 34
CSS px）推导，再乘 `w / 618` 等比放大，所以任意分辨率下版面比例一致。

内容比一屏多时：先整体缩小（最多三轮、最小 0.55 倍），缩到最小还放不下才裁掉底部
内容，并把页脚和「‹ 返回 / 刷新」钉在屏幕最下方 —— 保证任何情况下都退得出去。

---

## 七、还没验的事

- **Windows 版没有在真实 Windows 上跑过**（只有交叉编译通过 + 代码路径按平台分支写全）。
  首次在 Windows 上运行时最可能出问题的是：PowerShell 取电量/内存的字段名、以及
  Kindle 盘符的识别。
- **真机触摸没验**（设备没插线）：`touch-watch.sh` 与按钮矩形下发是同一套协议，
  但还没有一次真实点击的记录。
- macOS 包没有 Apple 公证，别人第一次打开必须右键→打开。

---

## 代码结构

```
src/main.rs      参数、数据目录、起服务、开浏览器
src/httpd.rs     全部路由、出图缓存、插线探测与安装
src/state.rs     state.json 读写与字段兜底
src/collect.rs   七种采集器 + TTL 缓存
src/layout.rs    看板版式：block → 绘制指令 → 灰度像素 + 按钮矩形
src/text.rs      字体度量、按宽换行、字形填充、箭头
src/fonts.rs     找一套能显示中文的字体（含 PingFang 在 AssetsV2 里的探测）
src/net.rs       局域网 IPv4 / Tailscale
src/sysinfo.rs   电量、磁盘、内存、负载、运行时长（带超时的命令执行）
src/pngenc.rs    8-bit 灰度 PNG
public/index.html  控制台（编译期内嵌进二进制）
device/*.sh        装到 Kindle 上的脚本（同样内嵌）
```
