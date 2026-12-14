// 屏幕使用时间：直接读系统的 knowledgeC.db。
//
// 为什么走 sqlite3 命令行而不是引 sqlite 依赖：这个程序刻意做到「解压即用」，
// 引一个驱动会把二进制从 1MB 拉到 3MB 以上；而 macOS 自带 /usr/bin/sqlite3，
// 从 10.10 起就有。代价是每次多开一个进程（60 秒才一次，无所谓）。
//
// 时间列用 printf('%.17g') 取：sqlite3 的 JSON 输出默认只印 15 位有效数字，
// 而 ZSTARTDATE 是「2001-01-01 起的秒数」，误差会落到分钟级 —— 17 位才是原值。
//
// 读不到就如实说读不到：这个库要「完全磁盘访问」，没授权是常态，不是故障。

use chrono::{Local, TimeZone, Timelike};
use serde_json::Value as J;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::sysinfo;

/// Core Foundation 的时间原点（2001-01-01 00:00:00 UTC）到 Unix 原点的秒数。
const CF_EPOCH: f64 = 978_307_200.0;

/// 一条 usage 区间最长按 6 小时算：系统偶尔留下「忘了关」的区间，
/// 直接照抄会把整天塞满。
const CLIP_S: f64 = 6.0 * 3600.0;

#[derive(Clone, Default)]
pub struct Day {
    pub ok: bool,
    pub why: String,
    /// 今天前台总秒数（同一时刻多个 App 只算一次，取并集）
    pub total: f64,
    /// 今天各 App 秒数，已按多少降序，已换成人看的名字
    pub apps: Vec<(String, f64)>,
    /// 今天每小时的「有人在用」秒数
    pub hours: [f64; 24],
    /// 昨天同一时段的秒数，用来在卡上写「比昨天多/少」
    pub yesterday: f64,
}

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default())
}

pub fn db_path() -> PathBuf {
    home().join("Library").join("Application Support").join("Knowledge").join("knowledgeC.db")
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

fn hour_of(ts: f64) -> usize {
    Local.timestamp_opt(ts as i64, 0).single().map(|t| t.hour() as usize).unwrap_or(0).min(23)
}

/// 区间并集（秒）。同一个 App 的区间首尾会叠，直接相加会虚高。
fn union(mut iv: Vec<(f64, f64)>) -> f64 {
    if iv.is_empty() {
        return 0.0;
    }
    iv.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let (mut cs, mut ce) = iv[0];
    let mut tot = 0.0;
    for (s, e) in iv.into_iter().skip(1) {
        if s > ce {
            tot += ce - cs;
            cs = s;
            ce = e;
        } else if e > ce {
            ce = e;
        }
    }
    tot + ce - cs
}

// ------------------------------------------------------------ App 名

/// 系统盘扫不到的那几个（跟中台同一张表）：这些 Bundle ID 对应的 App
/// 装在别处或名字带后缀，从这里兜底比扫全盘靠谱。
const NAME_FIX: [(&str, &str); 12] = [
    ("com.tencent.workbuddy.mac", "WorkBuddy"),
    ("cn.trae.app", "TRAE"),
    ("md.obsidian", "Obsidian"),
    ("com.apple.Safari", "Safari"),
    ("com.apple.Terminal", "Terminal"),
    ("com.apple.finder", "访达"),
    ("com.apple.dt.Xcode", "Xcode"),
    ("com.tencent.xinWeChat", "微信"),
    ("com.tencent.qq", "QQ"),
    ("com.netease.uuremote", "UU 远程"),
    ("com.kingsoft.wpsoffice.mac", "WPS Office"),
    ("com.github.Electron", "Electron"),
];

/// 扫一次 .app 的 Info.plist，结果记一辈子（这套映射一天都不会变）。
fn names() -> &'static HashMap<String, String> {
    static M: OnceLock<HashMap<String, String>> = OnceLock::new();
    M.get_or_init(|| {
        let mut m: HashMap<String, String> = HashMap::new();
        for (k, v) in NAME_FIX.iter() {
            m.insert((*k).to_string(), (*v).to_string());
        }
        let roots = [
            "/Applications".to_string(),
            "/System/Applications".to_string(),
            "/System/Applications/Utilities".to_string(),
            "/Applications/Utilities".to_string(),
            home().join("Applications").to_string_lossy().to_string(),
        ];
        for r in roots {
            let Ok(rd) = std::fs::read_dir(&r) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let nm = e.file_name().to_string_lossy().to_string();
                if !nm.ends_with(".app") || nm.starts_with('.') || !p.is_dir() {
                    continue;
                }
                let pl = p.join("Contents").join("Info.plist");
                let Some((bid, disp)) = read_plist(&pl) else { continue };
                if bid.is_empty() || disp.is_empty() || m.contains_key(&bid) {
                    continue;
                }
                m.insert(bid, disp);
            }
        }
        m
    })
}

