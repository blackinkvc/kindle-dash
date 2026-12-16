// 每日数据存档：把「当天最后看到的画面」以 blocks JSON 的形式存进 data/days/YYYY-MM-DD.json。
//
// 为什么存 blocks 而不是图片：
//   · 一张 PNG 只能看不能算 —— 没法回答「这周 AI 活跃多少小时」「哪天屏幕时间最长」；
//   · blocks 本来就是看板每一块的原始数据（hours 的 24 格、screen 的 App 列表…），
//     出图和做周/月汇总用的是同一份；
//   · 同一天反复采集只覆盖同一个文件，文件里留下的就是「当天结束时」的那一版。
//
// 什么时候写：每次 collect_all 末尾调 note()，同一自然日 15 秒内最多落盘一次；
// 跨天第一次调用会立刻写新一天的文件，前一天的文件从此不再被碰。
// 目录里还留一份 index：不建索引文件，按文件名扫（days 目录里只有 YYYY-MM-DD.json）。

use chrono::{Datelike, Duration as CDur, Local, NaiveDate};
use serde_json::{json, Value as J};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const THROTTLE_SECS: u64 = 15;
const WD_CN: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];

struct St {
    dir: PathBuf,
    day: String,
    last_text: String,
    at: Option<Instant>,
}

static G: OnceLock<Mutex<Option<St>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<St>> {
    G.get_or_init(|| Mutex::new(None))
}

