// 采集层：看板上每一块内容都从这来，不读任何外部系统。
//
// 设计要点和原来那份 JS 一致：
//   · 一个来源坏掉只影响它自己那一块（给 err，界面画「！」），绝不整屏白掉；
//   · 除 clock 外都带 TTL，命令/网络/系统调用不会每 20 秒重跑一遍；
//   · URL 用系统 curl 抓 —— 不引 HTTP 客户端库，几十行就够，还能白拿代理设置。

use chrono::{Datelike, Local, NaiveDate, Timelike};
use serde_json::{json, Value as J};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::aiuse;
use crate::net;
use crate::screen;
use crate::sysinfo;

const WD: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

pub fn now_info() -> (String, String, String, String) {
    let t = Local::now();
    (
        format!("{:02}:{:02}", t.hour(), t.minute()),
        (t.month() as u32).to_string() + "月" + &t.day().to_string() + "日",
        format!("周{}", WD[t.weekday().num_days_from_sunday() as usize]),
        format!("{:02}:{:02}", t.hour(), t.minute()),
    )
}

fn days_until(s: &str) -> Option<i64> {
    let t = s.trim();
    let today = Local::now().date_naive();
    let parse = |x: &str| NaiveDate::parse_from_str(x, "%Y-%m-%d").ok();
    let target = if t.matches('-').count() == 2 {
        parse(t)?
    } else if t.matches('-').count() == 1 {
        let mut it = t.split('-');
        let m: u32 = it.next()?.trim().parse().ok()?;
        let d: u32 = it.next()?.trim().parse().ok()?;
        let mut y = today.year();
        let mut cand = NaiveDate::from_ymd_opt(y, m, d);
        if cand.map(|c| c < today).unwrap_or(true) {
            y += 1;
            cand = NaiveDate::from_ymd_opt(y, m, d);
        }
        cand?
    } else {
        return None;
    };
    Some((target - today).num_days())
}

fn lines(s: &str, n: usize) -> Vec<String> {
    s.replace('\r', "")
        .lines()
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .take(n)
        .collect()
}

fn kv_rows(v: &[String]) -> Vec<J> {
    v.iter().map(|x| json!(["", x])).collect()
}

fn pick(j: &J, path: &str) -> J {
    let mut cur = j;
    for k in path.split('.').filter(|x| !x.is_empty()) {
        cur = match cur {
            J::Object(o) => match o.get(k) {
                Some(v) => v,
                None => return J::Null,
            },
            J::Array(a) => match k.parse::<usize>() {
                Ok(i) => match a.get(i) {
                    Some(v) => v,
                    None => return J::Null,
                },
                Err(_) => return J::Null,
            },
            _ => return J::Null,
        };
    }
    cur.clone()
}

