// 本地 HTTP 服务：Kindle 只跟它说话，控制台也是。
//
// 端口对所有网卡开放 —— 设备可能在同一局域网，也可能经 Tailscale 从外面进来，
// 用哪个地址由用户在引导里挑，服务端不替用户决定。
//
// 路由与原来那版逐条对齐（前端 index.html 没换），只有「出图引擎」换了：
// 以前是 Chromium 截图，现在是 Rust 自己排版 + 光栅化。

use serde_json::{json, Value as J};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::{Method, Server};

use crate::collect;
use crate::fonts::FontSet;
use crate::layout::{self, Rect};
use crate::net;
use crate::pngenc;
use crate::state::Store;

const CONSOLE_HTML: &str = include_str!("../public/index.html");
const DEV_DASH: &str = include_str!("../device/dash-loop.sh");
const DEV_TOUCH: &str = include_str!("../device/touch-watch.sh");
const DEV_START: &str = include_str!("../device/Kindle看板.sh");
const DEV_STOP: &str = include_str!("../device/Kindle看板停止.sh");
const DEV_SELF: &str = include_str!("../device/设备自检.sh");

const DEFAULT_W: u32 = 1236;
const DEFAULT_H: u32 = 1648;

pub struct Pull {
    pub at: i64,
    pub ip: String,
    pub ua: String,
    pub w: u32,
    pub h: u32,
    pub n: u64,
}

pub struct Touch {
    pub alive_at: i64,
    pub dev: String,
    pub sw: i64,
    pub sh: i64,
    pub range: String,
    pub last_at: i64,
    pub last_x: i64,
    pub last_y: i64,
    pub last_hit: String,
    /// 设备端最近一次上报的「状态短句」：boot / ok / noddev names=… / r4095。
    /// 触摸按钮没反应时，先看这一句就知道卡在「进程没起」还是「没认出设备」。
    pub note: String,
}

pub struct App {
    pub store: Store,
    pub fonts: FontSet,
    pub port: u16,
    png: Mutex<HashMap<String, (Instant, Arc<Vec<u8>>)>>,
    nav: Mutex<HashMap<String, (Rect, Rect)>>,
    render: Mutex<()>,
    pull: Mutex<Pull>,
    touch: Mutex<Touch>,
    logf: Mutex<Option<std::fs::File>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl App {
    pub fn new(store: Store, fonts: FontSet, port: u16) -> Arc<App> {
        let logf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(store.log_file())
            .ok();
        Arc::new(App {
            store,
            fonts,
            port,
            png: Mutex::new(HashMap::new()),
            nav: Mutex::new(HashMap::new()),
            render: Mutex::new(()),
            pull: Mutex::new(Pull {
                at: 0,
                ip: String::new(),
                ua: String::new(),
                w: 0,
                h: 0,
                n: 0,
            }),
            touch: Mutex::new(Touch {
                alive_at: 0,
                dev: String::new(),
                sw: 0,
                sh: 0,
                range: String::new(),
                last_at: 0,
                last_x: 0,
                last_y: 0,
                last_hit: String::new(),
                note: String::new(),
            }),
            logf: Mutex::new(logf),
        })
    }

    pub fn log(&self, line: &str) {
        let ts = chrono::Local::now().format("%H:%M:%S");
        let s = format!("{} {}\n", ts, line);
        eprint!("{}", s);
        if let Some(f) = self.logf.lock().unwrap().as_mut() {
            let _ = f.write_all(s.as_bytes());
            let _ = f.flush();
        }
    }

    pub fn file(&self) -> PathBuf {
        self.store.file()
    }
}

fn send(req: crate::http::Request, code: u16, body: Vec<u8>, mime: &str) {
    req.respond(code, mime, &body);
}

fn send_text(req: crate::http::Request, code: u16, body: &str, mime: &str) {
    send(req, code, body.as_bytes().to_vec(), mime);
}

fn qs(url: &str) -> HashMap<String, String> {
    let q = url.split_once('?').map(|x| x.1).unwrap_or("");
    let mut m = HashMap::new();
    for kv in q.split('&').filter(|x| !x.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        let dec = |s: &str| crate::http::pct_decode(s);
        m.insert(dec(k), dec(v));
    }
    m
}

fn num_get(q: &HashMap<String, String>, k: &str) -> Option<i64> {
    q.get(k).and_then(|v| v.trim().parse::<f64>().ok()).map(|v| v.round() as i64)
}

/// 应用自己的 .app 路径（在 bundle 里跑才能反推出来；直接跑二进制就没有）。
fn bundle_path() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let mut p = exe.clone();
    for _ in 0..4 {
        p = p.parent()?.to_path_buf();
        if p.extension().and_then(|e| e.to_str()) == Some("app") {
            return Some(p.to_string_lossy().to_string());
        }
    }
    Some(exe.parent()?.to_string_lossy().to_string())
}

