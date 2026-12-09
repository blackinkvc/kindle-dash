// 字体：只做「找到一套能显示中文的字体」，不做字体匹配与复杂排版。
//
// 为什么不引 fontdb：它要扫全系统字体目录（几百个文件、几百毫秒），而这个程序
// 只需要一套黑体。候选路径按平台写死 + 少量目录探测就够了，启动是毫秒级。
//
// 关键点：PingFang.ttc 在 macOS 上不在 /System/Library/Fonts 里，而是躺在
// AssetsV2 的哈希目录下（系统升级后哈希会变），所以必须按文件名探测而不是写死路径。

use std::fs;
use std::path::{Path, PathBuf};

pub struct FaceEntry {
    pub data: Vec<u8>,
    pub index: u32,
    pub name: String,
}

pub struct FontSet {
    pub regular: FaceEntry,
    pub bold: Option<FaceEntry>,
}

pub fn cjk(c: char) -> bool {
    let u = c as u32;
    (0x2E80..=0x9FFF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFF9F).contains(&u)
        || (0x3000..=0x303F).contains(&u)
}

// 一个 ttc 里可能有十几个 face（简/繁/港、Light/Regular/Medium/Semibold），
// 拿第一个往往是最细的那个。按名字打分挑，比按索引猜可靠。
fn score(name: &str, want_bold: bool) -> i32 {
    let n = name.to_lowercase();
    let mut s = 0;
    // 简体优先（TC/HK 也能显示简体字，但字形是另一套）
    if n.contains("sc") || n.contains("gb") || n.contains("yahei") || n.contains("heiti") {
        s += 100;
    }
    if n.contains("tc") || n.contains("hk") {
        s -= 60;
    }
    if want_bold {
        if n.contains("semibold") || n.contains("bold") || n.contains("medium") || n.contains("w6") || n.contains("w7") {
            s += 60;
        }
        if n.contains("light") || n.contains("ultralight") || n.contains("thin") {
            s -= 50;
        }
    } else {
        if n.contains("regular") || n.contains("w3") || n.contains("w4") {
            s += 60;
        }
        if n.contains("medium") {
            s += 40;
        }
        if n.contains("light") {
            s -= 20;
        }
        if n.contains("semibold") || n.contains("bold") || n.contains("heavy") {
            s -= 40;
        }
    }
    s
}

fn face_name(face: &ttf_parser::Face) -> String {
    let mut family = String::new();
    let mut sub = String::new();
    for n in face.names() {
        let v = match n.to_string() {
            Some(v) => v,
            None => continue,
        };
        if n.name_id == ttf_parser::name_id::FAMILY && family.is_empty() {
            family = v;
        } else if n.name_id == ttf_parser::name_id::SUBFAMILY && sub.is_empty() {
            sub = v;
        }
    }
    if family.is_empty() {
        String::new()
    } else {
        format!("{} {}", family, sub)
    }
}

// 从候选文件里挑一套字体。返回 None 表示系统中一个中文字体都没有（极罕见）。
fn scan_file(path: &Path, want_bold: bool) -> Option<(FaceEntry, i32)> {
    let data = fs::read(path).ok()?;
    if data.len() < 4 {
        return None;
    }
    let mut best: Option<(FaceEntry, i32)> = None;
    // ttc 的 face 数有限，探到 12 个就够（再多也不可能是我们想要的）
    for idx in 0..12u32 {
        let face = match ttf_parser::Face::parse(&data, idx) {
            Ok(f) => f,
            Err(_) => break,
        };
        // 一定要能显示中文，否则整屏都是方框
        if face.glyph_index('中').is_none() || face.glyph_index('看').is_none() {
            continue;
        }
        let name = face_name(&face);
        let s = score(&name, want_bold);
        // 同一文件的多份 face 共享 bytes，最后统一塞进选中的那个
        let entry = FaceEntry { data: Vec::new(), index: idx, name };
        if best.as_ref().map(|(_, bs)| s > *bs).unwrap_or(true) {
            best = Some((entry, s));
        }
    }
    best.map(|(mut e, s)| {
        e.data = data;
        (e, s)
    })
}

