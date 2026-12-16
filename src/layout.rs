// 看板版式：把一个 block 数组排成一屏，直接产出灰度像素。
//
// 这套排版原来写在 CSS 里（浏览器负责），现在必须在 Rust 里重做一遍 ——
// 因为不再有浏览器。所以这里的数值不是随便定的，都是从原来那份样式表逐条
// 搬过来的，并按「设计宽度 618 CSS px」等比缩放到设备真实像素。
//
// 为什么留一个设计宽度：1236 宽的屏上如果直接按 34px 排正文，字只有指甲盖大；
// 原来的做法是用 618 宽排版再整体放大 2 倍。等比缩放保住了视觉比例，
// 也让 1860 宽的 Scribe 之类自动变成 3 倍，不用为每种机型调字号。

use chrono::Timelike;
use serde_json::Value as J;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::fonts::FontSet;
use crate::text::{chevron, draw_text, hline, Metrics};

const DESIGN_W: f32 = 618.0;

const INK: u8 = 0;
const GRAY: u8 = 85;
const MID: u8 = 119;
const SOFT: u8 = 112; // 辅助文字（刻度、脚注、说明）原来 136，在实屏上偏浅，压到 112 提可读性
const LINK: u8 = 63;

#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct Rendered {
    pub gray: Vec<u8>,
    pub back: Rect,
    pub reload: Rect,
    /// 本次实际用的整体缩放（1.0 = 没缩）。排不下时它会小于 1，
    /// 日志里带着它，一眼就知道「是内容太多，还是版式写胖了」。
    pub scale: f32,
}

#[derive(Clone)]
struct Txt {
    x: f32,
    y: f32, // 行盒顶部
    s: String,
    size: f32,
    bold: bool,
    color: u8,
    letter: f32,
    lh: f32,
    strike: bool,
    right: Option<f32>, // Some(右边界的 x) 时右对齐
}

