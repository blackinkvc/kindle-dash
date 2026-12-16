// 状态：一个 state.json 就是全部真相。
//
// 用 serde_json::Value 而不是强类型 struct 是有意的 —— 这份文件允许用户手工改，
// 字段缺一个不该让整屏白掉。normalize() 负责把缺失/越界的字段补回来。

use serde_json::{json, Value as J};
use std::fs;
use std::path::PathBuf;

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        let _ = fs::create_dir_all(&dir);
        Store { dir }
    }
    pub fn file(&self) -> PathBuf {
        self.dir.join("state.json")
    }
    pub fn log_file(&self) -> PathBuf {
        self.dir.join("log.txt")
    }
    pub fn first_run(&self) -> bool {
        !self.file().exists()
    }
    pub fn load(&self) -> J {
        match fs::read_to_string(self.file()) {
            Ok(raw) => match serde_json::from_str::<J>(&raw) {
                Ok(v) => {
                    let old = v.get("v").and_then(|x| x.as_i64()).unwrap_or(1);
                    let out = normalize(v);
                    // 迁移只在内存里改了数组，磁盘上还是老版本 —— 不写回去，
                    // 下次启动会再迁一遍，用户把新卡删掉也白删（又冒出来）。
                    if old < SCHEMA {
                        let _ = self.save(&out);
                    }
                    out
                }
                Err(_) => {
                    let d = default_state();
                    let _ = self.save(&d);
                    d
                }
            },
            Err(_) => {
                let d = default_state();
                let _ = self.save(&d);
                d
            }
        }
    }
    pub fn save(&self, v: &J) -> J {
        let out = normalize(v.clone());
        if let Ok(txt) = serde_json::to_string_pretty(&out) {
            let tmp = self.dir.join("state.json.tmp");
            if fs::write(&tmp, txt).is_ok() {
                let _ = fs::rename(&tmp, self.file());
            }
        }
        out
    }
}

pub fn default_state() -> J {
    let mut st = json!({
        "v": SCHEMA,
        "refresh": 60,
        "base": 34,
        "width": 600,
        "flash": 150,
        "sources": [
            { "id": "clock", "kind": "clock", "title": "当前时间", "on": true, "ttl": 0,
              "opt": { "countdown": [] } },
            // 三张「这一天是怎么过去」的卡：每小时活跃度看节奏、应用使用时长看都花在哪、
            // 今日沙漏看还剩多少。默认开着，因为它们不需要配置，装上就有数。
            { "id": "hours", "kind": "hours", "title": "每小时活跃度", "on": true, "ttl": 45, "opt": {} },
            { "id": "screen", "kind": "screen", "title": "应用使用时长", "on": true, "ttl": 60,
              "opt": { "apps": 5 } },
            { "id": "hourglass", "kind": "hourglass", "title": "今日沙漏", "on": true, "ttl": 0,
              "opt": { "size": 1.2, "style": "classic" } },
            // 下面三张默认不显示：一屏塞不下七块，先放着，控制台里点一下就出来
            { "id": "dayrail", "kind": "dayrail", "title": "当前时间轴", "on": false, "ttl": 0, "opt": {} },
            { "id": "periods", "kind": "periods", "title": "周期进度", "on": false, "ttl": 0, "opt": {} },
            { "id": "shichen", "kind": "shichen", "title": "十二时辰", "on": false, "ttl": 0, "opt": {} },
            { "id": "todo", "kind": "list", "title": "今日待办", "on": false, "ttl": 0,
              "items": [
                { "t": "在控制台里改这一条", "done": false, "n": "示例" },
                { "t": "插线把设备端脚本装到 Kindle", "done": false, "n": "" }
              ] },
            { "id": "sys", "kind": "system", "title": "本机状态", "on": false, "ttl": 60,
              "opt": { "parts": ["battery", "disk", "mem", "uptime"] } }
        ]
    });
    // 新版里分割线是独立的一块：默认版面每两张卡之间放一条，跟老版视觉一致
    if let Some(arr) = st.get_mut("sources").and_then(|x| x.as_array_mut()) {
        let mut v: Vec<J> = arr.drain(..).collect();
        migrate_v6(&mut v);
        *arr = v;
    }
    st
}

fn clamp_num(v: &J, key: &str, lo: f64, hi: f64, dft: f64) -> f64 {
    let n = v.get(key).and_then(|x| x.as_f64()).unwrap_or(dft);
    if n.is_finite() {
        n.clamp(lo, hi)
    } else {
        dft
    }
}

