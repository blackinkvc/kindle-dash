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

use crate::net;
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
        "title": title(src, "现在"),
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
            "load" => "负载",
            "uptime" => "已运行",
            "ip" => "地址",
            other => other,
        };
        rows.push(json!([label, v]));
    }
    json!({ "kind": "kv", "title": title(src, "本机"), "rows": rows })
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
        "title": title(src, "清单"),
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
        "title": title(src, "命令"),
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
            return json!({ "kind": "kv", "title": title(src, "接口"), "rows": rows });
        }
    }
    json!({
        "kind": "kv",
        "title": title(src, "内容"),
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
            json!({ "kind": "kv", "title": title(src, "文件"), "rows": kv_rows(&ls) })
        }
        Err(e) => err_block(src, &format!("读不到：{}", e.kind())),
    }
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
    let mut out = Vec::new();
    if let Some(srcs) = state.get("sources").and_then(|x| x.as_array()) {
        for s in srcs {
            if s.get("on").and_then(|x| x.as_bool()).unwrap_or(true) {
                out.push(collect_one(s, force));
            }
        }
    }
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
