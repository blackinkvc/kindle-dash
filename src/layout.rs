// 看板版式：把一个 block 数组排成一屏，直接产出灰度像素。
//
// 这套排版原来写在 CSS 里（浏览器负责），现在必须在 Rust 里重做一遍 ——
// 因为不再有浏览器。所以这里的数值不是随便定的，都是从原来那份样式表逐条
// 搬过来的，并按「设计宽度 618 CSS px」等比缩放到设备真实像素。
//
// 为什么留一个设计宽度：1236 宽的屏上如果直接按 34px 排正文，字只有指甲盖大；
// 原来的做法是用 618 宽排版再整体放大 2 倍。等比缩放保住了视觉比例，
// 也让 1860 宽的 Scribe 之类自动变成 3 倍，不用为每种机型调字号。

use serde_json::Value as J;
use tiny_skia::Pixmap;

use crate::fonts::FontSet;
use crate::text::{chevron, draw_text, hline, Metrics};

const DESIGN_W: f32 = 618.0;

const INK: u8 = 0;
const GRAY: u8 = 85;
const MID: u8 = 119;
const SOFT: u8 = 136;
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
}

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

enum Op {
    T(Txt),
    Chevron { x: f32, y: f32, w: f32, h: f32 },
    Rule { y: f32, thick: f32 },
    // 只有记录、不绘制：用于把某个文本的 bbox 留给设备判触点
    MarkText { tag: &'static str, x: f32, y: f32, w: f32, h: f32 },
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
    };

    let max_w = w as f32 - pad_l - pad_r;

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
        let is_strip = kind == "kv";

        if i > 0 {
            ctx.y += g + 4.0 * k; // .blk{margin-top:g+4px}
            ctx.ops.push(Op::Rule {
                y: ctx.y,
                thick: if is_strip { 2.0 * k } else { 3.0 * k },
            });
            ctx.y += g; // padding-top
        }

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
                let big_css = (base_css * 3.4).min(160.0);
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
    }

    let tail_start = ctx.ops.len();

    // ---- 页脚
    ctx.y += base;
    let tail_y0 = ctx.y;
    let foot_size = (tiny_css - 3.0).max(11.0) * k;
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

    Rendered { gray, back, reload }
}

pub fn render(fs: &FontSet, state: &J, blocks: &[J], w: u32, h: u32) -> Rendered {
    // 内容比一屏多时先整体缩小（最多 3 轮、最小 0.55 倍）。
    // 缩到最小还放不下才走「裁底 + 钉底导航」那条路 —— 字小一点总比看不见强，
    // 但也不能无限缩：0.55 以下在墨水屏上已经看不清了。
    let mut ks = 1.0f32;
    let mut p = plan(fs, state, blocks, w, ks);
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