#[derive(Clone)]
enum Op {
    T(Txt),
    Chevron { x: f32, y: f32, w: f32, h: f32 },
    Rule { y: f32, thick: f32 },
    // 只有记录、不绘制：用于把某个文本的 bbox 留给设备判触点
    MarkText { tag: &'static str, x: f32, y: f32, w: f32, h: f32 },
    // 实心矩形（柱子、进度条、轨道）。不做抗锯齿 —— 墨水屏上直角边
    // 一旦糊成中间灰，看起来就是「没印实」。
    Fill { x: f32, y: f32, w: f32, h: f32, color: u8, radius: f32 },
    // 任意多边形：沙漏的三角、时间轨的指针。fill/stroke 二选一或都要。
    Poly { pts: Vec<(f32, f32)>, fill: Option<u8>, stroke: Option<(u8, f32)> },
    // 三次贝塞尔：沙漏的玻璃是双曲面，用直线画出来是「两个三角瓶」，
    // 弧线才有玻璃的收腰感。首点是 start，后面每段是 (控制点1, 控制点2, 终点)。
    Curve {
        start: (f32, f32),
        segs: Vec<((f32, f32), (f32, f32), (f32, f32))>,
        close: bool,
        fill: Option<u8>,
        stroke: Option<(u8, f32)>,
    },
}


// ---------------------------------------------------------------- 时间卡的公共件

/// 秒 → 「2 小时 13 分」/「43 分」
fn hm_sec(sec: f64) -> String {
    let m = (sec.max(0.0) / 60.0).round() as i64;
    if m >= 60 {
        format!("{} 小时 {} 分", m / 60, m % 60)
    } else {
        format!("{} 分", m)
    }
}

fn hm_min(m: u64) -> String {
    hm_sec(m as f64 * 60.0)
}

/// 一个矩形的四个角（顺时针）。给「只描边不填充」的地方用。
fn rect_pts(x: f32, y: f32, w: f32, h: f32) -> Vec<(f32, f32)> {
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

fn s(v: &J, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn rows(v: &J) -> Vec<(String, String)> {
    v.get("rows")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .map(|r| {
                    let arr = r.as_array();
                    (
                        arr.and_then(|x| x.first()).map(|x| x.as_str().unwrap_or("").to_string()).unwrap_or_default(),
                        arr.and_then(|x| x.get(1)).map(|x| x.as_str().unwrap_or("").to_string()).unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[allow(dead_code)]
struct Ctx<'a> {
    fs: &'a FontSet,
    ops: Vec<Op>,
    y: f32,
    pad_l: f32,
    pad_r: f32,
    // 字号（已按设备像素缩放）
    base: f32,
    small: f32,
    tiny: f32,
    g: f32,
    link: f32,
    w: f32,
    k: f32,
    max_w: f32,
}

impl<'a> Ctx<'a> {
    fn m(&self, size: f32, bold: bool, letter: f32) -> Option<Metrics<'a>> {
        Metrics::new(self.fs, size, bold, letter)
    }

    fn width(&self, text: &str, size: f32, bold: bool, letter: f32) -> f32 {
        self.m(size, bold, letter).map(|m| m.width(text)).unwrap_or(0.0)
    }

    fn push(&mut self, t: Txt) {
        self.ops.push(Op::T(t));
    }

    /// 在当前 y 上写一行。右对齐传 right（右边界 x）。
    fn line(&mut self, x: f32, s: String, size: f32, bold: bool, color: u8, lh: f32, right: Option<f32>) {
        self.ops.push(Op::T(Txt { x, y: self.y, s, size, bold, color, letter: 0.0, lh, strike: false, right }));
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: u8, radius: f32) {
        self.ops.push(Op::Fill { x, y, w, h, color, radius });
    }

    /// 把一段字裁到给定宽度，末尾加省略号。名字长的 App（「Google Chrome
    /// 辅助程序（渲染器）」）不裁就会把右边的数字顶出屏幕。
    fn fit(&self, t: &str, size: f32, maxw: f32) -> String {
        if self.width(t, size, false, 0.0) <= maxw {
            return t.to_string();
        }
        let mut out = String::new();
        for c in t.chars() {
            let mut cand = out.clone();
            cand.push(c);
            if self.width(&(cand.clone() + "…"), size, false, 0.0) > maxw {
                break;
            }
            out = cand;
        }
        out.push('…');
        out
    }
}

struct Plan {
    ops: Vec<Op>,
    tail_start: usize,
    tail_y0: f32,
    total: f32,
    k: f32,
    link: f32,
    pad_l: f32,
    pad_r: f32,
    pad_t: f32,
    pad_b: f32,
    nav_lh: f32,
    foot_lh: f32,
    nav_gap: f32,
}

fn plan(fs: &FontSet, state: &J, blocks: &[J], w: u32, ks: f32) -> Plan {
    let k = w as f32 / DESIGN_W * ks;

    let base_css = state.get("base").and_then(|v| v.as_f64()).unwrap_or(34.0).clamp(16.0, 64.0) as f32;
    let small_css = (base_css - 6.0).max(14.0);
    let tiny_css = (base_css - 11.0).max(12.0);
    let g_css = (base_css / 3.0).round();
    let link_css = (base_css - 13.0).max(15.0);

    let base = base_css * k;
    let small = small_css * k;
    let tiny = tiny_css * k;
    let g = g_css * k;
    let link = link_css * k;
    // 每张卡在控制台里能单独调高度（h）与大小（scale）。循环里会按块把下面这几个
    // 字号/间距 shadow 成缩放后的值，所以先留一份「全局默认」给空态与页脚用。
    let (base0, small0, tiny0, g0, k0) = (base, small, tiny, g, k);

    let pad_l = 20.0 * k;
    let pad_r = 20.0 * k;
    let pad_t = 16.0 * k;
    let pad_b = 14.0 * k;

    let nav_gap = (g * 0.6).round();

    let mut ctx = Ctx {
        fs,
        ops: Vec::new(),
        y: 0.0,
        pad_l,
        pad_r,
        base,
        small,
        tiny,
        g,
        link,
        w: w as f32,
        k,
        max_w: w as f32 - pad_l - pad_r,
    };

    let max_w = ctx.max_w;

    if blocks.is_empty() {
        ctx.push(Txt {
            x: pad_l,
            y: 0.0,
            s: "还没有任何内容源。在电脑上打开控制台，加一条。".into(),
            size: small,
            bold: false,
            color: GRAY,
            letter: 0.0,
            lh: small * 1.32,
            strike: false,
            right: None,
        });
        ctx.y += small * 1.32;
    }

    for (i, b) in blocks.iter().enumerate() {
        let kind = s(b, "kind");
        let is_div = kind == "divider";

        // 控制台右侧拖把手写进来的两个数：h = 高度倍数、scale = 整体大小倍数
        let hf = b
            .get("h")
            .and_then(|x| x.as_f64())
            .unwrap_or(1.0)
            .clamp(0.6, 3.0) as f32;
        let sc_raw = b
            .get("scale")
            .and_then(|x| x.as_f64())
            .unwrap_or(1.0)
            .clamp(0.7, 1.6) as f32;
        // 高度调到 1 以下时只留白不够（内容会顶出去）——按比例把整块缩下来才真的变矮
        let sc = (if hf < 1.0 { sc_raw * hf } else { sc_raw }).clamp(0.55, 2.2);

        if is_div {
            // 分割线现在是独立的一块：位置由它在 sources 里的次序决定，
            // 上下拖改它占的留白、左右拖改线条粗细。
            if i > 0 {
                ctx.y += (g0 + 4.0 * k) * hf;
            }
            ctx.ops.push(Op::Rule {
                y: ctx.y,
                thick: (3.0 * k * sc_raw).clamp(1.0, 12.0 * k),
            });
            ctx.y += g0 * hf;
            continue;
        }

        // 前面没有分割线的普通卡之间留一点缝，别贴在一起（有分割线时由它带留白）
        let prev_div = i > 0 && s(&blocks[i - 1], "kind") == "divider";
        if i > 0 && !prev_div {
            ctx.y += g0;
        }

        // 本块自己的字号与间距（split 之后的副本，循环结束自动失效）
        let base = base0 * sc;
        let small = small0 * sc;
        let tiny = tiny0 * sc;
        let g = g0 * sc;
        // 图形类（沙漏、热图格子）内部是按 k 画的，跟着一起缩放才叫「整张卡变大」
        let k = k0 * sc;
        let y_blk = ctx.y;

        // ---- 标题（含右侧小注）
        let title = s(b, "title");
        if !title.is_empty() {
            let lh = small * 1.32;
            let tw = ctx.width(&title, small, true, 0.0);
            ctx.push(Txt {
                x: pad_l,
                y: ctx.y,
                s: title,
                size: small,
                bold: true,
                color: INK,
                letter: 0.0,
                lh,
                strike: false,
                right: None,
            });
            let note = s(b, "note");
            if !note.is_empty() {
                ctx.push(Txt {
                    x: pad_l + tw + 10.0 * k,
                    y: ctx.y,
                    s: note,
                    size: tiny,
                    bold: false,
                    color: GRAY,
                    letter: 0.0,
                    lh,
                    strike: false,
                    right: None,
                });
            }
            ctx.y += lh + (g * 0.7).round();
        }

        // ---- 主体
        match kind.as_str() {
            "clock" => {
                let big_css = (base_css * 2.9).min(160.0);
                let big = big_css * k;
                let lh = big * 1.02;
                let big_text = s(b, "big");
                ctx.push(Txt {
                    x: pad_l,
                    y: ctx.y,
                    s: big_text,
                    size: big,
                    bold: true,
                    color: INK,
                    letter: 1.0 * k,
                    lh,
                    strike: false,
                    right: None,
                });
                ctx.y += lh;
                let sub = s(b, "sub");
                if !sub.is_empty() {
                    ctx.y += 2.0 * k;
                    let slh = small * 1.32;
                    ctx.push(Txt {
                        x: pad_l,
                        y: ctx.y,
                        s: sub,
                        size: small,
                        bold: false,
                        color: 51,
                        letter: 0.0,
                        lh: slh,
                        strike: false,
                        right: None,
                    });
                    ctx.y += slh;
                }
                for (kk, vv) in rows(b) {
                    let lh = base * 1.34;
                    ctx.push(Txt {
                        x: pad_l,
                        y: ctx.y,
                        s: kk,
                        size: tiny,
                        bold: false,
                        color: GRAY,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: None,
                    });
                    ctx.push(Txt {
                        x: 0.0,
                        y: ctx.y,
                        s: vv,
                        size: base,
                        bold: true,
                        color: INK,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: Some(w as f32 - pad_r),
                    });
                    ctx.y += lh;
                }
            }

            "list" => {
                let items = b.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                if items.is_empty() {
                    // 空清单：给出可操作的提示，而不是留白
                    let lh = small * 1.32;
                    ctx.push(Txt {
                        x: pad_l,
                        y: ctx.y,
                        s: "清单是空的，在电脑上填两条".into(),
                        size: small,
                        bold: false,
                        color: GRAY,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: None,
                    });
                    ctx.y += lh;
                }
                for it in &items {
                    let done = it.get("done").and_then(|x| x.as_bool()).unwrap_or(false);
                    let t = s(it, "t");
                    let n = s(it, "n");
                    let lh = base * 1.34;
                    let mk = if done { "●" } else { "○" };
                    let mkw = ctx.width(mk, small, false, 0.0);
                    ctx.push(Txt {
                        x: pad_l,
                        y: ctx.y,
                        s: mk.into(),
                        size: small,
                        bold: false,
                        color: INK,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: None,
                    });
                    ctx.push(Txt {
                        x: pad_l + mkw + 8.0 * k,
                        y: ctx.y,
                        s: t,
                        size: base,
                        bold: false,
                        color: if done { MID } else { INK },
                        letter: 0.0,
                        lh,
                        strike: done,
                        right: None,
                    });
                    if !n.is_empty() {
                        ctx.push(Txt {
                            x: 0.0,
                            y: ctx.y,
                            s: n,
                            size: tiny,
                            bold: false,
                            color: GRAY,
                            letter: 0.0,
                            lh,
                            strike: false,
                            right: Some(w as f32 - pad_r),
                        });
                    }
                    ctx.y += lh;
                }
            }

            "kv" => {
                for (kk, vv) in rows(b) {
                    let lh = base * 1.34;
                    if !kk.is_empty() {
                        ctx.push(Txt {
                            x: pad_l,
                            y: ctx.y,
                            s: kk.clone(),
                            size: tiny,
                            bold: false,
                            color: GRAY,
                            letter: 0.0,
                            lh,
                            strike: false,
                            right: None,
                        });
                    }
                    ctx.push(Txt {
                        x: if kk.is_empty() { pad_l } else { 0.0 },
                        y: ctx.y,
                        s: vv,
                        size: base,
                        bold: true,
                        color: INK,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: if kk.is_empty() { None } else { Some(w as f32 - pad_r) },
                    });
                    ctx.y += lh;
                }
            }


            // ---------------- 每小时活跃度：24 列 × 2 行热图方格
            //
            // 原来是「标签行 + 柱子行」各来两遍，眼睛要先找标签、再找柱子，
            // 中间还夹着一行字，整块看上去五六行。现在压成两行格子：上一行
            // AI、下一行人，一格一小时，格子越黑那小时越满。
            //
            // 空小时也画格子 —— 不画的话「凌晨那几个空档」和「卡片到这里就
            // 结束了」看起来一模一样。没用过的小时是极浅底，用过的按分钟数
            // 分档变深（满格 60 分钟是固定刻度，不随今天忙不忙浮动）。
            "hours" => {
                let nums = |key: &str| -> Vec<f64> {
                    b.get(key)
                        .and_then(|x| x.as_array())
                        .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
                        .unwrap_or_default()
                };
                let ai = nums("ai");
                let hu = nums("human");
                let peak = b.get("peak").and_then(|x| x.as_u64()).unwrap_or(0);
                let ai_t = b.get("ai_total").and_then(|x| x.as_u64()).unwrap_or(0);
                let hu_t = b.get("human_total").and_then(|x| x.as_u64()).unwrap_or(0);
                let ok = b.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);

                // 顶行只说一件事：哪一小时最满。原来这里右边还挂一句
                // 「AI 1 小时 46 分 · 人 2 小时 11 分」，它跟下面的刻度说明同一侧、
                // 字又长，一挤就压到「每格 60 分」上（实测糊成一团）。
                // 累计时长各自挪到那一行的行尾，数字跟着 AI / 人 走，不用在两条线之间找对应。
                let lh = base * 1.30;
                ctx.line(pad_l, format!("最忙：{} 点", peak), base, true, INK, lh, None);
                ctx.line(
                    0.0,
                    "每格 60 分".to_string(),
                    tiny,
                    false,
                    SOFT,
                    lh,
                    Some(w as f32 - pad_r),
                );
                ctx.y += lh + (g * 0.35).round();

                let label_w = 26.0 * k;
                // 缝要够宽：24 格挤在一起、缝只有 2px 时，整排看着就是一条灰带，
                // 「一格一小时」这件事得靠缝说清
                let gap = 3.4 * k;
                let ai_lbl = hm_min(ai_t);
                let hu_lbl = if ok { hm_min(hu_t) } else { "读不到".to_string() };
                // 行尾宽度写死上限（tiny 下「6 小时 29 分」约 110k），
                // 不靠文字测量反算 —— 实测测出来的值和真正画出来的对不上，
                // 格子就会一直画到字底下，字压在最后几格上。
                let tail_w = 122.0 * k;
                let cellw = (max_w - label_w - 5.0 * k - tail_w).max(120.0 * k);
                let bw = ((cellw - gap * 23.0) / 24.0).max(3.0 * k);
                let gh = 18.0 * k;
                let rgap = 5.5 * k;
                let now_h = chrono::Local::now().hour() as usize;

                let band = |v: f64, future: bool| -> u8 {
                    if future {
                        246 // 还没到的钟点：留个浅格子，位置不能缺
                    } else if v <= 0.0 {
                        216 // 到了、但没干活：明显一块灰，一眼看出这块是空的
                    } else if v < 12.0 {
                        207
                    } else if v < 26.0 {
                        176
                    } else if v < 41.0 {
                        132
                    } else if v < 56.0 {
                        78
                    } else {
                        0
                    }
                };

                let rows_def: [(&str, &Vec<f64>, bool); 2] =
                    [("AI", &ai, true), ("人", &hu, ok)];
                for (ri, (name, vals, on)) in rows_def.iter().enumerate() {
                    let top = ctx.y;
                    let llh = tiny * 1.25;
                    // 行尾：这一排自己的累计时长，跟格子垂直居中对齐。
                    // 用显式 x 而不是右对齐：格子右端是算出来的，字也从同一处起，
                    // 两者不可能再叠在一起（右对齐那条路已经在真机上翻过车）。
                    let x0 = pad_l + label_w + 5.0 * k;
                    let tail_x = x0 + 24.0 * bw + 23.0 * gap + 9.0 * k;
                    ctx.ops.push(Op::T(Txt {
                        x: tail_x,
                        y: top + (gh - llh) * 0.5 + 1.0 * k,
                        s: if ri == 0 { ai_lbl.clone() } else { hu_lbl.clone() },
                        size: tiny,
                        bold: false,
                        color: if *on { GRAY } else { 168 },
                        letter: 0.0,
                        lh: llh,
                        strike: false,
                        right: None,
                    }));
                    ctx.ops.push(Op::T(Txt {
                        x: pad_l,
                        y: top + (gh - llh) * 0.5,
                        s: name.to_string(),
                        size: tiny,
                        bold: false,
                        color: if *on { GRAY } else { 168 },
                        letter: 0.0,
                        lh: llh,
                        strike: false,
                        right: None,
                    }));
                    for i in 0..24 {
                        let x = x0 + i as f32 * (bw + gap);
                        let v = vals.get(i).copied().unwrap_or(0.0);
                        let future = i > now_h;
                        if !*on {
                            // 这一排没数据（屏幕时间读不到）：统一最浅，别假装有
                            ctx.fill(x, top, bw, gh, band(0.0, future), 0.0);
                        } else {
                            ctx.fill(x, top, bw, gh, band(v, future), 0.0);
                        }
                    }
                    ctx.y = top + gh + if ri == 0 { rgap } else { 0.0 };
                }

                // 刻度：只打 0/6/12/18；右端说清满格是多少分钟，
                // 否则「全黑」到底是 40 分还是 60 分没人知道。
                let alh = tiny * 1.25;
                let x0 = pad_l + label_w + 5.0 * k;
                let ty = ctx.y + 2.5 * k;
                for i in [0usize, 6, 12, 18] {
                    ctx.ops.push(Op::T(Txt {
                        x: x0 + i as f32 * (bw + gap),
                        y: ty,
                        s: i.to_string(),
                        size: tiny,
                        bold: false,
                        color: SOFT,
                        letter: 0.0,
                        lh: alh,
                        strike: false,
                        right: None,
                    }));
                }
                // 当前小时：刻度带上一道实心小方块，找「现在」比数格子快
                ctx.fill(
                    x0 + now_h as f32 * (bw + gap) + bw * 0.5 - 1.5 * k,
                    ty + alh * 0.42,
                    3.0 * k,
                    3.0 * k,
                    INK,
                    0.0,
                );
                ctx.y = ty + alh;
            }

            // ---------------- 屏幕时间：每个软件一条，像手机上那份
            "screen" => {
                let ok = b.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                if !ok {
                    // 读不到就照实说，不画一排零（一排零会让人以为今天真的没动电脑）
                    let why = s(b, "why");
                    let msg = if why.is_empty() {
                        "读不到屏幕时间：系统库为空".to_string()
                    } else {
                        why
                    };
                    let lh = small * 1.4;
                    let m = ctx.m(small, false, 0.0);
                    let lines = match &m {
                        Some(mm) => mm.wrap(&msg, max_w),
                        None => vec![msg.clone()],
                    };
                    for line in lines {
                        ctx.line(pad_l, line, small, false, 51, lh, None);
                        ctx.y += lh;
                    }
                } else {
                    let total = b.get("total").and_then(|x| x.as_i64()).unwrap_or(0);
                    let n = b.get("n_apps").and_then(|x| x.as_u64()).unwrap_or(0);
                    let yday = b.get("yesterday").and_then(|x| x.as_i64()).unwrap_or(0);
                    let lh = base * 1.3;
                    ctx.line(pad_l, hm_sec(total as f64), base * 1.15, true, INK, lh, None);
                    // 「共 N 个」不是「N 个」：卡上只放前几条，写成总数会让人
                    // 以为屏幕时间就这么多。
                    let src = s(b, "src");
                    let src_txt = if src.is_empty() { "系统库".to_string() } else { src };
                    let note = if total <= 0 {
                        "今天还没有记录".to_string()
                    } else if yday > 60 {
                        format!("共 {} 个 · 昨天 {}", n, hm_sec(yday as f64))
                    } else {
                        format!("共 {} 个 · {}", n, src_txt)
                    };
                    ctx.line(0.0, note, tiny, false, GRAY, lh, Some(w as f32 - pad_r));
                    ctx.y += lh + (g * 0.35).round();

                    let apps = b.get("apps").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                    let name_w = (max_w * 0.33).min(180.0 * k);
                    // 右列宽按「实际最长的那个时长」算：「1 小时 14 分」比「21 分」宽一倍，
                    // 写死 74px 的话第一条的长时长会压到进度条上
                    let val_w = apps
                        .iter()
                        .map(|a| {
                            let s = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
                            ctx.width(&hm_sec(s), tiny, true, 0.0)
                        })
                        .fold(ctx.width("22 分", tiny, true, 0.0), f32::max);
                    let tx = pad_l + name_w + 9.0 * k;
                    let tw = (w as f32 - pad_r - val_w - 8.0 * k) - tx;
                    let rh = small * 1.38;
                    let mxa = apps
                        .iter()
                        .filter_map(|a| a.get(1).and_then(|v| v.as_f64()))
                        .fold(1.0f64, f64::max);
                    for a in apps.iter() {
                        let nm = a.get(0).and_then(|v| v.as_str()).unwrap_or("?").to_string();
                        let secs = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
                        let label = ctx.fit(&nm, small, name_w - 4.0 * k);
                        ctx.line(pad_l, label, small, false, INK, rh, None);
                        // 条子按「占第一名多少」画：全按总计画，除第一名外都只剩一根线
                        let frac = (secs / mxa).clamp(0.0, 1.0) as f32;
                        let by = ctx.y + rh * 0.5 - 3.5 * k;
                        ctx.fill(tx, by, tw, 7.0 * k, 210, 3.5 * k);
                        ctx.fill(tx, by, (tw * frac).max(3.5 * k), 7.0 * k, INK, 3.5 * k);
                        ctx.line(0.0, hm_sec(secs), tiny, true, INK, rh, Some(w as f32 - pad_r));
                        ctx.y += rh;
                    }
                }
            }

            // ---------------- 沙漏：上面剩多少沙，下面就漏了多少
            //
            // 一只沙漏只有三件事要说清：现在漏到哪、还剩多少、离结束还有多远。
            // 形状上花了功夫的原因很实际 —— 之前那版画出来像「漏斗加黑方块」，
            // 因为在锥形瓶里算错了沙面宽度（见下），满沙时下半瓶就成了一块矩形。
            //
            // 灰度是这里唯一的颜料：墨水屏没有透明度，玻璃的反光只能用「比纸略深
            // 的一条」去暗示。五种风格共用同一套沙量计算，差别只在轮廓与装饰。
            "hourglass" => {
                let pct = b.get("pct").and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                let left = b.get("left").and_then(|x| x.as_i64()).unwrap_or(0);
                let gone = b.get("gone").and_then(|x| x.as_i64()).unwrap_or(0);
                let size = b.get("size").and_then(|x| x.as_f64()).unwrap_or(1.0).clamp(0.6, 1.6) as f32;
                let style = s(b, "style");

                // 高宽比 1.7：双锥瓶太矮就成了沙漏形状的「饼」
                let gw = 80.0 * k * size;
                let gh = 112.0 * k * size;
                let x0 = pad_l + 7.0 * k;
                // 不同风格在上方占的高度不同：哥特要罩一只尖拱窗，得先让出窗尖的位置，
                // 否则拱顶会压在卡片标题上（实测压过，字和框糊成一团）
                let pad_top = match style.as_str() {
                    "gothic" => 32.0 * k,
                    "tech" => 14.0 * k,
                    _ => 10.0 * k,
                };
                let y0 = ctx.y + pad_top;
                let y1 = y0 + gh;
                let cx = x0 + gw * 0.5;
                let neck = y0 + gh * 0.5;
                let hw = gw * 0.5;

                // 玻璃内壁：上瓶 t=0 在顶端、t=1 在脖子；下瓶 t=0 在脖子、t=1 在底。
                // inward 是收腰系数（0 = 直锥）。**轮廓和沙堆必须共用这一个函数**：
                // 上一版轮廓走贝塞尔弧、沙堆走直锥，弧线在腰处往里收、直锥不收，
                // 沙子的上沿就从玻璃两侧撑了出去 —— 看着就是「沙子掉到瓶子外面」。
                let inward = match style.as_str() {
                    "minimal" | "tech" | "gothic" => 0.0,
                    _ => 0.16,
                };
                let pinch = |t: f32| -> f32 {
                    let t = t.clamp(0.0, 1.0);
                    1.0 - inward * (std::f32::consts::PI * t).sin()
                };
                let wall_up = |t: f32| -> f32 {
                    let t = t.clamp(0.0, 1.0);
                    hw * (1.0 - t) * pinch(t)
                };
                let wall_dn = |t: f32| -> f32 {
                    let t = t.clamp(0.0, 1.0);
                    hw * t * pinch(t)
                };

                // 沙量：时间比例直接当高度比例，不做体积换算（三次方口径会把
                // 「已过 66%」压到脖子边只剩一撮，读起来像早漏光了）。
                // 下瓶沙堆：堆高 = 漏下去的那一份，所以从瓶底往上长。
                // 写成 neck + pct*… 就反了 —— 已过 4% 时下半瓶会是满的。
                let ys2 = y1 - (y1 - neck) * pct;   // 下瓶沙堆顶

                // 沙一律比玻璃内缩一道白边：满沙时轮廓还在，才看得出「玻璃里装着沙」
                let inset = 2.2 * k;
                let ns = 14usize;

                // 沙的两侧贴着玻璃内壁取样，随收腰一起弯。只在上下两端写顶点、
                // 中间拉直线的话，弧形玻璃里沙子就会鼓出来（沙子不可能比瓶子宽）。
                let up_pts: Vec<(f32, f32)> = {
                    let mut v = Vec::with_capacity(ns * 2 + 2);
                    for i in 0..=ns {
                        let t = pct + (1.0 - pct) * i as f32 / ns as f32;
                        v.push((cx - (wall_up(t) - inset).max(0.0), y0 + (neck - y0) * t));
                    }
                    for i in (0..=ns).rev() {
                        let t = pct + (1.0 - pct) * i as f32 / ns as f32;
                        v.push((cx + (wall_up(t) - inset).max(0.0), y0 + (neck - y0) * t));
                    }
                    v
                };
                let dn_t0 = 1.0 - pct; // 沙堆顶在参数 t 上的位置（t=0 脖子、t=1 瓶底）
                let dn_pts: Vec<(f32, f32)> = {
                    let mut v = Vec::with_capacity(ns * 2 + 2);
                    for i in 0..=ns {
                        let t = dn_t0 + (1.0 - dn_t0) * i as f32 / ns as f32;
                        v.push((cx - (wall_dn(t) - inset).max(0.0), neck + (y1 - neck) * t));
                    }
                    for i in (0..=ns).rev() {
                        let t = dn_t0 + (1.0 - dn_t0) * i as f32 / ns as f32;
                        v.push((cx + (wall_dn(t) - inset).max(0.0), neck + (y1 - neck) * t));
                    }
                    v
                };

                let sand_up = if style == "minimal" { 140u8 } else { INK };
                let sand_dn = if style == "minimal" { 118u8 } else { INK };

                // 玻璃轮廓：跟沙堆同一套采样点，描出来的壁一定把沙包在里面
                let outline = |up: bool, c: u8, sw: f32| -> Op {
                    let mut pts = Vec::with_capacity(ns * 2 + 2);
                    for i in 0..=ns {
                        let t = i as f32 / ns as f32;
                        let (w, y) = if up {
                            (wall_up(t), y0 + (neck - y0) * t)
                        } else {
                            (wall_dn(t), neck + (y1 - neck) * t)
                        };
                        pts.push((cx - w, y));
                    }
                    for i in (0..=ns).rev() {
                        let t = i as f32 / ns as f32;
                        let (w, y) = if up {
                            (wall_up(t), y0 + (neck - y0) * t)
                        } else {
                            (wall_dn(t), neck + (y1 - neck) * t)
                        };
                        pts.push((cx + w, y));
                    }
                    // 显式回到首点：Op::Poly 描边只连相邻点、不会自己闭合。
                    // 少了这一下，空着的上瓶就只剩两条斜线（顶盖那条边不存在），
                    // 跟下瓶的黑三角合起来正好是个「X 加三角」——用户两次都指出这个。
                    if let Some(first) = pts.first().copied() {
                        pts.push(first);
                    }
                    Op::Poly { pts, fill: None, stroke: Some((c, sw)) }
                };

                match style.as_str() {
                    // ---- 简洁：两根横线 + 细折线瓶身，沙用灰不用黑
                    "minimal" => {
                        ctx.fill(x0 - 3.0 * k, y0 - 2.4 * k, gw + 6.0 * k, 2.0 * k, INK, 0.0);
                        ctx.fill(x0 - 3.0 * k, y1 + 0.4 * k, gw + 6.0 * k, 2.0 * k, INK, 0.0);
                        ctx.ops.push(Op::Poly { pts: up_pts.clone(), fill: Some(sand_up), stroke: None });
                        ctx.ops.push(Op::Poly { pts: dn_pts.clone(), fill: Some(sand_dn), stroke: None });
                        ctx.ops.push(outline(true, 155, 1.1 * k));
                        ctx.ops.push(outline(false, 155, 1.1 * k));
                        // 沙流：一根极细的线，多了就吵
                        ctx.fill(cx - 0.4 * k, neck, 0.8 * k, (ys2 - neck).max(0.0), 110, 0.0);
                    }
                    // ---- 科技：四角括号 + 左侧刻度 + 双线数据流
                    "tech" => {
                        let sw = 1.5 * k;
                        let arm = 11.0 * k;
                        let bx = x0 - 8.0 * k;
                        let by = y0 - 9.0 * k;
                        let bw2 = gw + 16.0 * k;
                        let bh2 = gh + 18.0 * k;
                        for (px, py, dx, dy) in [
                            (bx, by, 1.0, 1.0),
                            (bx + bw2, by, -1.0, 1.0),
                            (bx, by + bh2, 1.0, -1.0),
                            (bx + bw2, by + bh2, -1.0, -1.0),
                        ] {
                            let hx = if dx > 0.0 { px } else { px - arm };
                            let hy = if dy > 0.0 { py } else { py - sw };
                            ctx.fill(hx, hy, arm, sw, INK, 0.0);
                            let vx = if dx > 0.0 { px } else { px - sw };
                            let vy = if dy > 0.0 { py } else { py - arm };
                            ctx.fill(vx, vy, sw, arm, INK, 0.0);
                        }
                        ctx.ops.push(Op::Poly { pts: up_pts.clone(), fill: Some(INK), stroke: None });
                        ctx.ops.push(Op::Poly { pts: dn_pts.clone(), fill: Some(INK), stroke: None });
                        // 直线锥：科技感来自「直」，弧线反而像古典
                        ctx.ops.push(outline(true, INK, 1.5 * k));
                        ctx.ops.push(outline(false, INK, 1.5 * k));
                        // 腰部横杠：没有它，上瓶空线 + 下瓶黑锥就是两条交叉线，
                        // 看着像「X 加三角」而不是沙漏
                        ctx.fill(cx - 5.0 * k, neck - 0.9 * k, 10.0 * k, 1.8 * k, INK, 0.0);
                        // 左侧 5 条刻度（每 1/6 天一格）
                        for i in 1..6 {
                            let yy = y0 + gh * i as f32 / 6.0;
                            ctx.fill(x0 - 7.0 * k, yy - 0.8 * k, 7.0 * k, 1.6 * k, INK, 0.0);
                        }
                        // 沙流：两条细线，中间空一格，像一串数据在下落
                        let fl = (ys2 - neck).max(0.0);
                        ctx.fill(cx - 2.2 * k, neck, 0.9 * k, fl, INK, 0.0);
                        ctx.fill(cx + 1.3 * k, neck, 0.9 * k, fl, INK, 0.0);
                    }
                    // ---- 哥特：一只尖拱窗框把沙漏罩住，窗尖一枚十字
                    "gothic" => {
                        let fx0 = x0 - 9.0 * k;
                        let fx1 = x0 + gw + 9.0 * k;
                        let ftop = y0 - 17.0 * k;
                        let fbot = y1 + 9.0 * k;
                        let peak = y0 - 25.0 * k;
                        let lw = 1.9 * k;
                        // 两侧竖梃 + 底槛
                        ctx.fill(fx0, ftop, lw, fbot - ftop, INK, 0.0);
                        ctx.fill(fx1 - lw, ftop, lw, fbot - ftop, INK, 0.0);
                        ctx.fill(fx0, fbot - lw, fx1 - fx0, lw, INK, 0.0);
                        // 尖拱：两段弧收在窗尖
                        ctx.ops.push(Op::Curve {
                            start: (fx0, ftop),
                            segs: vec![
                                ((fx0 + 1.0 * k, ftop - 12.0 * k), (cx - 6.0 * k, peak + 2.0 * k), (cx, peak)),
                                ((cx + 6.0 * k, peak + 2.0 * k), (fx1 - 1.0 * k, ftop - 12.0 * k), (fx1, ftop)),
                            ],
                            close: false,
                            fill: None,
                            stroke: Some((INK, lw)),
                        });
                        // 窗尖十字
                        ctx.fill(cx - 0.7 * k, peak - 9.0 * k, 1.4 * k, 7.0 * k, INK, 0.0);
                        ctx.fill(cx - 3.4 * k, peak - 6.2 * k, 6.8 * k, 1.3 * k, INK, 0.0);
                        // 底部两只尖脚：哥特家具的脚不是平的
                        for sgn in [-1.0f32, 1.0] {
                            let bx = if sgn < 0.0 { fx0 } else { fx1 - 6.0 * k };
                            ctx.ops.push(Op::Poly {
                                pts: vec![
                                    (bx, fbot),
                                    (bx + 6.0 * k, fbot),
                                    (bx + 3.0 * k, fbot + 5.5 * k),
                                ],
                                fill: Some(INK),
                                stroke: None,
                            });
                        }
                        ctx.ops.push(Op::Poly { pts: up_pts.clone(), fill: Some(INK), stroke: None });
                        ctx.ops.push(Op::Poly { pts: dn_pts.clone(), fill: Some(INK), stroke: None });
                        // 瓶身用直线锥，窗框已经够繁，里面不能再加花
                        ctx.ops.push(outline(true, INK, 1.4 * k));
                        ctx.ops.push(outline(false, INK, 1.4 * k));
                        // 沙流：主柱 + 两侧飘丝
                        let fl = (ys2 - neck).max(0.0);
                        ctx.fill(cx - 0.8 * k, neck, 1.6 * k, fl, INK, 0.0);
                        for sgn in [-1.0f32, 1.0] {
                            ctx.ops.push(Op::Curve {
                                start: (cx, neck + 1.0 * k),
                                segs: vec![(
                                    (cx + sgn * 3.0 * k, neck + fl * 0.35),
                                    (cx + sgn * 4.2 * k, neck + fl * 0.75),
                                    (cx + sgn * 1.2 * k, ys2),
                                )],
                                close: false,
                                fill: None,
                                stroke: Some((110, 0.6 * k)),
                            });
                        }
                    }
                    // ---- 拟真：更鼓的玻璃 + 反光长条 + 上下平台 + 粗沙流
                    "real" => {
                        ctx.fill(x0 - 2.0 * k, y0 - 4.0 * k, gw + 4.0 * k, 3.4 * k, INK, 0.0);
                        ctx.fill(x0 - 2.0 * k, y1 + 0.6 * k, gw + 4.0 * k, 3.4 * k, INK, 0.0);
                        ctx.ops.push(Op::Poly { pts: up_pts.clone(), fill: Some(INK), stroke: None });
                        ctx.ops.push(Op::Poly { pts: dn_pts.clone(), fill: Some(INK), stroke: None });
                        // 反光：玻璃内侧一条浅灰长条，靠左三分之一处
                        ctx.ops.push(Op::Curve {
                            start: (x0 + gw * 0.26, y0 + gh * 0.07),
                            segs: vec![(
                                (x0 + gw * 0.20, y0 + gh * 0.22),
                                (x0 + gw * 0.22, y0 + gh * 0.36),
                                (x0 + gw * 0.30, y0 + gh * 0.46),
                            )],
                            close: false,
                            fill: None,
                            stroke: Some((212, 2.6 * k)),
                        });
                        ctx.ops.push(outline(true, INK, 2.3 * k));
                        ctx.ops.push(outline(false, INK, 2.3 * k));
                        // 沙流：中间实心粗，是「正在漏」最直白的表达
                        let fl = (ys2 - neck).max(0.0);
                        ctx.fill(cx - 1.2 * k, neck, 2.4 * k, fl, INK, 0.0);
                    }
                    // ---- 古典：木盘 + 立柱 + 轴帽 + 双曲面玻璃
                    _ => {
                        ctx.fill(x0 - 6.0 * k, y0 - 7.0 * k, gw + 12.0 * k, 4.6 * k, INK, 1.0 * k);
                        ctx.fill(x0 - 6.0 * k, y1 + 2.4 * k, gw + 12.0 * k, 4.6 * k, INK, 1.0 * k);
                        // 立柱：让木盘看着像卡在玻璃上的木框，而不是两道黑杠
                        for dx in [0.0f32, gw + 9.0 * k] {
                            ctx.fill(x0 - 6.0 * k + dx, y0 - 8.4 * k, 3.0 * k, 8.0 * k, INK, 1.0 * k);
                            ctx.fill(x0 - 6.0 * k + dx, y1 + 0.4 * k, 3.0 * k, 8.0 * k, INK, 1.0 * k);
                        }
                        ctx.ops.push(Op::Poly { pts: up_pts.clone(), fill: Some(INK), stroke: None });
                        ctx.ops.push(Op::Poly { pts: dn_pts.clone(), fill: Some(INK), stroke: None });
                        ctx.ops.push(outline(true, INK, 2.0 * k));
                        ctx.ops.push(outline(false, INK, 2.0 * k));
                        // 轴帽：脖子处一个小圆头，古典沙漏就靠它认得出来
                        ctx.fill(cx - 3.6 * k, neck - 1.6 * k, 7.2 * k, 3.2 * k, INK, 1.6 * k);
                        let fl = (ys2 - neck).max(0.0);
                        ctx.fill(cx - 0.8 * k, neck + 1.4 * k, 1.6 * k, (fl - 1.4 * k).max(0.0), INK, 0.0);
                    }
                }

                // 右侧读数：三行垂直居中于沙漏，压在顶上会显得头重脚轻
                let rx = x0 + gw + 22.0 * k;
                let l1 = base * 1.35;
                let l2 = small * 1.36;
                let l3 = tiny * 1.3;
                let block_h = l1 + 3.0 * k + l2 + l3;
                let mut ty = y0 + ((gh - block_h) * 0.5).max(0.0);
                ctx.ops.push(Op::T(Txt {
                    x: rx,
                    y: ty,
                    s: format!("已过 {:.0}%", pct * 100.0),
                    size: base,
                    bold: true,
                    color: INK,
                    letter: 0.0,
                    lh: l1,
                    strike: false,
                    right: None,
                }));
                ty += l1 + 3.0 * k;
                ctx.ops.push(Op::T(Txt {
                    x: rx,
                    y: ty,
                    s: format!("还剩 {}", hm_sec(left as f64)),
                    size: small,
                    bold: false,
                    color: 51,
                    letter: 0.0,
                    lh: l2,
                    strike: false,
                    right: None,
                }));
                ty += l2;
                ctx.ops.push(Op::T(Txt {
                    x: rx,
                    y: ty,
                    s: format!("已漏 {}", hm_sec(gone as f64)),
                    size: tiny,
                    bold: false,
                    color: GRAY,
                    letter: 0.0,
                    lh: l3,
                    strike: false,
                    right: None,
                }));

                ctx.y = y1 + 9.0 * k + g;
            }

            // ---------------- 今天走到哪：一条 24 小时的轨，指针是现在
            "dayrail" => {
                let pct = b.get("pct").and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                let _gone = b.get("gone").and_then(|x| x.as_i64()).unwrap_or(0);
                let left = b.get("left").and_then(|x| x.as_i64()).unwrap_or(0);
                let rh = 11.0 * k;
                let ry = ctx.y + 9.0 * k;
                ctx.fill(pad_l, ry, max_w, rh, 205, rh * 0.5);
                ctx.fill(pad_l, ry, (max_w * pct).max(rh * 0.5), rh, INK, rh * 0.5);
                // 整点切白缝：一眼数得出走到第几格，比刻度线清楚
                for i in 1..24 {
                    let x = pad_l + max_w * i as f32 / 24.0;
                    ctx.fill(x - 0.8 * k, ry, 1.6 * k, rh, 255, 0.0);
                }
                let mx = pad_l + max_w * pct;
                ctx.ops.push(Op::Poly {
                    pts: vec![(mx - 7.0 * k, ry - 10.0 * k), (mx + 7.0 * k, ry - 10.0 * k), (mx, ry - 1.0 * k)],
                    fill: Some(INK),
                    stroke: None,
                });
                let alh = tiny * 1.28;
                let ty = ry + rh + 3.0 * k;
                let ticks: [(usize, &str); 5] = [(0, "0"), (6, "6"), (12, "12"), (18, "18"), (24, "24")];
                for (i, label) in ticks {
                    let x = pad_l + max_w * i as f32 / 24.0;
                    let right = if i == 24 { Some(w as f32 - pad_r) } else { None };
                    ctx.ops.push(Op::T(Txt {
                        x,
                        y: ty,
                        s: label.to_string(),
                        size: tiny,
                        bold: false,
                        color: SOFT,
                        letter: 0.0,
                        lh: alh,
                        strike: false,
                        right,
                    }));
                }
                ctx.y = ty + alh + 2.0 * k;
                // 只留「还剩」：「已过 23 小时 47 分」跟标题旁的 23:47 是同一个数，
                // 一张卡里把同一个时间说两遍，等于没说。
                let lh = small * 1.36;
                ctx.line(0.0, format!("还剩 {}", hm_sec(left as f64)), small, false, 51, lh, Some(w as f32 - pad_r));
                ctx.y += lh;
            }

            // ---------------- 周月年：三条进度
            "periods" => {
                let rows = b.get("rows").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                let lw = 56.0 * k;
                let tx = pad_l + lw;
                let rh = small * 1.95;
                for r in rows.iter() {
                    let label = r.get(0).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let cnt = r.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let right = r.get(2).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let frac = r.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                    let rt = format!("{} · {}", cnt, right);
                    // 条子长度按右列实际宽度算：写死一列宽，遇上「344/365 · 剩 22 天」
                    // 这种长文就会压在条子上。
                    let rtw = ctx.width(&rt, tiny, false, 0.0);
                    let tw = (w as f32 - pad_r - rtw - 10.0 * k - tx).max(20.0 * k);
                    ctx.line(pad_l, label, small, true, INK, rh, None);
                    let by = ctx.y + rh * 0.5 - 4.0 * k;
                    ctx.fill(tx, by, tw, 8.0 * k, 208, 4.0 * k);
                    ctx.fill(tx, by, (tw * frac).max(4.0 * k), 8.0 * k, INK, 4.0 * k);
                    ctx.line(0.0, rt, tiny, false, GRAY, rh, Some(w as f32 - pad_r));
                    ctx.y += rh;
                }
            }

            // ---------------- 十二时辰
            "shichen" => {
                let big = s(b, "big");
                let idx = (b.get("idx").and_then(|x| x.as_u64()).unwrap_or(0) as usize) % 12;
                let pct = b.get("pct").and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                let left = b.get("left").and_then(|x| x.as_i64()).unwrap_or(0);
                let span = s(b, "span");
                let next = s(b, "next");
                let blh = base * 1.95;
                ctx.line(pad_l, big, base * 1.9, true, INK, blh, None);
                ctx.line(0.0, format!("还剩 {}", hm_sec(left as f64)), small, false, 51, blh, Some(w as f32 - pad_r));
                ctx.y += blh + (g * 0.4).round();

                // 十二格：过了的浅灰、当下一格实心（按进度填）、没到的只描边
                let gap = 3.0 * k;
                let sw2 = ((max_w - gap * 11.0) / 12.0).max(1.0);
                let sh = 13.0 * k;
                for i in 0..12 {
                    let x = pad_l + i as f32 * (sw2 + gap);
                    if i < idx {
                        ctx.fill(x, ctx.y, sw2, sh, 150, 1.5 * k);
                    } else if i == idx {
                        ctx.fill(x, ctx.y, sw2, sh, 215, 1.5 * k);
                        ctx.fill(x, ctx.y, (sw2 * pct).max(1.5 * k), sh, INK, 1.5 * k);
                    } else {
                        ctx.ops.push(Op::Poly {
                            pts: rect_pts(x, ctx.y, sw2, sh),
                            fill: None,
                            stroke: Some((170, 1.2 * k)),
                        });
                    }
                }
                ctx.y += sh + 4.0 * k;
                let lh = tiny * 1.36;
                ctx.line(pad_l, span, tiny, false, GRAY, lh, None);
                ctx.line(0.0, next, tiny, false, GRAY, lh, Some(w as f32 - pad_r));
                ctx.y += lh;
            }

            _ => {
                let body = s(b, "text");
                let err = b.get("err").and_then(|x| x.as_bool()).unwrap_or(false);
                let text = if err { format!("！{}", body) } else { body };
                let lh = base * 1.4;
                let m = ctx.m(base, false, 0.0);
                let lines = match &m {
                    Some(mm) => mm.wrap(&text, max_w),
                    None => text.split('\n').map(|x| x.to_string()).collect(),
                };
                for line in lines {
                    ctx.push(Txt {
                        x: pad_l,
                        y: ctx.y,
                        s: line,
                        size: base,
                        bold: false,
                        color: INK,
                        letter: 0.0,
                        lh,
                        strike: false,
                        right: None,
                    });
                    ctx.y += lh;
                }
            }
        }

        // 高度倍数 > 1：多出来的空间留在本块底部 —— 内容位置不动，后面的分割线
        // 往下让（跟中台里把卡片拖高几行是一回事）。< 1 已经在上面用缩放实现了。
        if hf > 1.0 {
            let natural = ctx.y - y_blk;
            ctx.y = y_blk + natural * hf;
        }

        if std::env::var("KD_DEBUG_PLAN").is_ok() {
            eprintln!(
                "[blk] {:<10} y {:.0} -> {:.0} (h {:.0}, hf {:.2}, sc {:.2})",
                kind,
                y_blk,
                ctx.y,
                ctx.y - y_blk,
                hf,
                sc
            );
        }
    }

    let tail_start = ctx.ops.len();

    // ---- 页脚
    ctx.y += base;
    let tail_y0 = ctx.y;
    let foot_size = (tiny_css - 1.5).max(11.5) * k;
    let foot_lh = foot_size * 1.32;
    let foot = s(state, "__foot");
    ctx.push(Txt {
        x: pad_l,
        y: ctx.y,
        s: foot,
        size: foot_size,
        bold: false,
        color: SOFT,
        letter: 0.0,
        lh: foot_lh,
        strike: false,
        right: None,
    });
    ctx.y += foot_lh;

    // ---- 两个入口（整屏是贴图，没有控件，所以画在图里）
    ctx.y += (g * 0.6).round();
    let nav_lh = link * 1.35;
    let arrow_w = link * 0.34;
    let gap = link * 0.34;
    let back_text = "返回";
    let back_w = arrow_w + gap + ctx.width(back_text, link, false, 0.0);
    let back_text_x = pad_l + arrow_w + gap;
    let reload_x = pad_l + back_w + 32.0 * k;
    let reload_text = "刷新";
    let reload_w = ctx.width(reload_text, link, false, 0.0);

    ctx.ops.push(Op::MarkText {
        tag: "back",
        x: pad_l,
        y: ctx.y,
        w: back_w,
        h: nav_lh,
    });
    ctx.ops.push(Op::MarkText {
        tag: "reload",
        x: reload_x,
        y: ctx.y,
        w: reload_w,
        h: nav_lh,
    });
    ctx.ops.push(Op::Chevron {
        x: pad_l,
        y: ctx.y,
        w: arrow_w,
        h: nav_lh,
    });
    ctx.push(Txt {
        x: back_text_x,
        y: ctx.y,
        s: back_text.into(),
        size: link,
        bold: false,
        color: LINK,
        letter: 0.0,
        lh: nav_lh,
        strike: false,
        right: None,
    });
    ctx.push(Txt {
        x: reload_x,
        y: ctx.y,
        s: reload_text.into(),
        size: link,
        bold: false,
        color: LINK,
        letter: 0.0,
        lh: nav_lh,
        strike: false,
        right: None,
    });
    ctx.y += nav_lh;


    let total = ctx.y;

    Plan {
        ops: ctx.ops,
        tail_start,
        tail_y0,
        total,
        k,
        link,
        pad_l,
        pad_r,
        pad_t,
        pad_b,
        nav_lh,
        foot_lh,
        nav_gap,
    }
}

fn top_y(op: &Op) -> f32 {
    match op {
        Op::T(t) => t.y,
        Op::Rule { y, .. } => *y,
        Op::Chevron { y, .. } => *y,
        Op::MarkText { y, .. } => *y,
        Op::Fill { y, .. } => *y,
        Op::Poly { pts, .. } => pts.iter().map(|p| p.1).fold(f32::INFINITY, f32::min),
        Op::Curve { start, segs, .. } => segs
            .iter()
            .fold(start.1, |m, (_, _, e)| m.min(e.1)),
    }
}

fn paint(fs: &FontSet, p: &Plan, w: u32, h: u32) -> Rendered {
    let avail = h as f32 - p.pad_t - p.pad_b;
    let fits = p.total <= avail;

    // 放得下就整体垂直居中；放不下就从顶部开始，并把脚注与导航钉到底部
    let offset = if fits {
        ((h as f32 - p.total) / 2.0).max(p.pad_t)
    } else {
        p.pad_t
    };

    // 钉底：先算出尾部（页脚 + 导航）该占的高度，再让它贴着下边距
    let tail_h = p.foot_lh + p.nav_gap + p.nav_lh;
    let tail_abs = h as f32 - p.pad_b - tail_h;
    let offset_tail = if fits { offset } else { tail_abs - p.tail_y0 };

    let mut pm = Pixmap::new(w, h).expect("pixmap");
    pm.fill(tiny_skia::Color::WHITE);

    let pad_x1 = p.pad_l;
    let pad_x2 = w as f32 - p.pad_r;
    let mut back = Rect::default();
    let mut reload = Rect::default();

    for (i, op) in p.ops.iter().enumerate() {
        let in_tail = i >= p.tail_start;
        let off = if in_tail { offset_tail } else { offset };

        // 内容溢出时，跑到页脚那一带的正文不再画 —— 宁可少显示两行，
        // 也别让它压在「返回」上（那会两个都点不准、也都不好看）
        if !in_tail && !fits && top_y(op) + off > tail_abs - 4.0 {
            continue;
        }

        match op {
            Op::Rule { y, thick } => hline(&mut pm, pad_x1, pad_x2, *y + off, *thick, INK),
            Op::Chevron { x, y, w: cw, h: ch } => {
                chevron(&mut pm, *x, *y + off, *cw, *ch, (p.link * 0.085).max(2.0), LINK)
            }
            Op::T(t) => {
                let mm = Metrics::new(fs, t.size, t.bold, t.letter);
                let x = match t.right {
                    Some(r) => {
                        let ww = mm.as_ref().map(|m| m.width(&t.s)).unwrap_or(0.0);
                        r - ww
                    }
                    None => t.x,
                };
                let bl = match &mm {
                    Some(m) => t.y + off + m.baseline_in(t.lh),
                    None => t.y + off + t.lh * 0.8,
                };
                draw_text(&mut pm, fs, &t.s, x, bl, t.size, t.color, t.bold, t.letter, t.strike);
            }
            Op::Fill { x, y, w: fw, h: fh, color, radius } => {
                // 直角边不做抗锯齿：墨水屏上「半黑」的边看起来就是没印实
                let (x, y) = (*x, *y + off);
                let mut pb = PathBuilder::new();
                let r = radius.min(fw * 0.5).min(fh * 0.5);
                if r > 0.3 {
                    pb.move_to(x + r, y);
                    pb.line_to(x + fw - r, y);
                    pb.quad_to(x + fw, y, x + fw, y + r);
                    pb.line_to(x + fw, y + fh - r);
                    pb.quad_to(x + fw, y + fh, x + fw - r, y + fh);
                    pb.line_to(x + r, y + fh);
                    pb.quad_to(x, y + fh, x, y + fh - r);
                    pb.line_to(x, y + r);
                    pb.quad_to(x, y, x + r, y);
                    pb.close();
                } else {
                    pb.move_to(x, y);
                    pb.line_to(x + fw, y);
                    pb.line_to(x + fw, y + fh);
                    pb.line_to(x, y + fh);
                    pb.close();
                }
                if let Some(path) = pb.finish() {
                    let mut pt = Paint::default();
                    pt.set_color_rgba8(*color, *color, *color, 255);
                    pt.anti_alias = false;
                    pm.fill_path(&path, &pt, FillRule::Winding, Transform::identity(), None);
                }
            }
            Op::Poly { pts, fill, stroke } => {
                let mut pb = PathBuilder::new();
                for (i, (px, py)) in pts.iter().enumerate() {
                    if i == 0 {
                        pb.move_to(*px, *py + off);
                    } else {
                        pb.line_to(*px, *py + off);
                    }
                }
                if let Some(path) = pb.finish() {
                    if let Some(c) = fill {
                        let mut pt = Paint::default();
                        pt.set_color_rgba8(*c, *c, *c, 255);
                        pt.anti_alias = false;
                        pm.fill_path(&path, &pt, FillRule::Winding, Transform::identity(), None);
                    }
                    if let Some((c, sw)) = stroke {
                        let mut pt = Paint::default();
                        pt.set_color_rgba8(*c, *c, *c, 255);
                        pt.anti_alias = true;
                        let mut st = tiny_skia::Stroke::default();
                        st.width = *sw;
                        st.line_cap = tiny_skia::LineCap::Round;
                        st.line_join = tiny_skia::LineJoin::Round;
                        pm.stroke_path(&path, &pt, &st, Transform::identity(), None);
                    }
                }
            }
            Op::Curve { start, segs, close, fill, stroke } => {
                let mut pb = PathBuilder::new();
                pb.move_to(start.0, start.1 + off);
                for (c1, c2, e) in segs.iter() {
                    pb.cubic_to(c1.0, c1.1 + off, c2.0, c2.1 + off, e.0, e.1 + off);
                }
                if *close {
                    pb.close();
                }
                if let Some(path) = pb.finish() {
                    if let Some(c) = fill {
                        let mut pt = Paint::default();
                        pt.set_color_rgba8(*c, *c, *c, 255);
                        pt.anti_alias = true;
                        pm.fill_path(&path, &pt, FillRule::Winding, Transform::identity(), None);
                    }
                    if let Some((c, sw)) = stroke {
                        let mut pt = Paint::default();
                        pt.set_color_rgba8(*c, *c, *c, 255);
                        pt.anti_alias = true;
                        let mut st = tiny_skia::Stroke::default();
                        st.width = *sw;
                        st.line_cap = tiny_skia::LineCap::Round;
                        st.line_join = tiny_skia::LineJoin::Round;
                        pm.stroke_path(&path, &pt, &st, Transform::identity(), None);
                    }
                }
            }
            Op::MarkText { tag, x, y, w: tw, h: th } => {
                // 命中区外扩：字小、指头粗。横向少撑，免得两块互相侵入（先判返回，
                // 撑过头就成了「想点刷新却退出」）。
                let padx = 8.0 * p.k;
                let pady = 14.0 * p.k;
                let r = Rect {
                    x: ((*x - padx).max(0.0)) as i32,
                    y: ((*y + off - pady).max(0.0)) as i32,
                    w: (tw + padx * 2.0) as i32,
                    h: (th + pady * 2.0) as i32,
                };
                if *tag == "back" {
                    back = r;
                } else {
                    reload = r;
                }
            }
        }
    }

    // 灰度化：白底黑字，直接取红通道（抗锯齿像素已是正确的中间灰）
    let mut gray = Vec::with_capacity((w * h) as usize);
    for px in pm.pixels() {
        gray.push(px.red());
    }

    Rendered { gray, back, reload, scale: p.k / (w as f32 / DESIGN_W) }
}

pub fn render(fs: &FontSet, state: &J, blocks: &[J], w: u32, h: u32) -> Rendered {
    // 内容比一屏多时先整体缩小（最多 3 轮、最小 0.55 倍）。
    // 缩到最小还放不下才走「裁底 + 钉底导航」那条路 —— 字小一点总比看不见强，
    // 但也不能无限缩：0.55 以下在墨水屏上已经看不清了。
    let mut ks = 1.0f32;
    let mut p = plan(fs, state, blocks, w, ks);
    eprintln!("[plan] total={:.0} avail={:.0}", p.total, h as f32 - p.pad_t - p.pad_b);
    for _ in 0..3 {
        let avail = h as f32 - p.pad_t - p.pad_b;
        if p.total <= avail {
            break;
        }
        let f = (avail / p.total).max(0.55);
        if f > 0.985 {
            break;
        }
        ks *= f;
        p = plan(fs, state, blocks, w, ks);
    }
    paint(fs, &p, w, h)
}