/// 数据根目录（和 state.json 同一个）。只在启动时调用一次。
pub fn init(dir: &Path) {
    let mut g = slot().lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(St {
        dir: dir.to_path_buf(),
        day: String::new(),
        last_text: String::new(),
        at: None,
    });
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn days_dir(dir: &Path) -> PathBuf {
    dir.join("days")
}

fn valid_date(s: &str) -> Option<NaiveDate> {
    if s.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// 采集完成后调一次：把当天画面数据落盘（同日 15s 节流，跨天立刻写）。
pub fn note(blocks: &[J]) {
    let mut g = slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = g.as_mut() else { return };

    let now = Local::now();
    let day = now.format("%Y-%m-%d").to_string();
    let now_i = Instant::now();
    if st.day == day {
        if let Some(t) = st.at {
            if t.elapsed().as_secs() < THROTTLE_SECS {
                return;
            }
        }
    }

    let payload = json!({
        "v": 1,
        "date": day,
        "savedAt": now_ms(),
        "savedAtText": now.format("%Y-%m-%d %H:%M:%S").to_string(),
        "blocks": blocks,
    });
    let text = match serde_json::to_string(&payload) {
        Ok(t) => t,
        Err(_) => return,
    };
    if st.day == day && text == st.last_text {
        st.at = Some(now_i);
        return;
    }

    let dir = days_dir(&st.dir);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join(format!("{}.json", day));
    let tmp = dir.join(format!(".{}.json.tmp", day));
    if fs::write(&tmp, &text).is_ok() && fs::rename(&tmp, &file).is_err() {
        let _ = fs::remove_file(&tmp);
    }
    st.day = day;
    st.last_text = text;
    st.at = Some(now_i);
}

/// 存档目录里已经有哪些天（升序），以及存档文件所在路径。
pub fn index(dir: &Path) -> J {
    let d = days_dir(dir);
    let mut dates: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(&d) {
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if let Some(stem) = name.strip_suffix(".json") {
                if valid_date(stem).is_some() {
                    dates.push(stem.to_string());
                }
            }
        }
    }
    dates.sort();
    dates.reverse(); // 新的在前
    json!({ "ok": true, "dir": d.to_string_lossy(), "days": dates })
}

fn load_day(dir: &Path, date: &str) -> Option<J> {
    let raw = fs::read_to_string(days_dir(dir).join(format!("{}.json", date))).ok()?;
    serde_json::from_str::<J>(&raw).ok()
}

/// 单天原始存档（供 /api/day 用）。返回 Err 时外层给 404。
pub fn day(dir: &Path, date: &str) -> Option<J> {
    valid_date(date)?;
    load_day(dir, date)
}

struct DayAgg {
    ai: i64,
    human: i64,
    screen: i64, // 秒
    ai_h: [i64; 24],
    human_h: [i64; 24],
    apps: Vec<(String, i64)>, // 秒
}

fn num(v: Option<&J>) -> f64 {
    v.and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(0.0)
}

fn agg_blocks(blocks: &[J]) -> DayAgg {
    let mut a = DayAgg {
        ai: 0,
        human: 0,
        screen: 0,
        ai_h: [0; 24],
        human_h: [0; 24],
        apps: Vec::new(),
    };
    for b in blocks {
        match b.get("kind").and_then(|x| x.as_str()).unwrap_or("") {
            "hours" => {
                a.ai = num(b.get("ai_total")).round() as i64;
                a.human = num(b.get("human_total")).round() as i64;
                for (i, arr) in [("ai", &mut a.ai_h), ("human", &mut a.human_h)] {
                    if let Some(vs) = b.get(i).and_then(|x| x.as_array()) {
                        for (k, v) in vs.iter().take(24).enumerate() {
                            arr[k] = num(Some(v)).round() as i64;
                        }
                    }
                }
            }
            "screen" => {
                a.screen = num(b.get("total")).round() as i64;
                if let Some(list) = b.get("apps").and_then(|x| x.as_array()) {
                    for it in list {
                        if let Some(pair) = it.as_array() {
                            let name = pair.first().and_then(|x| x.as_str()).unwrap_or("");
                            let secs = num(pair.get(1)).round() as i64;
                            if !name.is_empty() && secs > 0 {
                                a.apps.push((name.to_string(), secs));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    a
}

fn shift_month(y: i32, m: u32, delta: i32) -> (i32, u32) {
    let t = y * 12 + (m as i32 - 1) + delta;
    (t.div_euclid(12), (t.rem_euclid(12) + 1) as u32)
}

fn period_range(period: &str, offset: i32) -> (NaiveDate, NaiveDate) {
    let today = Local::now().date_naive();
    let off = offset.clamp(-1200, 12);
    if period == "month" {
        let (y, m) = shift_month(today.year(), today.month(), off);
        let (ny, nm) = shift_month(y, m, 1);
        let first = NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(today);
        let last = NaiveDate::from_ymd_opt(ny, nm, 1)
            .and_then(|d| d.pred_opt())
            .unwrap_or(first);
        (first, last)
    } else {
        let monday = today - CDur::days(today.weekday().num_days_from_monday() as i64);
        let start = monday + CDur::days(off as i64 * 7);
        (start, start + CDur::days(6))
    }
}

/// 周 / 月汇总：把区间内每天存档里的 hours / screen 累加起来。
/// 缺失的日子在 days 里标 has:false（不参与日均），所以「记录 3/7 天」一眼能看见。
pub fn summary(dir: &Path, period: &str, offset: i32) -> J {
    let period = if period == "month" { "month" } else { "week" };
    let (from, to) = period_range(period, offset);

    let mut days: Vec<J> = Vec::new();
    let mut ai_total = 0i64;
    let mut hum_total = 0i64;
    let mut scr_total = 0i64;
    let mut ai_hours = [0i64; 24];
    let mut hum_hours = [0i64; 24];
    let mut apps_all: BTreeMap<String, i64> = BTreeMap::new();
    let mut recorded = 0i64;

    let mut d = from;
    while d <= to {
        let ds = d.format("%Y-%m-%d").to_string();
        let wd = WD_CN[d.weekday().num_days_from_monday() as usize].to_string();
        let mut row = json!({ "date": ds, "wd": wd, "has": false });
        if let Some(v) = load_day(dir, &ds) {
            let saved_at = v.get("savedAt").cloned().unwrap_or(json!(0));
            let blocks = v.get("blocks").and_then(|x| x.as_array()).cloned().unwrap_or_default();
            let a = agg_blocks(&blocks);
            recorded += 1;
            ai_total += a.ai;
            hum_total += a.human;
            scr_total += a.screen;
            for i in 0..24 {
                ai_hours[i] += a.ai_h[i];
                hum_hours[i] += a.human_h[i];
            }
            for (n, s) in &a.apps {
                *apps_all.entry(n.clone()).or_insert(0) += *s;
            }
            row = json!({
                "date": ds, "wd": wd, "has": true, "savedAt": saved_at,
                "ai": a.ai, "human": a.human, "screen": (a.screen as f64 / 60.0).round() as i64,
                "apps": a.apps,
            });
        }
        days.push(row);
        d += CDur::days(1);
    }

    // 0 秒的 App（系统库里常见）不进榜：榜里挂着「0 分」只会让人怀疑数据坏了
    let mut top: Vec<(String, i64)> = apps_all.into_iter().filter(|(_, s)| *s > 0).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(10);

    let avg = |v: i64| -> i64 {
        if recorded > 0 {
            (v as f64 / recorded as f64).round() as i64
        } else {
            0
        }
    };

    json!({
        "ok": true,
        "period": period,
        "offset": offset,
        "today": Local::now().format("%Y-%m-%d").to_string(),
        "from": from.format("%Y-%m-%d").to_string(),
        "to": to.format("%Y-%m-%d").to_string(),
        "n_days": (to - from).num_days() + 1,
        "recorded": recorded,
        "days": days,
        "totals": { "ai": ai_total, "human": hum_total, "screen": (scr_total as f64 / 60.0).round() as i64 },
        "avg": {
            "ai": avg(ai_total),
            "human": avg(hum_total),
            "screen": if recorded > 0 { ((scr_total as f64 / 60.0) / recorded as f64).round() as i64 } else { 0 }
        },
        "top_apps": top.iter().map(|(n, s)| json!([n, s])).collect::<Vec<J>>(),
        "ai_hours": ai_hours,
        "human_hours": hum_hours,
    })
}
