// AI 在干（分钟）：只数本地 agent 会话记录里的时间戳。
//
// 为什么不看进程在不在：进程一直在，人不在它也在。看板要回答的是「这一小时
// AI 干了多久」，只有会话文件里一条条落地的记录能回答。
//
// 只读文件末尾：会话是追加写的，今天的内容一定在文件尾部。1.3GB 的目录
// 每天只读几个文件、每个最多 4MB 尾巴，几百毫秒的事 —— 而且 2 分钟内只算一次。
//
// 不解析 JSON：只要时间戳。用字节扫描找 `"timestamp":`，比 serde 全量解析
// 快一到两个数量级，也不怕某一行被写坏（坏一行不该让整块空掉）。

use chrono::{DateTime, Local, TimeZone, Timelike};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 每个文件最多读这么多尾巴。一整天的会话记录通常几十 KB 到几 MB，
/// 4MB 够覆盖今天；真超了就只少算开头那几小时，不会把块搞坏。
const TAIL_CAP: usize = 4 * 1024 * 1024;

#[derive(Clone, Default)]
pub struct AiUse {
    /// 每小时「有动作的分钟数」（0..60）
    pub minutes: [u16; 24],
    /// 今天累计多少分钟
    pub total: u16,
    /// 最后一次动作「HH:MM」，没动过是空串
    pub last: String,
    /// 扫了几份会话文件（写在卡上的小注里，说明数据不是凭空的）
    pub files: u32,
}

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
}

fn midnight(ts: f64) -> f64 {
    match Local.timestamp_opt(ts as i64, 0).single() {
        Some(t) => {
            let d = t.date_naive().and_hms_opt(0, 0, 0).unwrap();
            Local.from_local_datetime(&d).single().map(|x| x.timestamp() as f64).unwrap_or(ts)
        }
        None => ts,
    }
}

/// 各家的会话目录。存在才扫，不存在就跳过（不是错误）。
fn roots() -> Vec<PathBuf> {
    let h = home();
    vec![
        h.join(".workbuddy").join("projects"),
        h.join(".claude").join("projects"),
        h.join(".codex").join("sessions"),
    ]
}

fn walk(dir: &Path, depth: u32, since: f64, out: &mut Vec<PathBuf>) {
    if depth > 4 || out.len() >= 400 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            walk(&p, depth + 1, since, out);
            continue;
        }
        if !name.ends_with(".jsonl") {
            continue;
        }
        let mt = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        if mt >= since {
            out.push(p);
        }
    }
}

fn tail(p: &Path, cap: usize) -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(p) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = size.saturating_sub(cap as u64);
    if start > 0 && f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::with_capacity((size - start) as usize);
    let _ = f.read_to_end(&mut buf);
    buf
}

/// 从一个时间戳里认出秒（支持毫秒整数与 RFC3339 字符串两种写法）。
fn ts_from(kind: u8, body: &[u8]) -> Option<f64> {
    if kind == 0 {
        // 纯数字：10 位是秒，13 位是毫秒
        let v = std::str::from_utf8(body).ok()?.parse::<f64>().ok()?;
        Some(if v > 1e11 { v / 1000.0 } else { v })
    } else {
        let s = std::str::from_utf8(body).ok()?.trim();
        let dt: DateTime<chrono::FixedOffset> = DateTime::parse_from_rfc3339(s).ok()?;
        Some(dt.timestamp() as f64 + dt.timestamp_subsec_millis() as f64 / 1000.0)
    }
}

fn scan_into(buf: &[u8], day_start: f64, now: f64, bits: &mut [u64; 24], last: &mut f64) {
    let needle = b"\"timestamp\":";
    let mut i = 0usize;
    while let Some(pos) = find(&buf[i..], needle) {
        let mut j = i + pos + needle.len();
        i = j;
        // 值可能带引号（ISO 串）也可能不带（毫秒数）
        let quote = buf.get(j) == Some(&b'"');
        if quote {
            j += 1;
        }
        let st = j;
        let mut en = j;
        while en < buf.len() {
            let c = buf[en];
            let stop = if quote { c == b'"' } else { !(c.is_ascii_digit() || c == b'.') };
            if stop {
                break;
            }
            en += 1;
        }
        let Some(ts) = ts_from(if quote { 1 } else { 0 }, &buf[st..en]) else { continue };
        if ts < day_start || ts > now + 300.0 {
            continue;
        }
        if let Some(t) = Local.timestamp_opt(ts as i64, 0).single() {
            let h = t.hour() as usize;
            let m = t.minute() as usize;
            if h < 24 && m < 64 {
                bits[h] |= 1u64 << m;
            }
        }
        if ts > *last {
            *last = ts;
        }
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    let first = n[0];
    let mut i = 0;
    while i + n.len() <= h.len() {
        if h[i] == first {
            if &h[i..i + n.len()] == n {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn build() -> AiUse {
    let now = now_secs();
    let day_start = midnight(now);
    let mut files: Vec<PathBuf> = Vec::new();
    for r in roots() {
        if r.is_dir() {
            walk(&r, 0, day_start - 3600.0, &mut files);
        }
    }
    let mut bits = [0u64; 24];
    let mut last = 0.0f64;
    for p in files.iter() {
        let buf = tail(p, TAIL_CAP);
        if !buf.is_empty() {
            scan_into(&buf, day_start, now, &mut bits, &mut last);
        }
    }
    let mut minutes = [0u16; 24];
    let mut total = 0u16;
    for (h, b) in bits.iter().enumerate() {
        let n = b.count_ones() as u16;
        minutes[h] = n;
        total = total.saturating_add(n);
    }
    let last_s = Local
        .timestamp_opt(last as i64, 0)
        .single()
        .map(|t| format!("{:02}:{:02}", t.hour(), t.minute()))
        .unwrap_or_default();
    AiUse { minutes, total, last: last_s, files: files.len() as u32 }
}

fn cache() -> &'static Mutex<Option<(Instant, AiUse)>> {
    static M: OnceLock<Mutex<Option<(Instant, AiUse)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(None))
}

/// 今天的 AI 活跃分钟。2 分钟内复用上一次结果 —— 扫盘比读库贵，
/// 而这几个数字 60 秒才上屏一次，没必要每次翻一遍会话目录。
pub fn today(force: bool) -> AiUse {
    {
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if !force && at.elapsed().as_secs() < 120 {
                return v.clone();
            }
        }
    }
    let v = build();
    *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
    v
}