fn as_text(v: &J) -> String {
    match v {
        J::String(s) => s.clone(),
        J::Null => "（路径无值）".into(),
        J::Number(n) => n.to_string(),
        J::Bool(b) => b.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn opt_str(src: &J, k: &str) -> String {
    src.get("opt")
        .and_then(|o| o.get(k))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn opt_usize(src: &J, k: &str, dft: usize) -> usize {
    src.get("opt")
        .and_then(|o| o.get(k))
        .and_then(|x| x.as_u64())
        .map(|v| v as usize)
        .unwrap_or(dft)
}

fn opt_f64(src: &J, k: &str, dft: f64) -> f64 {
    src.get("opt")
        .and_then(|o| o.get(k))
        .and_then(|x| x.as_f64())
        .filter(|v| v.is_finite())
        .unwrap_or(dft)
}

fn title(src: &J, dft: &str) -> String {
    let t = src.get("title").and_then(|x| x.as_str()).unwrap_or("");
    if t.is_empty() {
        dft.to_string()
    } else {
        t.to_string()
    }
}

// ---------------------------------------------------------------- 采集器

fn clock(src: &J) -> J {
    let (hm, date, week, _) = now_info();
    let mut rows: Vec<J> = Vec::new();
    if let Some(cs) = src.get("opt").and_then(|o| o.get("countdown")).and_then(|x| x.as_array()) {
        for c in cs {
            let ds = c.get("date").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(dd) = days_until(ds) {
                let label = c.get("label").and_then(|x| x.as_str()).unwrap_or("倒计时");
                let val = if dd == 0 {
                    "今天".to_string()
                } else if dd > 0 {
                    format!("还有 {} 天", dd)
                } else {
                    format!("已过 {} 天", -dd)
                };
                rows.push(json!([label, val]));
            }
        }
    }
    json!({
        "kind": "clock",
        "title": title(src, "当前时间"),
        "big": hm,
        "sub": format!("{} · {}", week, date),
        "rows": rows,
    })
}

fn system(src: &J) -> J {
    let parts: Vec<String> = src
        .get("opt")
        .and_then(|o| o.get("parts"))
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_else(|| vec!["battery".into(), "disk".into(), "mem".into(), "load".into()]);

    let mut rows: Vec<J> = Vec::new();
    for p in parts {
        let v = match p.as_str() {
            "battery" => sysinfo::battery(),
            "disk" => sysinfo::disk(),
            "mem" => sysinfo::mem(),
            "load" => sysinfo::load(),
            "uptime" => sysinfo::uptime(),
            "ip" => net::lan_v4()
                .first()
                .map(|a| a.ip.clone())
                .unwrap_or_else(|| "—".into()),
            other => other.to_string(),
        };
        let label = match p.as_str() {
            "battery" => "电量",
            "disk" => "磁盘",
            "mem" => "内存",
            "load" => "系统繁忙",
            "uptime" => "已运行",
            "ip" => "地址",
            other => other,
        };
        rows.push(json!([label, v]));
    }
    json!({ "kind": "kv", "title": title(src, "本机状态"), "rows": rows })
}

fn list(src: &J) -> J {
    let items: Vec<J> = src
        .get("items")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|x| !x.get("t").and_then(|t| t.as_str()).unwrap_or("").trim().is_empty())
        .collect();
    let done = items
        .iter()
        .filter(|x| x.get("done").and_then(|d| d.as_bool()).unwrap_or(false))
        .count();
    let limit = src.get("limit").and_then(|x| x.as_u64()).unwrap_or(20) as usize;
    let note = if items.is_empty() {
        String::new()
    } else {
        format!("{}/{}", done, items.len())
    };
    json!({
        "kind": "list",
        "title": title(src, "待办清单"),
        "note": note,
        "items": items.into_iter().take(limit).collect::<Vec<_>>(),
    })
}

fn text_block(src: &J) -> J {
    json!({
        "kind": "text",
        "title": title(src, ""),
        "text": opt_str(src, "text"),
    })
}

fn err_block(src: &J, msg: &str) -> J {
    json!({ "kind": "text", "title": title(src, ""), "text": msg, "err": true })
}

fn cmd(src: &J) -> J {
    let c = opt_str(src, "cmd");
    let c = if c.is_empty() { "echo 未配置命令".to_string() } else { c };
    let timeout = src.get("opt").and_then(|o| o.get("timeout")).and_then(|x| x.as_u64()).unwrap_or(6000);
    #[cfg(windows)]
    let (out, ok) = sysinfo::run("cmd", &["/C", &c], timeout);
    #[cfg(not(windows))]
    let (out, ok) = sysinfo::run("/bin/sh", &["-c", &c], timeout);

    let ls = lines(&out, opt_usize(src, "lines", 6));
    if ls.is_empty() {
        return if ok {
            err_block(src, "（无输出）")
        } else {
            err_block(src, "命令失败")
        };
    }
    json!({
        "kind": "kv",
        "title": title(src, "命令输出"),
        "rows": kv_rows(&ls),
        "err": !ok,
    })
}

fn url(src: &J) -> J {
    let u = opt_str(src, "url");
    if u.is_empty() {
        return err_block(src, "未配置地址");
    }
    let timeout = src.get("opt").and_then(|o| o.get("timeout")).and_then(|x| x.as_u64()).unwrap_or(8000);
    let secs = (timeout / 1000).max(2).to_string();
    let (body, ok) = sysinfo::run(
        "curl",
        &["-sS", "-L", "--max-time", &secs, "-A", "kindle-dash", &u],
        timeout + 2000,
    );
    if !ok || body.trim().is_empty() {
        return err_block(src, "抓取失败（看地址和网络）");
    }

    let trimmed = body.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(j) = serde_json::from_str::<J>(trimmed) {
            let v = pick(&j, &opt_str(src, "path"));
            let rows: Vec<J> = match &v {
                J::Array(a) => a
                    .iter()
                    .take(opt_usize(src, "lines", 6))
                    .map(|x| json!(["", as_text(x)]))
                    .collect(),
                other => vec![json!(["", as_text(other)])],
            };
            return json!({ "kind": "kv", "title": title(src, "接口数据"), "rows": rows });
        }
    }
    json!({
        "kind": "kv",
        "title": title(src, "抓取结果"),
        "rows": kv_rows(&lines(&body, opt_usize(src, "lines", 6))),
    })
}

fn file(src: &J) -> J {
    let p = opt_str(src, "path");
    if p.is_empty() {
        return err_block(src, "未配置路径");
    }
    let p = if let Some(rest) = p.strip_prefix("~") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        format!("{}{}", home, rest)
    } else {
        p
    };
    match std::fs::read_to_string(&p) {
        Ok(raw) => {
            let ls = lines(&raw, opt_usize(src, "lines", 8));
            json!({ "kind": "kv", "title": title(src, "文件内容"), "rows": kv_rows(&ls) })
        }
        Err(e) => err_block(src, &format!("读不到：{}", e.kind())),
    }
}