/// 屏幕时间这块的真实状态：读得到 / 读不到的原因 / 库在哪 / 只差一个授权。
fn perm_json() -> J {
    let d = crate::screen::today(true);
    let db = crate::screen::db_path();
    json!({
        "screen": {
            "ok": d.ok,
            "why": d.why,
            "db": db.to_string_lossy(),
            "dbExists": db.exists(),
            // 库在、却读不出来 —— 那就只差「完全磁盘访问」这一件事
            "needsFda": db.exists() && !d.ok,
            "total": d.total.round() as i64,
        },
        "app": bundle_path(),
        "kind": "system-screen-time（苹果自己的屏幕使用记录，非自采集）",
    })
}

fn geometry(q: &HashMap<String, String>) -> (u32, u32) {
    let pick = |k: &str, lo: i64, hi: i64, dft: u32| -> u32 {
        match num_get(q, k) {
            Some(n) if n >= lo && n <= hi => n as u32,
            _ => dft,
        }
    };
    (pick("w", 200, 4000, DEFAULT_W), pick("h", 200, 5000, DEFAULT_H))
}

fn geom_key(w: u32, h: u32) -> String {
    format!("{}x{}", w, h)
}

fn hash(s: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish())[..10].to_string()
}

// 版本号 = 内容 + 当前时间桶 + 按钮几何。
// 时间桶必须有（图上的时间是画进去的，不掺就永不重拉）；几何也必须掺
// （设备先问版本号再拉图，第一次问到的坐标还是 0）。
fn state_rev(app: &App) -> String {
    let st = app.store.load();
    let refresh = st.get("refresh").and_then(|x| x.as_f64()).unwrap_or(60.0).max(10.0);
    let slot = (now_ms() as f64 / (refresh * 1000.0)).floor() as i64;
    let navs = app
        .nav
        .lock()
        .unwrap()
        .iter()
        .map(|(k, (b, r))| format!("{}:{}:{}:{}:{}|{}:{}:{}:{}", k, b.x, b.y, b.w, b.h, r.x, r.y, r.w, r.h))
        .collect::<Vec<_>>()
        .join(";");
    hash(&format!(
        "{}|{}|{}",
        serde_json::to_string(&st).unwrap_or_default(),
        navs,
        slot
    ))
}

fn rects(app: &App, w: u32, h: u32) -> (Rect, Rect) {
    let m = app.nav.lock().unwrap();
    m.get(&geom_key(w, h)).cloned().unwrap_or((Rect::default(), Rect::default()))
}