/// 状态文件的版本。3 = 卡片标题改成正式名 + 沙漏有了尺寸与风格；
/// 6 = 分割线从「每张卡自带的横线」变成独立的一块（可单独增删/拖动/调高）。
const SCHEMA: i64 = 6;

/// v1 的 state.json 里没有时间卡。升级后自动补三张放进来 —— 用户升级
/// 就是为了看到新卡，让他再去控制台一张张点出来是不合理的。
fn migrate_v2(sources: &mut Vec<J>) {
    let has = |k: &str| sources.iter().any(|s| s.get("kind").and_then(|x| x.as_str()) == Some(k));
    let mut add: Vec<J> = Vec::new();
    if !has("hours") {
        add.push(json!({ "id": "hours", "kind": "hours", "title": "每小时活跃度", "on": true, "ttl": 45, "opt": {} }));
    }
    if !has("screen") {
        add.push(json!({ "id": "screen", "kind": "screen", "title": "应用使用时长", "on": true, "ttl": 60,
                         "opt": { "apps": 5 } }));
    }
    if !has("hourglass") {
        add.push(json!({ "id": "hourglass", "kind": "hourglass", "title": "今日沙漏", "on": true, "ttl": 0,
                         "opt": { "size": 1.2, "style": "classic" } }));
    }
    if add.is_empty() {
        return;
    }
    // 插在「现在」后面：时间卡连着看才有意义，丢到末尾会被挤到屏幕外面
    let at = sources
        .iter()
        .position(|s| s.get("kind").and_then(|x| x.as_str()) == Some("clock"))
        .map(|i| i + 1)
        .unwrap_or(0);
    for (i, s) in add.into_iter().enumerate() {
        sources.insert(at + i, s);
    }
}

/// 老标题 → 新标题。只换「还是默认那个名字」的卡片：用户自己写过的标题
/// （「老婆的待办」）不能因为升级被改掉。
fn migrate_v3(sources: &mut [J]) {
    const FIX: [(&str, &str, &str); 11] = [
        ("clock", "现在", "当前时间"),
        ("hours", "分小时", "每小时活跃度"),
        ("screen", "屏幕时间", "应用使用时长"),
        ("hourglass", "沙漏", "今日沙漏"),
        ("dayrail", "今天走到哪", "当前时间轴"),
        ("periods", "周月年", "周期进度"),
        ("shichen", "时辰", "十二时辰"),
        ("list", "今天要做的", "今日待办"),
        ("list", "清单", "待办清单"),
        ("system", "这台 Mac", "本机状态"),
        ("system", "本机", "本机状态"),
    ];
    for s in sources.iter_mut() {
        let kind = s.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let now = s.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if let Some((_, _, new)) = FIX.iter().find(|(k, old, _)| *k == kind && *old == now) {
            if let Some(o) = s.as_object_mut() {
                o.insert("title".into(), json!(new));
            }
        }
        // 沙漏补上尺寸与风格的默认值，老状态里没有这两项，读的时候会取默认
        if kind == "hourglass" {
            if let Some(o) = s.as_object_mut() {
                let opt = o.entry("opt").or_insert_with(|| json!({}));
                if let Some(op) = opt.as_object_mut() {
                    if op.get("size").is_none() {
                        op.insert("size".into(), json!(1.2));
                    }
                    if op.get("style").is_none() {
                        op.insert("style".into(), json!("classic"));
                    }
                }
            }
        }
    }
}

/// v4：v3 只改了九种「时间/系统」卡的旧名，text/cmd/url/file 这四张自由内容卡
/// 还留着「文字 / 命令 / 网址 / 文件」这种词，摆在标题位上不像标题。这一版补齐；
/// 顺带把标题为空的自定义卡补上默认名 —— 空标题的卡在屏上只有一行正文，看不出是什么。
fn migrate_v4(sources: &mut [J]) {
    const FIX: [(&str, &str, &str); 6] = [
        ("text", "文字", "文字块"),
        ("text", "内容", "文字块"),
        ("cmd", "命令", "命令输出"),
        ("url", "网址", "网络数据"),
        ("url", "接口", "网络数据"),
        ("file", "文件", "文件内容"),
    ];
    const DFT: [(&str, &str); 4] = [
        ("text", "文字块"),
        ("cmd", "命令输出"),
        ("url", "网络数据"),
        ("file", "文件内容"),
    ];
    for s in sources.iter_mut() {
        let kind = s.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let now = s.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let fixed = FIX
            .iter()
            .find(|(k, old, _)| *k == kind && *old == now)
            .map(|(_, _, new)| *new)
            .or_else(|| {
                if now.trim().is_empty() {
                    DFT.iter().find(|(k, _)| *k == kind).map(|(_, n)| *n)
                } else {
                    None
                }
            });
        if let Some(new) = fixed {
            if let Some(o) = s.as_object_mut() {
                o.insert("title".into(), json!(new));
            }
        }
    }
}