// ---------------------------------------------------------------- 时间类卡片
//
// 「把中台那两张做进来，再抄几块记录一天时间流逝的卡」。这七块都用本机自己
// 的数据，不联网、不问中台：
//   · 屏幕时间与「我在干」→ 系统 knowledgeC.db（screen.rs）
//   · 「AI 在干」→ 本地会话记录里的时间戳（aiuse.rs）
//   · 沙漏 / 时间轨 / 周月年 / 十二时辰 → 就是现在几点几分，不需要外部数据
//
// 一条原则：数据读不到时把原因写在卡里（「要给完全磁盘访问」），
// 而不是画一排零 —— 一排零会让人以为今天真的什么都没干。


/// 「我在干」就取苹果自己那份屏幕时间（knowledgeC.db 的 /app/usage）。
///
/// 不自己采样：每 20 秒看一眼前台只能记住「那一瞬间」，切得快的一段会整段丢；
/// 系统库是事件级的，App 一切前台就落一条，还带装上之前的历史。
/// 代价是它躲在「完全磁盘访问」后面 —— 但只要签名和路径不变，授权一次就一直有效。
fn human_today() -> (screen::Day, &'static str) {
    (screen::today(false), "屏幕时间")
}

/// 今天过了多少秒、一天多少秒。DST 那两个小时不管：看板是给人看个大概。
fn day_clock() -> (f64, f64) {
    let t = Local::now();
    let sod = t.hour() as f64 * 3600.0 + t.minute() as f64 * 60.0 + t.second() as f64;
    (sod, 86400.0)
}

