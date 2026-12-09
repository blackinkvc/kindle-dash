// 地址发现：本机局域网 IPv4 + Tailscale。
//
// 不用第三方网卡枚举库：走系统命令解析，macOS 的 ifconfig 输出格式十几年没变过，
// Windows 的 ipconfig 也一样。省一个依赖，也避免在权限受限时静默拿到空列表。

use serde_json::{json, Value as J};
use std::process::Command;

pub struct Addr {
    pub iface: String,
    pub ip: String,
}

fn is_ts(ip: &str) -> bool {
    // Tailscale 用 CGNAT 段 100.64.0.0/10
    if let Some(rest) = ip.strip_prefix("100.") {
        if let Some(second) = rest.split('.').next() {
            if let Ok(n) = second.parse::<u32>() {
                return (64..=127).contains(&n);
            }
        }
    }
    false
}

pub fn lan_v4() -> Vec<Addr> {
    let mut out = Vec::new();
    #[cfg(unix)]
    {
        let text = match Command::new("ifconfig").output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(_) => return out,
        };
        let mut cur = String::new();
        for line in text.lines() {
            if !line.starts_with(char::is_whitespace) {
                if let Some(name) = line.split(':').next() {
                    cur = name.trim().to_string();
                }
                continue;
            }
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("inet ") {
                let ip = rest.split_whitespace().next().unwrap_or("");
                if is_usable(ip) {
                    out.push(Addr {
                        iface: cur.clone(),
                        ip: ip.to_string(),
                    });
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let text = match Command::new("ipconfig").output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(_) => return out,
        };
        for line in text.lines() {
            let t = line.trim();
            if t.contains("IPv4") {
                if let Some(ip) = t.split(':').last() {
                    let ip = ip.trim();
                    if is_usable(ip) {
                        out.push(Addr {
                            iface: "lan".into(),
                            ip: ip.to_string(),
                        });
                    }
                }
            }
        }
    }
    out
}

fn is_usable(ip: &str) -> bool {
    if ip.is_empty() || ip.starts_with("127.") || ip.starts_with("169.254.") {
        return false;
    }
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 || parts.iter().any(|p| p.parse::<u16>().is_err()) {
        return false;
    }
    !is_ts(ip)
}

fn ts_bins() -> Vec<String> {
    // 两个平台各写各的：Windows 的 push 需要 mut，而 macOS 用不到，
    // 用 cfg 分块比给一个「有时不用」的 mut 干净（也不会在另一个平台报 warning）
    #[cfg(windows)]
    {
        vec![
            "C:\\Program Files\\Tailscale\\tailscale.exe".to_string(),
            "C:\\Program Files (x86)\\Tailscale\\tailscale.exe".to_string(),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![
            "/usr/local/bin/tailscale".to_string(),
            "/opt/homebrew/bin/tailscale".to_string(),
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale".to_string(),
            "/usr/bin/tailscale".to_string(),
        ]
    }
}

pub fn tailscale() -> J {
    let bin = ts_bins().into_iter().find(|b| std::path::Path::new(b).exists());
    let bin = match bin {
        Some(b) => b,
        None => return json!({ "ok": false, "bin": null, "why": "未安装 Tailscale" }),
    };
    let out = match Command::new(&bin).args(["status", "--json"]).output() {
        Ok(o) => o,
        Err(_) => return json!({ "ok": false, "bin": bin, "why": "tailscale status 调用失败" }),
    };
    let txt = String::from_utf8_lossy(&out.stdout).to_string();
    let d: J = match serde_json::from_str(&txt) {
        Ok(v) => v,
        Err(_) => {
            return json!({ "ok": false, "bin": bin, "why": "Tailscale 未登录（没有状态输出）" })
        }
    };
    let state = d.get("BackendState").and_then(|x| x.as_str()).unwrap_or("");
    let ips: Vec<String> = d
        .get("Self")
        .and_then(|s| s.get("TailscaleIPs"))
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let v4 = ips
        .iter()
        .find(|a| a.split('.').count() == 4 && a.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .cloned()
        .unwrap_or_default();
    let host = d
        .get("Self")
        .and_then(|s| s.get("HostName").or_else(|| s.get("DNSName")))
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim_end_matches('.')
        .to_string();
    let peers = d
        .get("Peer")
        .and_then(|p| p.as_object())
        .map(|o| o.len())
        .unwrap_or(0);
    let ok = !v4.is_empty() && state == "Running";
    let why = if v4.is_empty() {
        "Tailscale 未登录或没拿到 100.x 地址"
    } else if state != "Running" {
        "Tailscale 状态异常"
    } else {
        ""
    };
    json!({ "ok": ok, "bin": bin, "ip": v4, "host": host, "state": state, "why": why, "peers": peers })
}

pub fn addresses(port: u16) -> J {
    let ts = tailscale();
    let lan: Vec<J> = lan_v4()
        .into_iter()
        .map(|a| {
            json!({
                "iface": a.iface,
                "ip": a.ip,
                "url": format!("http://{}:{}/", a.ip, port),
            })
        })
        .collect();
    let ts_ok = ts.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
    let ts_ip = ts.get("ip").and_then(|x| x.as_str()).unwrap_or("");
    let ts_block = if ts_ok {
        json!({
            "ip": ts_ip,
            "host": ts.get("host").cloned().unwrap_or(J::Null),
            "url": format!("http://{}:{}/", ts_ip, port),
            "peer": ts.get("bin").cloned().unwrap_or(J::Null),
        })
    } else {
        J::Null
    };
    json!({
        "port": port,
        "lan": lan,
        "tailscale": ts_block,
        "tailscaleState": ts,
    })
}

// 引导里默认替用户选一个：同网段最省事，其次才是 Tailscale。
pub fn preferred(port: u16) -> J {
    let a = addresses(port);
    let pick = match a.get("lan").and_then(|x| x.as_array()) {
        Some(l) if !l.is_empty() => l[0].clone(),
        _ => match a.get("tailscale") {
            Some(t) if !t.is_null() => json!({
                "ip": t.get("ip").cloned().unwrap_or(J::Null),
                "url": t.get("url").cloned().unwrap_or(J::Null),
                "iface": "tailscale",
            }),
            _ => J::Null,
        },
    };
    let mut out = a;
    out["preferred"] = pick;
    out
}
