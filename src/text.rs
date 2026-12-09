// 文本度量与绘制。
//
// 浏览器里这些由排版引擎负责；这里只保留看板真正需要的三件事：
// 量宽、按宽换行、把字形轮廓填成实体像素。
//
// 不做 shaping（不用 harfbuzz）：中文与常见标点都是逐字推进，拉丁字母的
// 连字/字距在看板这种字号下看不出来。这样能省掉一个几十 MB 的依赖。

use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::fonts::{cjk, FontSet};

// 字形回退表：中文字体普遍缺 ‹ ›，直接跳过会留下一个空洞，
// 看起来像「返回」前面有个多余空格。
fn glyph(face: &ttf_parser::Face, c: char) -> Option<ttf_parser::GlyphId> {
    if let Some(g) = face.glyph_index(c) {
        return Some(g);
    }
    let alt = match c {
        '‹' => Some('〈'),
        '›' => Some('〉'),
        '“' => Some('「'),
        '”' => Some('」'),
        '·' => Some('・'),
        _ => None,
    };
    alt.and_then(|a| face.glyph_index(a))
}

pub struct Metrics<'a> {
    pub face: ttf_parser::Face<'a>,
    pub size: f32,
    pub letter: f32,
    k: f32,
}

impl<'a> Metrics<'a> {
    pub fn new(fs: &'a FontSet, size: f32, bold: bool, letter: f32) -> Option<Metrics<'a>> {
        let entry = if bold {
            fs.bold.as_ref().unwrap_or(&fs.regular)
        } else {
            &fs.regular
        };
        let face = ttf_parser::Face::parse(&entry.data, entry.index).ok()?;
        let upem = face.units_per_em() as f32;
        Some(Metrics {
            face,
            size,
            letter,
            k: size / if upem > 0.0 { upem } else { 1000.0 },
        })
    }

    pub fn adv(&self, c: char) -> f32 {
        match glyph(&self.face, c) {
            Some(g) => self.face.glyph_hor_advance(g).unwrap_or(0) as f32 * self.k + self.letter,
            // 字体里没有这个字：给一个半角宽度，至少不会挤成一坨
            None => self.size * 0.5 + self.letter,
        }
    }

    pub fn width(&self, s: &str) -> f32 {
        s.chars().map(|c| self.adv(c)).sum()
    }

    // 行盒内的基线位置：让字形在行高里垂直居中，而不是贴着行顶
    pub fn baseline_in(&self, line_h: f32) -> f32 {
        let asc = self.face.ascender() as f32 * self.k;
        let desc = self.face.descender() as f32 * self.k;
        let content = asc - desc;
        (line_h - content) / 2.0 + asc
    }

    // 按最大宽度断行。中文任意处可断，拉丁尽量在空格处断 —— 与浏览器一致。
    pub fn wrap(&self, s: &str, max_w: f32) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for para in s.split('\n') {
            if para.trim().is_empty() {
                out.push(String::new());
                continue;
            }
            let chars: Vec<char> = para.chars().collect();
            let mut line: Vec<char> = Vec::new();
            let mut lw = 0.0f32;
            let mut brk: Option<(usize, f32)> = None;

            for &c in &chars {
                let cw = self.adv(c);
                if lw + cw > max_w && !line.is_empty() {
                    match brk {
                        Some((n, _)) if n > 0 && n < line.len() => {
                            let head: String = line[..n].iter().collect();
                            out.push(head.trim_end().to_string());
                            let rest: Vec<char> = line[n..].to_vec();
                            lw = rest.iter().map(|&x| self.adv(x)).sum();
                            line = rest;
                            brk = None;
                        }
                        _ => {
                            out.push(line.iter().collect::<String>().trim_end().to_string());
                            line.clear();
                            lw = 0.0;
                            brk = None;
                        }
                    }
                }
                line.push(c);
                lw += cw;
                if c == ' ' || cjk(c) {
                    brk = Some((line.len(), lw));
                }
            }
            if !line.is_empty() {
                out.push(line.iter().collect::<String>().trim_end().to_string());
            }
        }
        out
    }
}

struct SkBuilder {
    pb: PathBuilder,
    dx: f32,
    base: f32,
    k: f32,
}