/// v5：文字块卡的标题去掉。这张卡整个内容就是那一段话，顶上再压一行「文字块」
/// 只是把版面吃掉一行还给不出信息 —— 标题为空时排版本来就不画标题行。
/// 只清「还是默认名」的，自己写过标题的不动。
fn migrate_v5(sources: &mut [J]) {
    const DFT: [&str; 3] = ["文字块", "文字", "内容"];
    for s in sources.iter_mut() {
        if s.get("kind").and_then(|x| x.as_str()) != Some("text") {
            continue;
        }
        let now = s.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if now.trim().is_empty() || DFT.contains(&now.as_str()) {
            if let Some(o) = s.as_object_mut() {
                o.insert("title".into(), json!(""));
            }
        }
    }
}

/// v6：分割线成为独立的一块。
/// 老版每张卡画的时候自带一条横线（`Op::Rule`），位置绑死在前一张卡的底部，
/// 删不掉、改不了、也没法在两张卡之间多加一条。v6 把横线拆成 `kind:"divider"`
/// 的独立源，跟卡片一样排在 sources 里：能上下移、能删、能调高度；
/// 老状态在每两张相邻卡之间补一条，画面跟升级前一样。
fn migrate_v6(sources: &mut Vec<J>) {
    if sources
        .iter()
        .any(|s| s.get("kind").and_then(|x| x.as_str()) == Some("divider"))
    {
        return;
    }
    let mut out: Vec<J> = Vec::new();
    let mut n = 1;
    for s in sources.drain(..) {
        if !out.is_empty() {
            out.push(json!({
                "id": format!("dv{}", n), "kind": "divider", "title": "分割线",
                "on": true, "opt": {}
            }));
            n += 1;
        }
        out.push(s);
    }
    *sources = out;
}

fn normalize(v: J) -> J {
    let mut out = if v.is_object() { v } else { default_state() };
    let old = out.get("v").and_then(|x| x.as_i64()).unwrap_or(1);

    // 先算完所有要夹的数值，再拿可变借用 —— 否则借用期冲突
    let refresh = clamp_num(&out, "refresh", 10.0, 3600.0, 60.0).round();
    let base = clamp_num(&out, "base", 16.0, 64.0, 34.0);
    let width = clamp_num(&out, "width", 320.0, 1200.0, 600.0);
    // flash 允许显式 0（设备端不做全刷）
    let flash = out
        .get("flash")
        .and_then(|x| x.as_f64())
        .unwrap_or(150.0)
        .clamp(0.0, 600.0);

    let mut sources: Vec<J> = out
        .get("sources")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.get("kind").and_then(|k| k.as_str()).is_some())
        .collect();

    if sources.is_empty() {
        sources = default_state()["sources"].as_array().cloned().unwrap_or_default();
    }
    if old < SCHEMA {
        migrate_v2(&mut sources);
        migrate_v3(&mut sources);
        migrate_v4(&mut sources);
        migrate_v5(&mut sources);
        migrate_v6(&mut sources);
    }
    for (i, s) in sources.iter_mut().enumerate() {
        if let Some(o) = s.as_object_mut() {
            if o.get("id").and_then(|x| x.as_str()).unwrap_or("").is_empty() {
                o.insert("id".into(), json!(format!("s{}", i + 1)));
            }
            if o.get("on").is_none() {
                o.insert("on".into(), json!(true));
            }
            // 每张卡自己的高度倍数 / 大小倍数（控制台拖把手写进来）。缺省 = 1，不落盘；
            // 越界或被手改坏的值夹回来，别让一张卡把整屏撑爆。
            for (key, lo, hi) in [("h", 0.6, 3.0), ("scale", 0.7, 1.6)] {
                if let Some(x) = o.get(key).and_then(|v| v.as_f64()) {
                    let v = if x.is_finite() { x.clamp(lo, hi) } else { 1.0 };
                    o.insert(key.into(), json!(v));
                }
            }
        }
    }

    if let Some(obj) = out.as_object_mut() {
        obj.insert("v".into(), json!(SCHEMA));
        obj.insert("refresh".into(), json!(refresh));
        obj.insert("base".into(), json!(base));
        obj.insert("width".into(), json!(width));
        obj.insert("flash".into(), json!(flash));
        obj.insert("sources".into(), json!(sources));
    }
    out
}
