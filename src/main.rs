// Kindle 看板 —— 单文件本地服务。
//
// 一个进程干三件事：接 HTTP、按内容排版、把一屏渲成 8-bit 灰度 PNG。
// 没有 Electron、没有 WebView、没有 Playwright、没有 ImageMagick：
// 光栅化用 tiny-skia，字形轮廓用 ttf-parser，编码用 png —— 全是纯 CPU 的 Rust。
// HTTP 这一层是自己写的（src/http.rs）：只要 accept / 读头 / 回字节。
// 所以安装包就是这一个二进制，双击即跑，装机不需要任何运行时。

mod aiuse;
mod archive;
mod collect;
mod fonts;
mod http;
mod httpd;
mod layout;
mod net;
mod pngenc;
mod screen;
mod state;
mod sysinfo;
mod text;

use std::path::PathBuf;
use std::process::Command;

use crate::http::Server;

fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("KINDLE_DASH_DATA") {
        return PathBuf::from(d);
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home).join("Library/Application Support/kindle-dash/data")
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

/// 端口上是不是已经有一个「看板」在应答。
fn already_running(port: u16) -> bool {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let Ok(mut s) = TcpStream::connect_timeout(
        &format!("127.0.0.1:{}", port).parse().unwrap_or_else(|_| "127.0.0.1:1".parse().unwrap()),
        std::time::Duration::from_millis(400),
    ) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(800)));
    let req = format!("GET /health HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 256];
    match s.read(&mut buf) {
        Ok(n) if n > 0 => String::from_utf8_lossy(&buf[..n]).contains("200"),
        _ => false,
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
    let mut host = String::from("0.0.0.0");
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
            "--host" => {
                if let Some(v) = args.get(i + 1) {
                    host = v.clone();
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
                    "Kindle 看板 {}\n\n  --port <n>       端口（默认 8787）\n  --host <ip>      监听地址（默认 0.0.0.0，Kindle 要连就得是它）\n  --no-open        不自动打开浏览器\n  --data-dir <路径>  指定数据目录\n",
                    env!("CARGO_PKG_VERSION")
                );
                return;
            }
            _ => i += 1,
        }
    }

    let data = dir.unwrap_or_else(data_dir);
    let store = state::Store::new(data.clone());
    archive::init(&data);

    let fset = match fonts::load() {
        Some(f) => f,
        None => {
            eprintln!("找不到可用的中文字体，无法出图。");
            eprintln!("macOS 应自带 PingFang/STHeiti；如果都缺，请安装任一中文字体后重试。");
            std::process::exit(2);
        }
    };

    let server = match Server::http((host.as_str(), port)) {
        Ok(s) => s,
        Err(e) => {
            // 端口被占，先看是不是「自己」已经在跑（开机自启的那份）。
            // 是的话就别报错退出，直接把控制台打开 —— 双击图标应该永远有反应，
            // 而不是弹一句「端口起不来」让用户去猜。
            if already_running(port) {
                println!("已经有一份在跑（端口 {}），直接打开控制台。", port);
                if open {
                    open_browser(&format!("http://127.0.0.1:{}/console", port));
                }
                return;
            }
            eprintln!("端口 {} 起不来：{}", port, e);
            eprintln!("可能有别的程序占着；用 --port 换一个端口。");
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
