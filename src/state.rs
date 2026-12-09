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
                Ok(v) => normalize(v),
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
    json!({
        "v": 1,
        "refresh": 60,
        "base": 34,
        "width": 600,
        "flash": 150,
        "sources": [
            { "id": "clock", "kind": "clock", "title": "现在", "on": true, "ttl": 0,
              "opt": { "countdown": [] } },
            { "id": "todo", "kind": "list", "title": "今天要做的", "on": true, "ttl": 0,
              "items": [
                { "t": "在控制台里改这一条", "done": false, "n": "示例" },
                { "t": "插线把设备端脚本装到 Kindle", "done": false, "n": "" }
              ] },
            { "id": "sys", "kind": "system", "title": "这台 Mac", "on": true, "ttl": 60,
              "opt": { "parts": ["battery", "disk", "mem", "uptime"] } }
        ]
    })
}

fn clamp_num(v: &J, key: &str, lo: f64, hi: f64, dft: f64) -> f64 {
    let n = v.get(key).and_then(|x| x.as_f64()).unwrap_or(dft);
    if n.is_finite() {
        n.clamp(lo, hi)
    } else {
        dft
    }
}

fn normalize(v: J) -> J {
    let mut out = if v.is_object() { v } else { default_state() };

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
    for (i, s) in sources.iter_mut().enumerate() {
        if let Some(o) = s.as_object_mut() {
            if o.get("id").and_then(|x| x.as_str()).unwrap_or("").is_empty() {
                o.insert("id".into(), json!(format!("s{}", i + 1)));
            }
            if o.get("on").is_none() {
                o.insert("on".into(), json!(true));
            }
        }
    }

    if let Some(obj) = out.as_object_mut() {
        obj.insert("v".into(), json!(1));
        obj.insert("refresh".into(), json!(refresh));
        obj.insert("base".into(), json!(base));
        obj.insert("width".into(), json!(width));
        obj.insert("flash".into(), json!(flash));
        obj.insert("sources".into(), json!(sources));
    }
    out
}