impl ttf_parser::OutlineBuilder for SkBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pb.move_to(self.dx + x * self.k, self.base - y * self.k);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.pb.line_to(self.dx + x * self.k, self.base - y * self.k);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.pb.quad_to(
            self.dx + x1 * self.k,
            self.base - y1 * self.k,
            self.dx + x * self.k,
            self.base - y * self.k,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.pb.cubic_to(
            self.dx + x1 * self.k,
            self.base - y1 * self.k,
            self.dx + x2 * self.k,
            self.base - y2 * self.k,
            self.dx + x * self.k,
            self.base - y * self.k,
        );
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

fn paint(color: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(color, color, color, 255);
    p.anti_alias = true;
    p
}

// 画一行文本。x 是左端，baseline 是基线 y。
// fake_bold 用于「系统里没有粗体文件」时给字形描一圈边 —— 墨水屏上比单纯重复描点干净。
pub fn draw_text(
    pm: &mut Pixmap,
    fs: &FontSet,
    text: &str,
    x: f32,
    baseline: f32,
    size: f32,
    color: u8,
    bold: bool,
    letter: f32,
    strike: bool,
) {
    if text.is_empty() {
        return;
    }
    let have_bold = fs.bold.is_some();
    let entry = if bold && have_bold {
        fs.bold.as_ref().unwrap()
    } else {
        &fs.regular
    };
    let face = match ttf_parser::Face::parse(&entry.data, entry.index) {
        Ok(f) => f,
        Err(_) => return,
    };
    let upem = face.units_per_em() as f32;
    let k = size / if upem > 0.0 { upem } else { 1000.0 };
    let p = paint(color);
    let fake = bold && !have_bold;

    let mut pen = x;
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;

    for c in text.chars() {
        let gid = match glyph(&face, c) {
            Some(g) => g,
            None => {
                pen += size * 0.5 + letter;
                continue;
            }
        };
        let adv = face.glyph_hor_advance(gid).unwrap_or(0) as f32 * k;
        let mut sb = SkBuilder {
            pb: PathBuilder::new(),
            dx: pen,
            base: baseline,
            k,
        };
        if face.outline_glyph(gid, &mut sb).is_some() {
            if let Some(path) = sb.pb.finish() {
                pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
                if fake {
                    let mut st = tiny_skia::Stroke::default();
                    st.width = (size * 0.028).max(0.6);
                    pm.stroke_path(&path, &p, &st, Transform::identity(), None);
                }
            }
        }
        if adv > 0.0 {
            min_x = min_x.min(pen);
            max_x = max_x.max(pen + adv);
        }
        pen += adv + letter;
    }

    if strike && max_x > min_x {
        // 删除线：高度取 x 字高中部，粗细随字号
        let y = baseline - size * 0.3;
        let mut pb = PathBuilder::new();
        pb.move_to(min_x, y);
        pb.line_to(max_x, y);
        if let Some(path) = pb.finish() {
            let mut st = tiny_skia::Stroke::default();
            st.width = (size * 0.055).max(1.0);
            pm.stroke_path(&path, &p, &st, Transform::identity(), None);
        }
    }
}

// 一条实线（分隔线）
pub fn hline(pm: &mut Pixmap, x1: f32, x2: f32, y: f32, width: f32, color: u8) {
    let mut pb = PathBuilder::new();
    let half = width / 2.0;
    pb.move_to(x1, y - half);
    pb.line_to(x2, y - half);
    pb.line_to(x2, y + half);
    pb.line_to(x1, y + half);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color_rgba8(color, color, color, 255);
        p.anti_alias = false;
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

// 一个「‹」形状的箭头。
// 不用字体里的 ‹ 是因为中文字体普遍缺这个码位，退到中文书名号形状又对不齐 ——
// 自己画两条线，任何平台任何字体都长一样。
pub fn chevron(pm: &mut Pixmap, x: f32, y_top: f32, w: f32, h: f32, stroke_w: f32, color: u8) {
    let mut pb = PathBuilder::new();
    // 尖端朝左：起点在右上，拐到左边中点，再回右下 —— 这就是「‹」
    pb.move_to(x + w, y_top + h * 0.22);
    pb.line_to(x, y_top + h * 0.5);
    pb.line_to(x + w, y_top + h * 0.78);
    if let Some(path) = pb.finish() {
        let mut p = Paint::default();
        p.set_color_rgba8(color, color, color, 255);
        p.anti_alias = true;
        let mut st = tiny_skia::Stroke::default();
        st.width = stroke_w;
        st.line_cap = tiny_skia::LineCap::Round;
        st.line_join = tiny_skia::LineJoin::Round;
        pm.stroke_path(&path, &p, &st, Transform::identity(), None);
    }
}
