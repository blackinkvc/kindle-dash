# 第三方组件与来源声明

这个仓库的源码是 MIT（见 `LICENSE`）。但编译出来的二进制里**静态链接**了下面这些
crate，它们各自带自己的许可证 —— 全部是宽松许可，与 MIT 兼容，不要求你开源自己的
改动，只要求保留版权声明。这份文件就是为了「保留声明」这件事存在。

生成方式（改依赖后重跑，把输出贴回表格）：

```sh
cargo tree --prefix none --format '{p}|{l}' | sort -u
```

## 直接依赖（5 个）

| crate | 版本 | 许可证 | 在这里干什么 |
|---|---|---|---|
| `tiny-skia` | 0.11.4 | BSD-3-Clause | 抗锯齿光栅化：把绘制指令填成灰度像素。resvg 同款引擎 |
| `ttf-parser` | 0.25.1 | MIT OR Apache-2.0 | 解析 TTF/TTC，取字形轮廓与度量（不做排版 shaping） |
| `png` | 0.17.16 | MIT OR Apache-2.0 | 编 8-bit 灰度 PNG（设备端 `eips` 只吃这个） |
| `serde_json` | 1.0.157 | MIT OR Apache-2.0 | `state.json` 的读写、各接口的 JSON |
| `chrono` | 0.4.45 | MIT OR Apache-2.0 | 本地时间、周几、月天数、时间戳换算 |

HTTP 服务（`src/http.rs`）和百分号解码（`http::pct_decode`）是**自己写的**，不再依赖
`tiny_http` / `percent-encoding`。

## 传递依赖（24 个，随上面 5 个间接进来）

| crate | 版本 | 许可证 |
|---|---|---|
| `adler2` | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| `arrayref` | 0.3.9 | BSD-2-Clause |
| `arrayvec` | 0.7.9 | MIT OR Apache-2.0 |
| `autocfg` | 1.5.1 | Apache-2.0 OR MIT |
| `bitflags` | 1.3.2 | MIT/Apache-2.0 |
| `bytemuck` | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 |
| `core-foundation-sys` | 0.8.7 | MIT OR Apache-2.0 |
| `crc32fast` | 1.5.6 | MIT OR Apache-2.0 |
| `fdeflate` | 0.3.7 | MIT OR Apache-2.0 |
| `flate2` | 1.1.11 | MIT OR Apache-2.0 |
| `iana-time-zone` | 0.1.65 | MIT OR Apache-2.0 |
| `itoa` | 1.0.19 | MIT OR Apache-2.0 |
| `log` | 0.4.35 | MIT OR Apache-2.0 |
| `memchr` | 2.8.4 | Unlicense OR MIT |
| `miniz_oxide` | 0.8.9 / 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| `num-traits` | 0.2.19 | MIT OR Apache-2.0 |
| `serde_core` | 1.0.230 | MIT OR Apache-2.0 |
| `simd-adler32` | 0.3.10 | MIT |
| `strict-num` | 0.1.1 | MIT |
| `tiny-skia-path` | 0.11.4 | BSD-3-Clause |
| `zmij` | 1.0.23 | MIT |
| `windows-*` / `cc` / `find-msvc-tools` | 见 `Cargo.lock` | MIT OR Apache-2.0 |

最后一行只在 **Windows 构建**时进入依赖树（`windows-core`、`windows-link` 等）；
macOS 构建里没有，反过来 macOS 会有 `core-foundation-sys`。两份都是 MIT/Apache-2.0。

完整锁定版本在 `Cargo.lock`；每条许可证的全文在各 crate 源码目录的 `LICENSE*`
（`~/.cargo/registry/src/*/<crate>-<ver>/`），或 crates.io 上同名页面的 License 栏。

## 不是「第三方代码」，但是别人的东西

开源时把这些说清楚，比含糊带过省事：

- **`eips`、`gc16`、`du`、`/mnt/us`**：Kindle 固件里的程序、内核 framebuffer 的波形
  编号、设备挂载点。程序只是调用它们，没有分发、也无法分发。用法来自 Kindle 越狱
  社区（KUAL / KOReader 生态）长期公开的实践，本项目在真机上逐条实测过。
- **`fb0/virtual_size` 报的高度是面板的两倍**：墨水屏双缓冲的实测结论，不是抄来的
  常量 —— 设备自报 1248×3296、实际面板 1248×1648，脚本按 `h > w*1.8` 折半。
- **`knowledgeC.db` 的表结构**（`ZOBJECT` / `ZSOURCE` / `ZSTARTDATE` / `ZENDDATE` …）：
  macOS 自己的数据库，任何人在系统设置里给了「完全磁盘访问」后 `sqlite3 .schema` 就能
  看到。程序读它、做区间并集，没有复制别人的查询代码。
- **「设备定时来拉图 + 版本号变了才换帧」**：一种通用架构做法，不受著作权保护；
  本项目按这个思路自己实现的细节（rev = 内容 hash + 时间桶 + 按钮几何）写在 README。
- **字体**：不随仓库分发，运行时读系统自带的 PingFang / Hiragino / STHeiti / 微软雅黑。
  所以没有字体授权问题，也不保证在缺少这些字体的系统上能出中文（会直接报错退出）。
- **`dist/hourglass-styles/` 里的 PNG**：用文生图工具产出的**风格参考图**，只用来定
  五种沙漏的调子，不进仓库、不进安装包；屏上那个沙漏是 `src/layout.rs` 用矢量画的。
- **`build/icon.png`**：本仓库自绘，随 MIT 一起授权。

## 图标与命名

「Kindle」是 Amazon 的商标。本项目与 Amazon 无关，只是**给已经买到手的一台越狱设备
写了个客户端**，不使用任何 Amazon 素材、不修改固件、不绕过任何购买流程。如果你要
二次分发，建议在名字里保留「for Kindle」这类描述性用法，别做成官方口吻。