/// 从一个 Info.plist 里取 (Bundle ID, 显示名)。文本 plist 自己扫，
/// 二进制 plist 交给系统的 plutil —— 只有极少数 App 用二进制，不值得自己写解析器。
fn read_plist(p: &std::path::Path) -> Option<(String, String)> {
    let raw = std::fs::read(p).ok()?;
    if raw.starts_with(b"bplist") {
        let path = p.to_string_lossy().to_string();
        let (out, ok) = sysinfo::run("plutil", &["-convert", "xml1", "-o", "-", &path], 3000);
        if !ok {
            return None;
        }
        return parse_text_plist(&out);
    }
    parse_text_plist(&String::from_utf8_lossy(&raw))
}

fn parse_text_plist(text: &str) -> Option<(String, String)> {
    let pick = |key: &str| -> String {
        let pat = format!("<key>{}</key>", key);
        let Some(i) = text.find(&pat) else { return String::new() };
        let tail = &text[i + pat.len()..];
        let Some(a) = tail.find("<string>") else { return String::new() };
        let s0 = a + "<string>".len();
        let Some(b) = tail[s0..].find("</string>") else { return String::new() };
        unescape_xml(tail[s0..s0 + b].trim())
    };
    let bid = pick("CFBundleIdentifier");
    let mut disp = pick("CFBundleDisplayName");
    if disp.trim().is_empty() {
        disp = pick("CFBundleName");
    }
    Some((bid, disp))
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

pub fn app_name(bundle: &str) -> String {
    if let Some(n) = names().get(bundle) {
        return n.clone();
    }
    // 兜底：`com.google.Chrome.helper` → `Chrome`，总比一串反向域名好读
    let last = bundle.rsplit('.').next().unwrap_or(bundle);
    if last.is_empty() {
        "?".into()
    } else {
        let mut cs = last.chars();
        match cs.next() {
            Some(c) => c.to_uppercase().collect::<String>() + cs.as_str(),
            None => last.to_string(),
        }
    }
}

// ------------------------------------------------------------ 采样

fn parse_rows(out: &str) -> Vec<J> {
    let t = out.trim();
    if t.is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<J>(t) {
        Ok(J::Array(a)) => a,
        _ => Vec::new(),
    }
}

fn read_db(day_start: f64) -> Result<Vec<J>, String> {
    let db = db_path();
    if !db.exists() {
        return Err("这台机器没有屏幕使用记录（knowledgeC.db 不存在）".into());
    }
    let since = (day_start - 86400.0) - CF_EPOCH;
    let sql = format!(
        "SELECT ZVALUESTRING AS b, printf('%.17g',ZSTARTDATE) AS s, printf('%.17g',ZENDDATE) AS e \
         FROM ZOBJECT WHERE ZSTREAMNAME='/app/usage' AND ZENDDATE>{}",
        since
    );
    let p = db.to_string_lossy().to_string();
    let (out, ok) = sysinfo::run("/usr/bin/sqlite3", &["-readonly", "-json", &p, &sql], 8000);
    if !ok || out.trim().is_empty() {
        // 打不开库文件 = TCC 没授权，跟路径/SQL 无关，直接把话说清楚
        let opened = std::fs::File::open(&db).is_ok();
        return Err(if opened {
            "系统库读出来是空的（被占用或还没写）".into()
        } else {
            "读不到系统库：给 Kindle 看板开「完全磁盘访问」".into()
        });
    }
    Ok(parse_rows(&out))
}

fn build(day_start: f64, now: f64) -> Day {
    let rows = match read_db(day_start) {
        Ok(r) => r,
        Err(why) => return Day { ok: false, why, ..Day::default() },
    };
    let y_start = day_start - 86400.0;
    let mut per_app: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    let mut per_hour: [Vec<(f64, f64)>; 24] = Default::default();
    let mut all: Vec<(f64, f64)> = Vec::new();
    let mut yday: Vec<(f64, f64)> = Vec::new();

    for row in rows {
        let bundle = row.get("b").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        let s: f64 = row.get("s").and_then(|x| x.as_str()).and_then(|x| x.trim().parse().ok()).unwrap_or(0.0);
        let e: f64 = row.get("e").and_then(|x| x.as_str()).and_then(|x| x.trim().parse().ok()).unwrap_or(0.0);
        if bundle.is_empty() || e <= s {
            continue;
        }
        let mut s = s + CF_EPOCH;
        let e = (e + CF_EPOCH).min(s + CLIP_S).min(now + 60.0);
        if e <= y_start {
            continue;
        }
        if s < y_start {
            s = y_start;
        }
        if e <= day_start {
            // 纯昨天的那段：只拿来算「比昨天多多少」
            yday.push((s, e));
            continue;
        }
        // 跨零点的那段，今天只取零点以后
        let s_today = s.max(day_start);
        all.push((s_today, e));
        per_app.entry(bundle).or_default().push((s_today, e));
        let mut cur = s_today;
        while cur < e {
            let h = hour_of(cur);
            let hnext = (midnight(cur) + (h as f64 + 1.0) * 3600.0).min(e);
            let hend = if hnext > cur { hnext } else { e };
            per_hour[h].push((cur, hend));
            cur = hend;
        }
    }

    let mut apps: Vec<(String, f64)> = per_app
        .into_iter()
        .map(|(b, mut iv)| (app_name(&b), union(std::mem::take(&mut iv))))
        .filter(|(_, s)| *s >= 1.0)
        .collect();
    apps.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    // 同名的（同一个 App 有两个 helper bundle）合并，否则一排里会出现三条「Chrome」
    let mut merged: Vec<(String, f64)> = Vec::new();
    for (n, s) in apps {
        match merged.iter_mut().find(|(x, _)| *x == n) {
            Some(x) => x.1 += s,
            None => merged.push((n, s)),
        }
    }

    let mut hours = [0.0f64; 24];
    for (i, iv) in per_hour.iter_mut().enumerate() {
        hours[i] = union(std::mem::take(iv));
    }

    Day {
        ok: true,
        why: String::new(),
        total: union(all),
        apps: merged,
        hours,
        yesterday: union(yday),
    }
}

fn cache() -> &'static Mutex<Option<(Instant, Day)>> {
    static M: OnceLock<Mutex<Option<(Instant, Day)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(None))
}

/// 今天的屏幕使用情况。60 秒内重复调用直接给上一次的结果 ——
/// 每次都要开一个 sqlite3 进程读 14MB 的库，没必要按 20 秒一次的节奏问。
pub fn today(force: bool) -> Day {
    let now = now_secs();
    let day_start = midnight(now);
    {
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, d)) = g.as_ref() {
            if !force && at.elapsed().as_secs() < 60 {
                return d.clone();
            }
        }
    }
    let d = build(day_start, now);
    *cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), d.clone()));
    d
}