fn candidates() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut reg: Vec<PathBuf> = Vec::new();
    let mut bold: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        // PingFang 在 AssetsV2 的哈希目录里，按名字探测
        for p in assets("PingFang.ttc") {
            reg.push(p.clone());
            bold.push(p);
        }
        for p in assets("Hiragino_Sans*.ttc") {
            reg.push(p.clone());
            bold.push(p);
        }
        reg.push("/System/Library/Fonts/Hiragino Sans GB.ttc".into());
        bold.push("/System/Library/Fonts/Hiragino Sans GB.ttc".into());
        reg.push("/System/Library/Fonts/STHeiti Light.ttc".into());
        bold.push("/System/Library/Fonts/STHeiti Medium.ttc".into());
        reg.push("/System/Library/Fonts/Supplemental/Arial Unicode.ttf".into());
        bold.push("/System/Library/Fonts/Supplemental/Songti.ttc".into());
    }

    #[cfg(target_os = "windows")]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let f = |n: &str| PathBuf::from(format!("{}\\Fonts\\{}", root, n));
        for n in ["msyh.ttc", "msyh.ttf", "Deng.ttf", "simhei.ttf"] {
            reg.push(f(n));
        }
        for n in ["msyhbd.ttc", "msyhbd.ttf", "simhei.ttf", "msyh.ttc"] {
            bold.push(f(n));
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for n in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        ] {
            reg.push(n.into());
            bold.push(n.into());
        }
    }

    (reg, bold)
}

// 在 AssetsV2 下按文件名找系统字体（只扫两层，很快）
#[cfg(target_os = "macos")]
fn assets(pat: &str) -> Vec<PathBuf> {
    let root = Path::new("/System/Library/AssetsV2");
    let mut out = Vec::new();
    let want = pat.trim_end_matches("*.ttc").trim_end_matches(".ttc");
    let theme = std::fs::read_dir(root);
    if let Ok(rd) = theme {
        for e in rd.flatten().take(40) {
            let p = e.path();
            // com_apple_MobileAsset_Font8/<hash>.asset/AssetData/PingFang.ttc
            for sub in ["AssetData", ""] {
                let d = if sub.is_empty() { p.clone() } else { p.join(sub) };
                if let Ok(rd2) = fs::read_dir(&d) {
                    for f in rd2.flatten() {
                        let n = f.file_name().to_string_lossy().to_string();
                        if n.starts_with(want) && n.ends_with(".ttc") {
                            out.push(f.path());
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn load() -> Option<FontSet> {
    let (reg, bold) = candidates();

    let mut best_reg: Option<(FaceEntry, i32)> = None;
    for p in &reg {
        if let Some((e, s)) = scan_file(p, false) {
            if best_reg.as_ref().map(|(_, bs)| s > *bs).unwrap_or(true) {
                best_reg = Some((e, s));
            }
        }
        if best_reg.as_ref().map(|(_, s)| *s >= 160).unwrap_or(false) {
            break; // 已经是「SC + Regular」，不用再往下试
        }
    }

    let mut best_bold: Option<(FaceEntry, i32)> = None;
    for p in &bold {
        if let Some((e, s)) = scan_file(p, true) {
            if best_bold.as_ref().map(|(_, bs)| s > *bs).unwrap_or(true) {
                best_bold = Some((e, s));
            }
        }
    }

    let regular = best_reg?.0;
    // 粗体分不够（选出来还是细的）就不算数，渲染时改用描边加粗
    let bold = match best_bold {
        Some((e, s)) if s >= 60 => Some(e),
        _ => None,
    };
    Some(FontSet { regular, bold })
}


pub fn describe(fs: &FontSet) -> String {
    let b = fs
        .bold
        .as_ref()
        .map(|x| x.name.clone())
        .unwrap_or_else(|| "（无粗体，用描边）".into());
    format!("{} / {}", fs.regular.name, b)
}
