// Kindle 看板 —— 单文件本地服务。
//
// 一个进程干三件事：接 HTTP、按内容排版、把一屏渲成 8-bit 灰度 PNG。
// 没有 Electron、没有 WebView、没有 Playwright、没有 ImageMagick：
// 光栅化用 tiny-skia，字形轮廓用 ttf-parser，编码用 png —— 全是纯 CPU 的 Rust。
// 所以安装包就是这一个二进制，双击即跑，装机不需要任何运行时。

mod collect;
mod fonts;
mod httpd;
mod layout;
mod net;
mod pngenc;
mod state;
mod sysinfo;
mod text;

use std::path::PathBuf;
use std::process::Command;

use tiny_http::Server;

fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("KINDLE_DASH_DATA") {
        return PathBuf::from(d);
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home).join("Library/Application Support/KindleDashboard/data")
    }
    #[cfg(windows)]
    {
        let app = std::env::var("APPDATA").unwrap_or_default();
        PathBuf::from(app).join("KindleDashboard").join("data")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home).join(".local/share/kindle-dash/data")
    }
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

fn main() {
    let mut port: u16 = 8787;
    let mut open = true;
    let mut dir: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--port" | "-p" => {
                if let Some(v) = args.get(i + 1) {
                    port = v.parse().unwrap_or(port);
                }
                i += 2;
            }
            "--no-open" => {
                open = false;
                i += 1;
            }
            "--data-dir" => {
                if let Some(v) = args.get(i + 1) {
                    dir = Some(PathBuf::from(v));
                }
                i += 2;
            }
            "--version" | "-v" => {
                println!("Kindle 看板 {} (rust)", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!(
                    "Kindle 看板 {}\n\n  --port <n>       端口（默认 8787）\n  --no-open        不自动打开浏览器\n  --data-dir <路径>  指定数据目录\n",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            _ => i += 1,
        }
    }

    let data = dir.unwrap_or_else(data_dir);
    let store = state::Store::new(data.clone());

    let fset = match fonts::load() {
        Some(f) => f,
        None => {
            eprintln!("找不到可用的中文字体，无法出图。");
            eprintln!("macOS 应自带 PingFang/STHeiti；如果都缺，请安装任一中文字体后重试。");
            std::process::exit(2);
        }
    };

    let server = match Server::http(("0.0.0.0", port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("端口 {} 起不来：{}", port, e);
            eprintln!("可能有另一个看板进程在跑；用 --port 换一个端口。");
            std::process::exit(3);
        }
    };

    let app = httpd::App::new(store, fset, port);
    app.log(&format!(
        "启动：端口 {} · 字体 {} · 数据 {}",
        port,
        fonts::describe(&app.fonts),
        data.to_string_lossy()
    ));

    let url = format!("http://127.0.0.1:{}/console", port);
    println!("Kindle 看板已启动");
    println!("  控制台   {}", url);
    println!("  数据目录 {}", data.to_string_lossy());
    for a in net::lan_v4() {
        println!("  设备地址 http://{}:{}/  ({})", a.ip, port, a.iface);
    }

    if open {
        open_browser(&url);
    }

    httpd::serve(app, server);
}