fn pct_of(x: f64, total: f64) -> f64 {
    if total > 0.0 {
        (x / total).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// 分小时：一天 24 个钟点，「AI 干了多久」和「我在电脑前多久」分两排。
/// 两排而不是叠成一根：叠起来总量对了，可「谁在干」就看不见了 ——
/// 这张卡存在的意义正是把这两件事分开。
fn hours(src: &J) -> J {
    let (sc, src_name) = human_today();
    let ai = aiuse::today(false);
    if !sc.ok && ai.total == 0 {
        return err_block(src, &format!("{}；AI 那边今天也没有会话记录", sc.why));
    }
    let human: Vec<i64> = sc.hours.iter().map(|x| (x / 60.0).round() as i64).collect();
    let ai_m: Vec<u16> = ai.minutes.to_vec();
    let mut peak = 0usize;
    for i in 0..24 {
        let v = human[i] as i64 + ai_m[i] as i64;
        let pv = human[peak] as i64 + ai_m[peak] as i64;
        if v > pv {
            peak = i;
        }
    }
    json!({
        "kind": "hours",
        "title": title(src, "每小时活跃度"),
        "note": if !sc.ok {
            "只有 AI 那一排".to_string()
        } else {
            format!("今天 · {} 份会话", ai.files)
        },
        "peak": peak,
        "ai": ai_m,
        "human": human,
        "ai_total": ai.total,
        "human_total": (sc.total / 60.0).round() as i64,
        "last": ai.last,
        "ok": sc.ok,
        "src": src_name,
    })
}

/// 屏幕时间：每个软件分开，像手机上那份。
fn screen_card(src: &J) -> J {
    let (sc, src_name) = human_today();
    let t = Local::now();
    let want = opt_usize(src, "apps", 5);
    let top: Vec<J> = sc
        .apps
        .iter()
        .take(want)
        .map(|(n, s)| json!([n, s.round() as i64]))
        .collect();
    let top_len = top.len();
    json!({
        "kind": "screen",
        "title": title(src, "应用使用时长"),
        "note": format!("{}月{}日", t.month(), t.day()),
        "total": sc.total.round() as i64,
        "apps": top,
        "n_apps": sc.apps.len(),
        "shown": top_len,
        "yesterday": sc.yesterday.round() as i64,
        "ok": sc.ok,
        "src": src_name,
        "why": sc.why,
    })
}

/// 沙漏：上面剩多少沙，下面就漏了多少 —— 一天就是这一只沙漏。
/// size 管大小（0.6–1.6，一屏塞多块时能压扁一点），style 管长相。
fn hourglass(src: &J) -> J {
    let (mut sod, day) = day_clock();
    // 调试钩子：KD_HG_PCT=0.66 把「已过」钉在任意刻度，用来检查各个沙量下
    // 的形状（沙堆会不会撑破玻璃、漏到瓶外）。不设这个变量就不生效。
    if let Some(v) = std::env::var("KD_HG_PCT").ok().and_then(|x| x.parse::<f64>().ok()) {
        sod = day * v.clamp(0.0, 1.0);
    }
    let pct = pct_of(sod, day);
    let size = opt_f64(src, "size", 1.0).clamp(0.6, 1.6);
    let style = {
        let v = opt_str(src, "style");
        if v.is_empty() {
            "classic".to_string()
        } else {
            v
        }
    };
    json!({
        "kind": "hourglass",
        "title": title(src, "今日沙漏"),
        // 标题旁不再挂百分比：正文第一行就是「已过 99%」，同一个数写两遍
        "note": "",
        "pct": pct,
        "gone": sod.round() as i64,
        "left": (day - sod).round() as i64,
        "size": size,
        "style": style,
    })
}

/// 今天走到哪：一条 24 小时的轨，指针是现在。
/// 跟沙漏重复？不 —— 沙漏看「剩多少」，这条看「几点」，而且能一眼对上刻度。
fn dayrail(src: &J) -> J {
    let (sod, day) = day_clock();
    let t = Local::now();
    json!({
        "kind": "dayrail",
        "title": title(src, "当前时间轴"),
        "note": format!("{:02}:{:02}", t.hour(), t.minute()),
        "pct": pct_of(sod, day),
        "gone": sod.round() as i64,
        "left": (day - sod).round() as i64,
        "hour": t.hour(),
    })
}

/// 周 / 月 / 年：三条进度，都是「过了多少、还剩多少天」。
fn periods(src: &J) -> J {
    let t = Local::now();
    let (sod, _) = day_clock();
    let day = 86400.0;

    // 本周：周一算头（跟日历 App 的默认一致）
    let wd = t.weekday().num_days_from_monday() as f64;
    let wp = (wd * day + sod) / (7.0 * day);
    let wl = (7.0 * day - wd * day - sod) / day;

    // 本月：先求这个月有多少天
    let dim = {
        let (y, m) = (t.year(), t.month());
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        match (NaiveDate::from_ymd_opt(ny, nm, 1), NaiveDate::from_ymd_opt(y, m, 1)) {
            (Some(a), Some(b)) => (a - b).num_days() as f64,
            _ => 30.0,
        }
    };
    let mp = ((t.day() as f64 - 1.0) * day + sod) / (dim * day);
    let ml = (dim * day - (t.day() as f64 - 1.0) * day - sod) / day;

    // 本年
    let diy = match NaiveDate::from_ymd_opt(t.year(), 12, 31) {
        Some(d) => chrono::Datelike::ordinal(&d) as f64,
        None => 365.0,
    };
    let doy = t.ordinal() as f64;
    let yp = ((doy - 1.0) * day + sod) / (diy * day);
    let yl = (diy * day - (doy - 1.0) * day - sod) / day;

    let rows = vec![
        json!(["本周", format!("{}/7", wd as i64 + 1), format!("剩 {} 天", wl.floor() as i64), wp]),
        json!(["本月", format!("{}/{}", t.day(), dim as i64), format!("剩 {} 天", ml.floor() as i64), mp]),
        json!(["本年", format!("{}/{}", doy as i64, diy as i64), format!("剩 {} 天", yl.floor() as i64), yp]),
    ];
    json!({
        "kind": "periods",
        "title": title(src, "周期进度"),
        "note": format!("{} 年", t.year()),
        "rows": rows,
    })
}

/// 十二时辰：中国人的钟点。一个时辰两小时，看得见「这一段还剩多少」。
const SHICHEN: [&str; 12] = ["子", "丑", "寅", "卯", "辰", "巳", "午", "未", "申", "酉", "戌", "亥"];

fn shichen(src: &J) -> J {
    let t = Local::now();
    let idx = ((t.hour() as usize + 1) / 2) % 12;
    let start = (idx * 2 + 23) % 24;
    let end = (start + 2) % 24;
    let into = ((t.hour() as i64 - start as i64 + 24) % 24) as f64 * 3600.0
        + t.minute() as f64 * 60.0
        + t.second() as f64;
    let span = 7200.0;
    let next = (idx + 1) % 12;
    json!({
        "kind": "shichen",
        "title": title(src, "十二时辰"),
        "note": "十二时辰",
        "big": format!("{}时", SHICHEN[idx]),
        "idx": idx,
        "span": format!("{:02}:00–{:02}:00", start, end),
        "next": format!("{}时 {:02}:00", SHICHEN[next], end),
        "pct": pct_of(into, span),
        "left": (span - into).round() as i64,
        "into": into.round() as i64,
    })
}

// ---------------------------------------------------------------- 调度

fn memo() -> &'static Mutex<HashMap<String, (Instant, J)>> {
    static M: OnceLock<Mutex<HashMap<String, (Instant, J)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn clear_memo() {
    memo().lock().unwrap().clear();
}

fn collect_one(src: &J, force: bool) -> J {
    let id = src.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let kind = src.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();

    // clock 永不缓存：缓存了时间就是假的
    let ttl = if kind == "clock" {
        0
    } else {
        (src.get("ttl").and_then(|x| x.as_u64()).unwrap_or(60).max(5)) as u64
    };

    if !force && ttl > 0 {
        if let Some((at, v)) = memo().lock().unwrap().get(&id) {
            if at.elapsed().as_secs() < ttl {
                return v.clone();
            }
        }
    }

    let mut v = match kind.as_str() {
        "clock" => clock(src),
        "system" => system(src),
        "list" => list(src),
        "text" => text_block(src),
        "cmd" => cmd(src),
        "url" => url(src),
        "file" => file(src),
        "hours" => hours(src),
        "screen" => screen_card(src),
        "hourglass" => hourglass(src),
        "dayrail" => dayrail(src),
        "periods" => periods(src),
        "shichen" => shichen(src),
        "divider" => json!({ "kind": "divider", "title": "", "note": "" }),
        other => err_block(src, &format!("未知来源类型：{}", other)),
    };
    v["id"] = json!(id);

    if ttl > 0 {
        memo()
            .lock()
            .unwrap()
            .insert(id, (Instant::now(), v.clone()));
    }
    v
}

pub fn collect_all(state: &J, force: bool) -> Vec<J> {
    let mut out: Vec<J> = Vec::new();
    if let Some(srcs) = state.get("sources").and_then(|x| x.as_array()) {
        for s in srcs {
            if !s.get("on").and_then(|x| x.as_bool()).unwrap_or(true) {
                continue;
            }
            let mut b = collect_one(s, force);
            // 控制台里拖出来的高度 / 大小倍数：不能留在 collect_one 的 TTL 缓存里
            // （缓存存的是采集结果），每次从这里按 source 现取一份覆盖上去 ——
            // 拖动把手时预览下一帧就跟着变，不用等 TTL 过期。
            for key in ["h", "scale"] {
                if let Some(v) = s.get(key) {
                    b[key] = v.clone();
                }
            }
            // 分割线不画在「首尾」和「连着的第二根」：把中间某张卡关掉之后，
            // 它两侧的分割线会贴在一起变成两道杠，看着像脏东西。
            if b.get("kind").and_then(|x| x.as_str()) == Some("divider") {
                let prev_div = out
                    .last()
                    .map(|p| p.get("kind").and_then(|x| x.as_str()) == Some("divider"))
                    .unwrap_or(true);
                if prev_div {
                    continue;
                }
            }
            out.push(b);
        }
    }
    while out
        .last()
        .map(|p| p.get("kind").and_then(|x| x.as_str()) == Some("divider"))
        .unwrap_or(false)
    {
        out.pop();
    }
    // 每次采集顺手喂给「每日存档」：节流 15 秒，跨天自动换文件（见 archive.rs）
    crate::archive::note(&out);
    out
}

pub fn foot_text(state: &J) -> String {
    let (_, _, _, at) = now_info();
    let refresh = state.get("refresh").and_then(|x| x.as_f64()).unwrap_or(60.0).max(10.0);
    let span = if refresh >= 60.0 {
        format!("{} 分钟", (refresh / 60.0).round() as i64)
    } else {
        format!("{} 秒", refresh as i64)
    };
    format!("每 {}刷新 · {}", span, at)
}