fn render_png(app: &Arc<App>, w: u32, h: u32, fresh: bool) -> Result<Arc<Vec<u8>>, String> {
    const TTL: Duration = Duration::from_secs(30);
    let key = geom_key(w, h);

    if !fresh {
        if let Some((at, buf)) = app.png.lock().unwrap().get(&key) {
            if at.elapsed() < TTL {
                return Ok(buf.clone());
            }
        }
    }

    // 同一尺寸并发只渲染一次（两台设备同时拉图时很常见）
    let _lk = app.render.lock().unwrap();
    if !fresh {
        if let Some((at, buf)) = app.png.lock().unwrap().get(&key) {
            if at.elapsed() < TTL {
                return Ok(buf.clone());
            }
        }
    }

    let st = app.store.load();
    let blocks = collect::collect_all(&st, false);

    let mut st2 = st.clone();
    st2["__foot"] = json!(collect::foot_text(&st));

    let t0 = Instant::now();
    // 双缓冲兜底：有的 Kindle 固件把 fb 的「高」报成面板高的两倍（实测
    // 1248×3296）。照单全收会按两倍高排版 —— 内容纵向撑开、上屏只看到上半张，
    // 用户的原话是「太大了，显示不完全」。设备端脚本已经会除二，但这台设备的
    // 脚本还没更新到那一版，所以这里再兜一层：按一半高排版、画在图片顶部，
    // 下半留白。**返回尺寸仍然是设备要的那个**，它自己的尺寸校验才不会丢帧。
    let logical_h = if h > w.saturating_mul(9) / 5 { h / 2 } else { h };
    let r = layout::render(&app.fonts, &st2, &blocks, w, logical_h);
    let (back, reload) = (r.back, r.reload);
    let gray = if logical_h == h {
        r.gray
    } else {
        let mut full = vec![255u8; (w * h) as usize];
        let n = r.gray.len().min(full.len());
        full[..n].copy_from_slice(&r.gray[..n]);
        full
    };
    let png = pngenc::encode_gray(w, h, &gray);
    if png.is_empty() {
        return Err("PNG 编码失败".into());
    }
    app.log(&format!(
        "render {}x{}{} {}ms {}KB 缩放{:.2}",
        w,
        h,
        if logical_h == h {
            String::new()
        } else {
            format!("（面板 {}，双缓冲已折算）", logical_h)
        },
        t0.elapsed().as_millis(),
        png.len() / 1024,
        r.scale
    ));

    app.nav.lock().unwrap().insert(key.clone(), (back, reload));
    let arc = Arc::new(png);
    app.png
        .lock()
        .unwrap()
        .insert(key, (Instant::now(), arc.clone()));
    Ok(arc)
}

// ---- 插线探测与安装 ---------------------------------------------------

fn looks_like_kindle(dir: &Path) -> bool {
    dir.join("system").join("version.txt").exists()
        || (dir.join("documents").is_dir() && dir.join("system").is_dir())
}

