# Kindle 看板

把一台**越狱的 Kindle** 当桌面的墨水屏副屏：Mac / Windows 上跑一个小服务，它自己
采集内容、自己排版、自己光栅化成 8-bit 灰度 PNG；Kindle 每 20 秒问一次版本号，
变了就拉一张新图贴上屏。

**没有 Electron，没有 WebView，没有 Playwright，没有 ImageMagick。** 排版、字形轮廓、
光栅化、PNG 编码、HTTP 服务全部是 Rust 自己做的（只剩光栅化 `tiny-skia`、字体解析
`ttf-parser`、PNG 容器 `png`、JSON `serde_json`、时间 `chrono` 五个依赖）。

**[官网 https://blackinkvc.github.io/kindle-dash/](https://blackinkvc.github.io/kindle-dash/) · [下载最新版](https://github.com/blackinkvc/kindle-dash/releases/latest) · [第三方声明](THIRD-PARTY.md)**

![看板实际出图](docs/screenshot.png)

| | |
|---|---|
| 二进制 | 1.0 MB，无运行时依赖 |
| 冷启动到能出图 | 约 40 ms |
| 常驻内存 | 十几 MB |
| 设备端 | 两个 shell 脚本，用 Kindle 自带的 `eips` 出图，不装任何软件 |

作为对照：同一功能的 Electron 原型是 100 MB / 88 MB，启动要 2–3 秒。

---

## 零、需要什么

1. **一台越狱的 Kindle** —— 这是唯一硬门槛，程序管不了。固件不认 `du` 波形时
   会自动退回 `gc16` 全刷，不会卡住。
2. **Mac（10.15+）或 Windows x64**，与 Kindle 在同一个局域网或 Tailscale 网段内。
3. 想自己改代码才需要 Rust 1.75+ 和 Xcode 命令行工具（`xcode-select --install`）。

**第一次运行要给的权限**（只有「应用使用时长」和热图下排「人」需要）：
macOS 把 `~/Library/Application Support/Knowledge/knowledgeC.db` 列为受保护数据，
要给本 App **完全磁盘访问**（系统设置 → 隐私与安全性 → 完全磁盘访问）。不给也能跑，
只是那两处显示「读不到」。热图上排「AI」读的是本地 agent 会话记录的时间戳
（`~/.claude`、`~/.codex`、`~/.workbuddy` 里 JSON 的 `"timestamp"`），不需要任何权限。

---

## 一、装与开

**Mac**：一条命令构建 + 静默安装 + 立刻换成新版本，全程不要密码、不弹授权框：

```bash
bash packaging/build-mac.sh      # 构建 + 静默安装 + 重启；加 --no-install 只打包
```

装到 `~/Applications/Kindle 看板.app`（用户目录，写它不需要管理员），同时装一个
`~/Library/LaunchAgents/com.pamphile.kindle-dash.plist`，登录时自动在跑。
以后每次改完代码跑一遍上面那条命令，本机这份就一定是最新的。

**直接用（下载）**：[Releases](https://github.com/blackinkvc/kindle-dash/releases/latest) 里有 macOS DMG
（Apple Silicon）。双击挂载、拖进 Applications 即可。没有 Apple 公证（要开发者账号），
签名默认走 ad-hoc 或本机证书 —— 所以首次打开需要右键 → 打开一次。想省掉这一步只能
自己拿 Developer ID 公证。Intel Mac 请从源码构建（`build-mac.sh` 里的产物名是 arm64）。

**给别人（自己出的 DMG）**：`dist/Kindle看板-<版本>-arm64.dmg` 同上；对外分发时建议
把资产名改成纯 ASCII（`kindle-dash-<版本>-macos-arm64.dmg`），中文名在 URL 里会被转义。

**Windows**：`packaging/build-win.sh` 交叉编译出 `dist/*-Setup-*.exe`，双击装到
`%LOCALAPPDATA%\KindleDashboard`，不需要管理员权限，桌面与开始菜单有快捷方式。
这个分支**没有在真实 Windows 上跑过**（见第七节）。

双击启动后会：起一个本地服务（默认 `0.0.0.0:8787`）→ 自动用默认浏览器打开控制台。
**没有主窗口**，控制台就是浏览器里的那个页面。要退出，点左侧画面下方状态条右端的「退出应用」。

数据目录：

| 平台 | 位置 |
|---|---|
| macOS | `~/Library/Application Support/kindle-dash/data/`（与旧的 Electron 版同一个目录，换版不丢配置） |
| Windows | `%APPDATA%\KindleDashboard\data\` |

里面只有 `state.json`（全部内容与设置）和 `log.txt`（运行日志）。
`state.json` 带 `schema` 版本号（当前 6）：旧版的 5 会自动迁移，在每两张原有卡之间补出一条
`divider` 板块，老用户升级后看到的画面与之前一致。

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

内置十四种板块（十三种内容来源 + 独立的分割线），都在控制台里加，顺序就是屏上顺序：

| 类型 | 卡上标题 | 取什么 | 关键配置 |
|---|---|---|---|
| `clock` | 当前时间 | 时间/日期 + 若干倒计时 | `countdown: [{label,date}]`，日期可写 `2027-02-06` 或 `12-25` |
| `system` | 本机状态 | 电量 / 磁盘（剩 / 共）/ 内存 / 系统繁忙 / 运行时长 / IP | `parts: [battery,disk,mem,load,uptime,ip]` |
| `list` | 待办清单 | 自己维护的清单（可勾完成） | 直接编辑条目，`n` 是右侧小注 |
| `text` | （默认无标题） | 一段固定文字 | `opt.text`，支持换行；标题留空就不画标题行 |
| `cmd` | 命令输出 | 跑一条命令取前几行 | `opt.cmd`、`opt.lines` |
| `url` | 网络数据 | 抓一个地址，JSON 可按路径取值 | `opt.url`、`opt.path`（如 `data.0.value`） |
| `file` | 文件内容 | 读一个文件的头几行 | `opt.path`，支持 `~` |
| `hours` | 每小时活跃度 | 24 格 × 2 行热图：上排 AI 有动作的分钟、下排人有 App 在前台的分钟 | 不用配 |
| `screen` | 应用使用时长 | 今天各 App 用了多久，像手机上那份 | `apps`（列前几个，默认 5） |
| `hourglass` | 今日沙漏 | 今天过了多少、还剩多少 | `size`（0.6–1.6）、`style`（`classic`/`minimal`/`tech`/`gothic`/`real`） |
| `dayrail` | 当前时间轴 | 一条 24 小时的轨，指针是现在 | 不用配 |
| `periods` | 周期进度 | 周 / 月 / 年三条进度，各剩几天 | 不用配 |
| `shichen` | 十二时辰 | 现在哪个时辰、这一段还剩多少 | 不用配 |
| `divider` | 分割线 | 一条横线（上下留白、线粗都能单独调） | 无内容配置；高度 `h` 管留白倍数、大小 `scale` 管线粗 |

**分割线是独立板块**：不是挂在某张卡下面的装饰，而是 `sources` 里真实的一项
（`{id, kind:"divider", on, h?, scale?}`）。能在添加条点「＋ 分割线」加，能在卡片列表里
上下移、删、单独开关、改留白/粗细。采集时会折叠：**首尾的分割线不画，连续两条只留一条**，
所以怎么拖它都不会在屏顶/屏底留一条悬空的线。

**每张卡都能单独调高度和大小**。中台工作台那套交互原样搬了过来：鼠标悬停卡片时，四边、
四角浮出 8 个拖动把手（平时透明，悬停淡入）；按住拖 —— 上下边只改「高度」（`h`，0.6–3.0 倍，
`<1` 整卡等比缩小、`>1` 在卡底留出 `(h−1)×自然高度` 的空），左右边改「大小」（`scale`，
0.7–1.6 倍，字号/线宽/图形一起缩放）；拖的时候指针捕获不会丢，其他卡的把手隐藏、当前卡描边，
旁边跟一个深色气泡实时显示 `1.35× 高 1.25× 大`，松手即存盘。双击任意把手复位成 1。
卡片标题栏也会出现 `1.35× / 1.25×` 的小徽标，点它同样复位。尺寸只存在这张卡的 source 上
（缺省不写字段，`normalize` 兜到 0.7–1.6 / 0.6–3.0 之间），不进 `block`，所以改尺寸不用等采集缓存过期。

控制台右栏「内容」底部的添加条会按状态分两段：**已经在看板上的卡是实心浅底带绿点**
（同一类型有两张时角标写数字），**还没添加的留虚线圈 + 浅字**，中间一行小字「可添加」。
实心的照样能点 —— 一个类型常常要两张（比如两个清单）；加完删完这条会自动重排。
卡片行右边的灰色类型徽章只在「标题被改过」时出现，标题本来就等于类型名的不再重复一遍。

右栏的布局按使用频率分层：添加条跟着卡片列表一起滚动，不再常驻；刷新 / 字号 / 页宽这些低频
设置收进底栏「版面设置」一行摘要（`60s · 34px · 600px`），点开是浮层，点外面或 Esc 关闭。
900 高的窗口里卡片列表可视高度从 ~390px 提到 ~750px。分割线在列表里是一条轻量行（无边框、
细线图标、操作图标低对比，悬停或选中才实体化），不再和内容卡一样重。鼠标悬停当前卡、危险操作
「退出应用」悬停变红；勾选框用统一的墨绿强调色。界面跟随系统浅色 / 暗色两套 token，状态胶囊
合并成一枚（地址 + 在线状态）。

卡名都是正式标题（`每小时活跃度`、`今日沙漏`、`当前时间轴`…），不是口语。升级时
只替换「还是老默认名」的标题，自己改过的不动。

`hours` 是热图不是柱状图：一格一小时，满格 60 分钟（右上角标明），越黑越满；
每排的累计时长写在自己那一行的行尾，跟着 AI / 人 走。**没干活的钟点也画格子**
（浅灰），还没到的钟点近乎空白 —— 不画的话「凌晨那几个空档」和「卡片到这里就结束了」
看起来一模一样。当前钟点在刻度带上有一个小黑块。

玻璃轮廓和沙堆**共用同一个收腰剖面函数**（`wall_up`/`wall_dn` 取样，沙沿壁内缩 2.2px），
所以沙永远在瓶里 —— 早先轮廓走贝塞尔弧、沙走直锥，弧线在腰处内收、直锥不收，沙子就从两侧
撑破玻璃「掉到外面」。想检查某个时刻的形状：`KD_HG_PCT=0.66 kindle-dash --port 8899 ...`，
沙漏会被钉在「已过 66%」，不设这个变量不影响正常运行。

`hourglass` 的五种风格都是 Rust 矢量画的（墨水屏没有半透明，玻璃反光只能用浅灰暗示），
文生图只用来定调子，实际形状按风格重绘。`size` 管大小，一屏塞得多就往 0.8 调。

### 每天存档，周/月总结

看板内容不存图片，而是每天存一份**数据**：`data/days/YYYY-MM-DD.json`。每次采集结尾顺手写
当天文件（同一自然日 15 秒内最多一次，先写临时文件再改名），所以文件里留下的是**那一天最后
一次采集的整屏 blocks** —— 也就是当天结束时的画面内容；跨天第一次采集自动写到新一天。

- 目录：`~/Library/Application Support/kindle-dash/data/days/`（Windows 在 `%APPDATA%\KindleDashboard\data\days\`）
- 一天一个文件，约 1–3 KB：`{v, date, savedAt, savedAtText, blocks}`，`blocks` 与 `/api/blocks` 同构。
- 不依赖定时任务：只要服务在跑、设备在拉图就会写；那天没开机就没有那天的文件。
- 缺的日子不会补假数据：汇总里标 `has:false`，不计入日均（所以「3 / 7 天」一眼能看出来）。

接口：

| 接口 | 说明 |
|---|---|
| `GET /api/summary?period=week\|month&offset=0` | 区间汇总：每天的 AI 分钟 / 屏幕分钟 / App、合计与日均、常用 App 累计、24 小时分布；`offset=-1` 上一周/上一月 |
| `GET /api/history` | 已存档的日期列表（新的在前）与存档目录 |
| `GET /api/day?date=YYYY-MM-DD` | 某一天的原始存档 |

控制台顶栏「总结」就是这些接口的可视化：本周/本月切换、图标翻页、日均卡片、按天双条
（深色 AI、浅色屏幕，今天那一行高亮加左侧竖条）、常用 App、24 小时分布（带「少→多」色阶图例）。
App 榜只累计每天存档里出现的前几名、且过滤掉 0 秒的条目（`screen` 卡只记了 Top N），合计看 `totals`。

`system` 里「系统繁忙」原来叫「负载」：最近 1 分钟平均有多少个任务在排队等 CPU，
跟核数比才有意义（比核数少算轻，超过就是超载）。磁盘写「剩 64 / 共 228 GB」——
只写剩多少看不出这块盘到底多大。

### 时间那几张卡的数据从哪来

| 卡 | 数据 | 出处 |
|---|---|---|
| `hours` 上排「AI」 | 今天每一小时里「有动作的分钟数」 | 本地 agent 会话记录的时间戳：`~/.workbuddy/projects`、`~/.claude/projects`、`~/.codex/sessions`。只读文件尾部 4MB，字节扫 `"timestamp"`，不解析 JSON |
| `hours` 下排「人」 | 今天每一小时里「有 App 在前台」的秒数 | 系统 `knowledgeC.db` 的 `/app/usage`，区间取并集 |
| `screen` | 今天各 App 秒数 | 同上 |
| `hourglass` / `dayrail` / `periods` / `shichen` | 现在几点 | 本机时钟，不外求 |

「AI」那一排用会话时间戳而不是看进程：进程一直在，人不在它也在；只有落到文件里的
一条条记录能回答「这一小时干了多久」。

**屏幕时间只读苹果自己那份记录**：`~/Library/Application Support/Knowledge/knowledgeC.db`
里的 `/app/usage` 流。它是事件级的 —— App 一切到前台就落一条起止时间，所以切得再快也
不会漏，而且带装之前的历史。每段区间做并集（同一时刻多个 App 只算一次），单段最长按
6 小时截（防止 App 崩了留下一条跨天记录）。

这个库在「完全磁盘访问」后面，所以要授权一次：

- **一次就够**。签名固定用 `Moshan Local Code Signing`、路径固定 `~/Applications/Kindle 看板.app`、
  开机自启走 `open -a` 拉起 bundle 本身，所以升级、重装都不会让系统重新问你；
- 没授权时卡片不画一排零（那会让人以为今天真的没动电脑），而是写清「读不到」和该去哪里开；
- 控制台顶部会出一条黄色提示条，点「打开设置」直接跳到「完全磁盘访问」并列定位到应用，
  勾上即可，30 秒内自动检测到并生效。

采集层有几条硬规则：每条有 TTL 缓存（`clock` 除外，时间不能缓存）；**任何一条失败
只影响它自己那一块**（画成「！」并显示原因），绝不会整屏白掉；所有命令都有超时。

想接自己的东西，先试 `cmd` / `url` / `file`，一般不用改代码。

---

## 四、设备端是怎么工作的

- `dash-loop.sh`：每 20 秒 `wget` 一行 `/api/rev`（版本号 + 两个按钮的像素矩形）。
  版本号是「内容 hash + 时间桶 + 按钮几何」，所以改了模板、到了刷新时刻、或者
  按钮位置变了，设备都会自己拉新图 —— **不需要在电脑上点任何按钮**。600 秒兜底整刷。
- **上屏波形**：平时 `eips -w du`（局部更新，只驱动变了的像素，屏不闪、不黑一下），
  攒够 `FULL_EVERY`（默认 24 次 ≈ 半小时）才用 `gc16 -f` 全刷一次清残影；首帧与
  点「刷新」也全刷（一个压开机残影，一个因为内容可能整屏重排）。老固件不认 `du`
  时自动退回 `gc16 -f`，不会卡住不动。两个值都能在 `/mnt/us/kindle-dash/config.sh` 里改。
- `touch-watch.sh`：读 `/dev/input/event*` 原始事件，命中矩形就回主页或重画。
  整屏是贴图、没有任何可点控件，所以「‹ 返回 / 刷新」是画在图里的，坐标由服务端
  在排版时精确算出并随版本号下发。
- 分辨率不写死：设备自报 `fb0/virtual_size` → 请求带 `?w=&h=` → 服务端按该尺寸排版
  （版式按 618 CSS px 设计宽度等比放大，1236 宽是 2 倍、1860 宽是 3 倍）。

服务端接口（设备只用前四个）：

```
GET  /screen.png?w=&h=[&fresh=1][&preview=1]   整屏 8-bit 灰度 PNG
GET  /api/rev?w=&h                            rev w h bx by bw bh rx ry rw rh
GET  /api/touch?...                           上报触点 / 心跳（hello=1 认到设备，hello=2 进程在跑但还没认到）
GET  /health
GET  /console                                 控制台（人看）
GET  /screen                                  HTML 版看板（人用浏览器看）
GET|POST /api/state                           读/写全部状态
GET  /api/blocks                              当前采集结果（排查用）
GET  /api/summary?period=&offset=             周/月汇总（从每日存档算）
GET  /api/history                             已存档日期列表
GET  /api/day?date=                           某天原始存档
GET  /api/net                                 局域网与 Tailscale 地址
GET  /api/env                                 版本、引擎、字体、State 路径
GET  /api/device                              在线状态、已拉帧数、按钮矩形
GET  /api/detect                              扫描已插入的 Kindle
POST /api/install                             把设备端脚本装到 Kindle
POST /api/quit                                退出服务（仅本机）
```

### 安全：它没有登录，别往公网放

接口全部不需要密码，设计前提是「只有你自己的局域网 / Tailscale 能访问」。知道三件事
就够判断风险：

- **默认监听 `0.0.0.0:8787`**（不然 Kindle 连不上）。**不要做端口映射、不要暴露公网**。
  把 8787 转发出去，等于把下面那条命令执行能力交给扫描器。只想本机自己用可以
  `kindle-dash --host 127.0.0.1`，Kindle 就靠 USB 装脚本那条路走内网 IP。
- **`POST /api/state` 能改整个配置，而 `cmd` 类型的卡就是以你的身份执行一条命令**
  （Windows `cmd /C`，其他 `/bin/sh -c`）。谁能写 state，谁就能执行命令。不加 `cmd`
  卡片就没有这条路；代码里删掉 `collect.rs` 的 `fn cmd` 更彻底。
- 这一版起，`POST /api/state` **只接受 `Content-Type: application/json`**：浏览器里
  任意网页向 `127.0.0.1:8787` 发跨站「简单请求」本来是不问就写的，现在会被 415 挡掉
  （JSON 必须先过 CORS 预检，而本服务不答预检）。这是挡浏览器，不是挡本机上的程序。

`/api/quit` 只认回环地址；`/api/install` 只会往你指定的挂载目录写文件。

---

## 五、自己构建

需要 Rust（1.75+）。Windows 包可以在 mac 上交叉编译，不必去 Windows 机器。

```sh
# macOS（产出 dist/*.dmg，默认顺带静默装到本机并重启；--no-install 只打包）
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
| 依赖 | 自带 Chromium（~100 MB） | 单二进制（1.0 MB），无运行时 |
| 界面 | 应用内窗口 | 默认浏览器打开控制台 |
| 排版 | CSS | `src/layout.rs`，数值从原样式表逐条搬过来 |
| 字体 | Chromium 字体栈 | 系统中文黑体（PingFang / Hiragino / 微软雅黑） |

排版逻辑是等价重写的，不是近似：字号/行高/边距/分隔线粗细都按 `base`（默认 34
CSS px）推导，再乘 `w / 618` 等比放大，所以任意分辨率下版面比例一致。

内容比一屏多时：先整体缩小（最多三轮、最小 0.55 倍），缩到最小还放不下才裁掉底部
内容，并把页脚和「‹ 返回 / 刷新」钉在屏幕最下方 —— 保证任何情况下都退得出去。

---

## 七、已知边界与没验的事

- **Windows 版没有在真实 Windows 上跑过**（只有交叉编译通过 + 代码路径按平台分支写全）。
  首次在 Windows 上最可能出问题的是：PowerShell 取电量/内存的字段名、Kindle 盘符识别。
- **真机触摸还没走通**：`touch-watch.sh` 与按钮矩形下发是同一套协议，脚本也已经装进
  设备，但还没有一次「手指按下去、屏上换页」的成功记录 —— 这段依赖具体机型的
  `/dev/input` 设备名与坐标缩放，是本项目最不确定的一环。排查时先看 `/api/device`
  里的 `touch.note`：`boot` = 进程起来了还在找设备、`noddev names=…` = 这台机器有哪些
  event 节点（名字都列出来了）、`ok` = 认到了、`r4095` = 坐标是 0..4095 量程已自动换算。
- **启动监听不能写死 `setsid`**：Kindle 的 busybox 多半没有它（`command -v` 为空），
  写死会 `not found` 然后静默不起 —— `touch.alive` 永远 false，看起来像「坐标不对」。
  现在先试 `setsid`，没有就普通 `&`（父进程是常驻循环，不需要会话脱离）。
- **`du` 局部刷新只在脚本层验过**（设备离线过一段时间）：真机表现（残影速度、老固件
  是否认 `du`）要看 `/tmp/kindle-dash.log` 里每帧的 `draw ok <波形>`。
- **字体只找 macOS / Windows 的系统字体**（PingFang / Hiragino / STHeiti / 微软雅黑）。
  Linux 上会直接报「找不到可用的中文字体」退出；想跑就自己往 `src/fonts.rs` 的候选表
  里加一条路径。
- **整屏是位图，没有任何原生控件**：所谓「按钮」是画在图里的矩形，靠 `touch-watch.sh`
  命中判定。系统弹的对话框（搜索框、广告）盖上来只能等下一次全刷擦掉。
- macOS 包没做 Apple 公证，别人第一次打开必须右键 → 打开。

---

## 八、许可与来源

代码 MIT（见 `LICENSE`）。字体用系统自带的、不随仓库分发；`build/icon.png` 自绘。

二进制的第三方成分（5 个直接依赖 + 24 个传递依赖）全是 MIT/Apache-2.0/BSD 类宽松许可，
逐条列在 [`THIRD-PARTY.md`](THIRD-PARTY.md)，包括怎么用 `cargo tree` 重新生成那张表。
同一份文件里也写清了哪些东西**不是**本项目的东西：`eips`/`gc16`/`du`/`/mnt/us` 是
Kindle 固件与内核的接口，`fb0/virtual_size` 报双倍高度是实测结论，`knowledgeC.db`
的表结构用 `sqlite3 .schema` 就能看到，「设备定时拉图 + 版本号变了才换帧」是通用架构做法。

致谢：Kindle 越狱社区（KUAL / KOReader 生态）长期公开的实践文档，`eips` 的波形语义与
`/mnt/us` 路径都来自那里；`tiny-skia`（resvg 团队）与 `ttf-parser`（RazrFalcon）承担了
最重的那部分。

---

## 代码结构

```
src/main.rs      参数、数据目录、起服务、开浏览器
src/httpd.rs     全部路由、出图缓存、插线探测与安装
src/state.rs     state.json 读写与字段兜底
src/archive.rs   每日存档（data/days）与周/月汇总
src/collect.rs   十三种采集器 + 分割线（空块）+ TTL 缓存
src/screen.rs    系统屏幕使用时间（读 knowledgeC.db，区间并集）
src/aiuse.rs     AI 活跃分钟（扫本地会话记录尾部的时间戳）
src/layout.rs    看板版式：block → 绘制指令 → 灰度像素 + 按钮矩形
src/text.rs      字体度量、按宽换行、字形填充、箭头
src/fonts.rs     找一套能显示中文的字体（含 PingFang 在 AssetsV2 里的探测）
src/net.rs       局域网 IPv4 / Tailscale
src/sysinfo.rs   电量、磁盘（剩/共）、内存、系统繁忙、运行时长（带超时的命令执行）
src/pngenc.rs    8-bit 灰度 PNG
src/http.rs      自己写的 HTTP/1.x：accept、读头、按 Content-Length 收 body、回字节
public/index.html  控制台（编译期内嵌进二进制）
device/*.sh        装到 Kindle 上的脚本（同样内嵌）
packaging/         .app / DMG / NSIS 安装器打包脚本
docs/              官网首页（GitHub Pages 从 docs/ 发布）+ README 用截图
THIRD-PARTY.md     第三方 crate 与平台接口来源声明
```

想加一种卡片：`src/collect.rs` 里加一个 `fn xxx(src: &J) -> J` 并在 `collect_all` 的
`match` 里挂上名字，再在 `src/layout.rs` 的 `draw_block` 里给它画版式；控制台的
`KIND_LABEL` 补个中文名，就能在「内容」底部的添加条里点出来。