fn fw_string(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("system").join("version.txt"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn fw_num(s: &str) -> u64 {
    let v: Vec<&str> = s.split('.').collect();
    let g = |i: usize| -> u64 { v.get(i).and_then(|x| x.trim().parse::<u64>().ok()).unwrap_or(0) };
    if v.len() < 2 {
        return 0;
    }
    g(0) * 1_000_000 + g(1) * 1000 + g(2)
}

fn classify(fw: &str) -> (&'static str, &'static str) {
    let v = fw_num(fw);
    if v == 0 {
        return ("unknown", "认不出固件号");
    }
    if v <= fw_num("5.16.2") {
        return ("legacy", "早期越狱（hotfix 之前）");
    }
    if v <= fw_num("5.19.5") {
        return ("ok", "已验证区间");
    }
    ("too-new", "固件过新，未验证")
}

fn scan_mounts() -> Vec<J> {
    let mut out = Vec::new();

    // Windows 上 Kindle 是盘符（D:\ ...），不是挂载点目录。
    // 直接试 D–Z：26 次 stat，比调 PowerShell 枚举快得多。
    #[cfg(windows)]
    {
        for c in b'D'..=b'Z' {
            let root = format!("{}:\\", c as char);
            let dir = PathBuf::from(&root);
            if !dir.is_dir() || !looks_like_kindle(&dir) {
                continue;
            }
            let fw = fw_string(&dir);
            let (tier, label) = classify(&fw);
            out.push(json!({
                "mount": root,
                "name": format!("{}:", c as char),
                "fw": fw,
                "tier": tier,
                "label": label,
                "hasDash": dir.join("kindle-dash").is_dir(),
            }));
        }
    }

    #[cfg(target_os = "macos")]
    {
        let root = Path::new("/Volumes");
        if let Ok(rd) = std::fs::read_dir(root) {
            for e in rd.flatten() {
                let dir = e.path();
                if !looks_like_kindle(&dir) {
                    continue;
                }
                let fw = fw_string(&dir);
                let (tier, label) = classify(&fw);
                out.push(json!({
                    "mount": dir.to_string_lossy(),
                    "name": e.file_name().to_string_lossy(),
                    "fw": fw,
                    "tier": tier,
                    "label": label,
                    "hasDash": dir.join("kindle-dash").is_dir(),
                }));
            }
        }
    }
    out
}

fn install_to(app: &Arc<App>, mount: &str) -> J {
    let dir = PathBuf::from(mount);
    if !dir.exists() {
        return json!({ "ok": false, "why": "挂载点不存在" });
    }
    if !looks_like_kindle(&dir) {
        return json!({ "ok": false, "why": "这个卷不像 Kindle（没有 system/version.txt）" });
    }

    let a = net::preferred(app.port);
    let pick = a.get("preferred").cloned().unwrap_or(J::Null);
    let ip = pick.get("ip").and_then(|x| x.as_str()).unwrap_or("");
    if ip.is_empty() {
        return json!({ "ok": false, "why": "这台机器没有可用的网络地址（先连 WiFi）" });
    }
    let base = format!("http://{}:{}", ip, app.port);

    let dash_dir = dir.join("kindle-dash");
    if let Err(e) = std::fs::create_dir_all(&dash_dir) {
        return json!({ "ok": false, "why": format!("建目录失败：{}", e) });
    }

    let conf = format!(
        "# 由 Kindle 看板自动生成 —— 换网络后在应用里重新点一次「装到 Kindle」即可\n\
         DASH_URL=\"{}/screen.png\"\nREV_URL=\"{}/api/rev\"\nTOUCH_URL=\"{}/api/touch\"\nINTERVAL=600\nPOLL=20\n",
        base, base, base
    );

    let mut copied: Vec<String> = Vec::new();
    let files: [(&str, &str); 2] = [
        ("dash-loop.sh", DEV_DASH),
        ("touch-watch.sh", DEV_TOUCH),
    ];
    for (name, body) in files {
        if std::fs::write(dash_dir.join(name), body).is_ok() {
            copied.push(name.to_string());
        }
    }
    let _ = std::fs::write(dash_dir.join("config.sh"), conf);

    // 图书馆里的入口（Scriptlet）：Kindle 会把这些 .sh 自动列出来
    let docs = dir.join("documents");
    if docs.is_dir() {
        for (name, body) in [
            ("Kindle看板.sh", DEV_START),
            ("Kindle看板停止.sh", DEV_STOP),
            ("设备自检.sh", DEV_SELF),
        ] {
            if std::fs::write(docs.join(name), body).is_ok() {
                copied.push(name.to_string());
            }
        }
    }

    app.log(&format!("install: {} -> {} @ {}", mount, copied.join(","), base));
    json!({
        "ok": true,
        "copied": copied,
        "dashDir": dash_dir.to_string_lossy(),
        "url": base,
    })
}

// ---- 路由 -------------------------------------------------------------

fn ua_of(req: &crate::http::Request) -> String {
    req.header("user-agent").unwrap_or("").to_string()
}

/// body 在 http.rs 里按 Content-Length 一次读完并截断过，这里只做 UTF-8 解码。
fn read_body(req: &crate::http::Request) -> String {
    String::from_utf8_lossy(&req.body).into_owned()
}

fn screen_html(state: &J, blocks: &[J]) -> String {
    let mut body = String::new();
    for b in blocks {
        let kind = b.get("kind").and_then(|x| x.as_str()).unwrap_or("");
        let title = b.get("title").and_then(|x| x.as_str()).unwrap_or("");
        body.push_str("<section>");
        if !title.is_empty() {
            body.push_str(&format!("<h2>{}</h2>", esc(title)));
        }
        match kind {
            "clock" => {
                body.push_str(&format!(
                    "<div class=big>{}</div><div class=sub>{}</div>",
                    esc(b.get("big").and_then(|x| x.as_str()).unwrap_or("")),
                    esc(b.get("sub").and_then(|x| x.as_str()).unwrap_or(""))
                ));
            }
            "list" => {
                body.push_str("<ul>");
                for it in b.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                    let done = it.get("done").and_then(|x| x.as_bool()).unwrap_or(false);
                    body.push_str(&format!(
                        "<li class=\"{}\">{} {}</li>",
                        if done { "done" } else { "" },
                        if done { "●" } else { "○" },
                        esc(it.get("t").and_then(|x| x.as_str()).unwrap_or(""))
                    ));
                }
                body.push_str("</ul>");
            }
            "text" => {
                body.push_str(&format!(
                    "<p>{}</p>",
                    esc(b.get("text").and_then(|x| x.as_str()).unwrap_or(""))
                ));
            }
            _ => {
                body.push_str("<table>");
                for r in b.get("rows").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
                    let a = r.as_array();
                    body.push_str(&format!(
                        "<tr><th>{}</th><td>{}</td></tr>",
                        esc(a.and_then(|x| x.first()).and_then(|x| x.as_str()).unwrap_or("")),
                        esc(a.and_then(|x| x.get(1)).and_then(|x| x.as_str()).unwrap_or(""))
                    ));
                }
                body.push_str("</table>");
            }
        }
        body.push_str("</section>");
    }
    let refresh = state.get("refresh").and_then(|x| x.as_f64()).unwrap_or(60.0) as i64;
    format!(
        "<!DOCTYPE html><html lang=zh-CN><head><meta charset=utf-8>\
         <meta http-equiv=refresh content={}><title>看板</title><style>\
         body{{font-family:-apple-system,'PingFang SC','Microsoft YaHei',sans-serif;\
         max-width:680px;margin:24px auto;padding:0 18px;color:#111;line-height:1.5}}\
         section{{border-top:2px solid #000;padding-top:10px;margin-top:18px}}\
         section:first-child{{border-top:0;margin-top:0}}\
         h2{{font-size:15px;margin:0 0 6px}} .big{{font-size:64px;font-weight:700;line-height:1.05}}\
         .sub{{color:#333}} table{{width:100%;border-collapse:collapse}}\
         th{{text-align:left;color:#555;font-size:12px;font-weight:400;padding:2px 8px 2px 0;white-space:nowrap}}\
         td{{text-align:right;font-weight:600}} li{{list-style:none}} .done{{color:#777;text-decoration:line-through}}\
         </style></head><body>{}</body></html>",
        refresh, body
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn serve(app: Arc<App>, server: Server) {
    loop {
        match server.accept() {
            Ok(req) => {
                let a = app.clone();
                std::thread::spawn(move || route(&a, req));
            }
            // 断在半路连接、超时的客户端都在这里：不是错误，继续等下一个
            Err(_) => continue,
        }
    }
}

fn route(app: &Arc<App>, req: crate::http::Request) {
    let url = req.target.clone();
    let path = req.path().to_string();
    let q = qs(&url);

    match path.as_str() {
        "/" | "/console" => {
            send_text(req, 200, CONSOLE_HTML, "text/html; charset=utf-8");
            return;
        }

        "/health" => {
            send_text(req, 200, "ok", "text/plain; charset=utf-8");
            return;
        }

        "/screen" => {
            let st = app.store.load();
            let blocks = collect::collect_all(&st, q.get("force").map(|v| v == "1").unwrap_or(false));
            let html = screen_html(&st, &blocks);
            send_text(req, 200, &html, "text/html; charset=utf-8");
            return;
        }

        "/screen.png" => {
            let (w, h) = geometry(&q);
            let fresh = q.get("fresh").map(|v| v == "1").unwrap_or(false);
            let buf = match render_png(app, w, h, fresh) {
                Ok(b) => b,
                Err(e) => {
                    app.log(&format!("render 失败: {}", e));
                    send_text(req, 503, &format!("出图失败：{}", e), "text/plain; charset=utf-8");
                    return;
                }
            };

            // 只有真正的设备请求才记「在线」：控制台自己的预览也是同机请求，
            // 算进去就会出现「没插线也说设备在线」。
            let ua = ua_of(&req);
            let is_preview = q.get("preview").map(|v| v == "1").unwrap_or(false)
                || (ua.contains("Chrome") && ua.contains("Macintosh"))
                || ua.contains("Safari");
            let ip = req
                .remote_addr()
                .map(|a| a.ip().to_string())
                .unwrap_or_default();
            // 本机回环也不算设备：`curl localhost/screen.png` 会把「在线」点亮成
            // 假绿点（实测踩过 —— 用 curl 验出图，控制台就说 Kindle 已连上）。
            let is_loop = ip == "127.0.0.1" || ip == "::1" || ip.is_empty();
            if !is_preview && !is_loop {
                let mut p = app.pull.lock().unwrap();
                p.at = now_ms();
                p.ip = ip;
                p.ua = ua;
                p.w = w;
                p.h = h;
                p.n += 1;
            }
            send(req, 200, (*buf).clone(), "image/png");
            return;
        }

        "/api/rev" => {
            let (w, h) = geometry(&q);
            let (b, r) = rects(app, w, h);
            let body = format!(
                "{} {} {} {} {} {} {} {} {} {} {}\n",
                state_rev(app),
                w,
                h,
                b.x,
                b.y,
                b.w,
                b.h,
                r.x,
                r.y,
                r.w,
                r.h
            );
            send_text(req, 200, &body, "text/plain; charset=utf-8");
            return;
        }

        "/api/touch" => {
            let n = |k: &str| num_get(&q, k).unwrap_or(0);
            let names = q.get("names").cloned().unwrap_or_default();
            let mut note = q.get("note").cloned().unwrap_or_default();
            if !names.is_empty() {
                note = format!("{note} names={names}");
            }
            if q.contains_key("hello") {
                let mut t = app.touch.lock().unwrap();
                // 只要这个请求到了，就说明监听进程活着 —— 以前只在「找到设备」
                // 那一步才发心跳，于是「没起」和「找不到设备」在服务端一模一样。
                t.alive_at = now_ms();
                t.dev = q.get("dev").cloned().unwrap_or_default();
                t.sw = n("sw");
                t.sh = n("sh");
                t.range = q.get("range").cloned().unwrap_or_default();
                if note != t.note {
                    app.log(&format!("touch {} dev={} {}x{}", note, t.dev, t.sw, t.sh));
                    t.note = note;
                }
            } else {
                let mut t = app.touch.lock().unwrap();
                t.last_at = now_ms();
                t.last_x = n("x");
                t.last_y = n("y");
                t.last_hit = q.get("hit").cloned().unwrap_or_default();
                app.log(&format!("touch {} @ {},{}", t.last_hit, t.last_x, t.last_y));
            }
            send_text(req, 200, "ok", "text/plain; charset=utf-8");
            return;
        }

        "/api/state" => {
            if req.method == Method::Post {
                // 只认 application/json：浏览器里任何一个网页都能向 127.0.0.1:8787 发
                // 跨站表单（text/plain 那种算「简单请求」，不触发预检），一旦能写 state
                // 就能加一张 cmd 卡 = 在我们这台机器上执行任意命令。要求 JSON 之后，
                // 跨站请求必须先过 CORS 预检，而这里根本不答预检，于是被浏览器拦掉。
                let is_json = req
                    .header("content-type")
                    .map(|v| v.trim().to_ascii_lowercase().starts_with("application/json"))
                    .unwrap_or(false);
                if !is_json {
                    send_text(
                        req,
                        415,
                        "需要 Content-Type: application/json",
                        "text/plain; charset=utf-8",
                    );
                    return;
                }
                let body = read_body(&req);
                let v: J = match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(_) => {
                        send_text(req, 400, "bad json", "text/plain; charset=utf-8");
                        return;
                    }
                };
                let saved = app.store.save(&v);
                collect::clear_memo();
                app.png.lock().unwrap().clear();
                send_text(
                    req,
                    200,
                    &json!({ "ok": true, "state": saved }).to_string(),
                    "application/json",
                );
                return;
            }
            send_text(req, 200, &app.store.load().to_string(), "application/json");
            return;
        }

        "/api/blocks" => {
            let st = app.store.load();
            let force = q.get("force").map(|v| v == "1").unwrap_or(false);
            let blocks = collect::collect_all(&st, force);
            send_text(
                req,
                200,
                &json!({ "at": now_ms(), "blocks": blocks }).to_string(),
                "application/json",
            );
            return;
        }

        "/api/summary" => {
            let period = q.get("period").map(|x| x.as_str()).unwrap_or("week");
            let offset = q.get("offset").and_then(|x| x.parse::<i32>().ok()).unwrap_or(0);
            let body = crate::archive::summary(&app.store.dir, period, offset);
            send_text(req, 200, &body.to_string(), "application/json");
            return;
        }

        "/api/history" => {
            let body = crate::archive::index(&app.store.dir);
            send_text(req, 200, &body.to_string(), "application/json");
            return;
        }

        "/api/day" => {
            let date = q.get("date").cloned().unwrap_or_default();
            match crate::archive::day(&app.store.dir, &date) {
                Some(v) => send_text(req, 200, &v.to_string(), "application/json"),
                None => send_text(req, 404, "no such day", "text/plain; charset=utf-8"),
            }
            return;
        }

        "/api/net" => {
            let a = net::preferred(app.port);
            send_text(req, 200, &a.to_string(), "application/json");
            return;
        }

        "/api/env" => {
            let ts = net::tailscale();
            let st = app.store.load();
            let body = json!({
                "ok": true,
                "port": app.port,
                "platform": std::env::consts::OS,
                "runtime": format!("rust {} · 单文件", env!("CARGO_PKG_VERSION")),
                "version": env!("CARGO_PKG_VERSION"),
                "engine": "tiny-skia（纯 CPU，无浏览器内核）",
                "shots": true,
                "screenshotEngine": "Rust 光栅 · 正常",
                "fonts": crate::fonts::describe(&app.fonts),
                "tailscale": ts,
                "ready": true,
                "notes": [],
                "stateFile": app.file().to_string_lossy(),
                "refresh": st.get("refresh").cloned().unwrap_or(json!(60)),
                "firstRun": app.store.first_run(),
                // 屏幕时间读不读得到、为什么读不到，一次说清
                "perm": perm_json(),
            });
            send_text(req, 200, &body.to_string(), "application/json");
            return;
        }

        // 屏幕时间的授权状态：控制台拿它决定显示「正常」还是「去开一次」
        "/api/perm" => {
            send_text(req, 200, &perm_json().to_string(), "application/json");
            return;
        }
        // 直接把「完全磁盘访问」的设置页开出来，并顺带在 Finder 里定位到应用本身，
        // 省掉「去系统设置里翻三层 + 自己找应用」这一段
        "/api/perm/open" => {
            if req.method == Method::Post {
                let app_path = bundle_path();
                let panes = [
                    "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
                    "x-apple.preference.security?Privacy_AllFiles",
                ];
                let mut opened = false;
                for pane in panes {
                    let st = std::process::Command::new("/usr/bin/open").arg(pane).status();
                    if matches!(st, Ok(s) if s.success()) {
                        opened = true;
                        break;
                    }
                }
                if let Some(a) = app_path {
                    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(&a).spawn();
                }
                send_text(
                    req,
                    200,
                    &json!({ "ok": opened }).to_string(),
                    "application/json",
                );
                return;
            }
            send_text(req, 405, "POST only", "text/plain; charset=utf-8");
            return;
        }

        "/api/device" => {
            let (w, h) = geometry(&q);
            let p = app.pull.lock().unwrap();
            let ago = if p.at > 0 { (now_ms() - p.at) / 1000 } else { -1 };
            let refresh = app.store.load().get("refresh").and_then(|x| x.as_f64()).unwrap_or(60.0);
            let (b, r) = rects(app, w, h);
            let t = app.touch.lock().unwrap();
            let body = json!({
                "ok": true,
                "online": ago >= 0 && (ago as f64) < (refresh * 3.0).max(180.0),
                "pull": { "at": p.at, "ago": ago, "ip": p.ip, "ua": p.ua, "w": p.w, "h": p.h, "n": p.n },
                "ever": { "pulled": p.at > 0 },
                "touch": {
                    "alive": t.alive_at > 0 && (now_ms() - t.alive_at) < 300_000,
                    "at": t.alive_at, "dev": t.dev, "sw": t.sw, "sh": t.sh, "range": t.range, "note": t.note,
                    "last": { "at": t.last_at, "x": t.last_x, "y": t.last_y, "hit": t.last_hit }
                },
                "rects": { "back": { "x": b.x, "y": b.y, "w": b.w, "h": b.h },
                           "reload": { "x": r.x, "y": r.y, "w": r.w, "h": r.h } },
                "screen": { "w": w, "h": h },
            });
            send_text(req, 200, &body.to_string(), "application/json");
            return;
        }

        "/api/detect" => {
            let body = json!({ "mounts": scan_mounts() });
            send_text(req, 200, &body.to_string(), "application/json");
            return;
        }

        "/api/install" => {
            let body = read_body(&req);
            let d: J = serde_json::from_str(&body).unwrap_or(json!({}));
            let mounts = scan_mounts();
            let target = d
                .get("mount")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    mounts
                        .first()
                        .and_then(|m| m.get("mount"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let mut r = install_to(app, &target);
            r["mounts"] = json!(mounts);
            send_text(req, 200, &r.to_string(), "application/json");
            return;
        }

        "/api/quit" => {
            // 没有 GUI 也就没有托盘菜单，用户得有个出口。
            // 只允许本机调用：局域网里别人不该能把你正在跑的服务关掉。
            if req.method != Method::Post {
                send_text(req, 405, "post only", "text/plain; charset=utf-8");
                return;
            }
            let local = req.remote_addr().map(|a| a.ip().is_loopback()).unwrap_or(false);
            if !local {
                send_text(req, 403, "只有本机能退出", "text/plain; charset=utf-8");
                return;
            }
            app.log("quit：用户从控制台退出");
            send_text(req, 200, "bye", "text/plain; charset=utf-8");
            // 稍等一下再退，让这个响应真的发出去 —— 否则浏览器看到的是连接被重置
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                std::process::exit(0);
            });
            return;
        }

        "/api/repaint" => {
            let (w, h) = geometry(&q);
            app.png.lock().unwrap().remove(&geom_key(w, h));
            send_text(req, 200, &json!({ "ok": true }).to_string(), "application/json");
            return;
        }

        _ => {}
    }

    send_text(req, 404, "not found", "text/plain; charset=utf-8");
}
