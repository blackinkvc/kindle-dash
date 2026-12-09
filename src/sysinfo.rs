// 本机状态采集。
//
// 所有取数都走系统命令而不是引 sysinfo 之类的库：那个库会把「这台机器撑不撑得住」
// 这件小事变成几十个平台后端和几百 KB 的二进制。看板只需要六个数字。

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// 有超时的执行。std 的 Command::output() 没有超时，遇到卡住的子进程会拖住整屏 ——
// 所以自己轮询 try_wait。
pub fn run(prog: &str, args: &[&str], ms: u64) -> (String, bool) {
    let mut child = match Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return (String::new(), false),
    };

    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (String::new(), false);
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(_) => break,
        }
    }

    match child.wait_with_output() {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).to_string(), o.status.success()),
        Err(_) => (String::new(), false),
    }
}

#[cfg(target_os = "macos")]
pub fn sh(cmd: &str, ms: u64) -> (String, bool) {
    run("/bin/sh", &["-c", cmd], ms)
}

#[cfg(windows)]
pub fn sh(cmd: &str, ms: u64) -> (String, bool) {
    run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", cmd],
        ms,
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn sh(cmd: &str, ms: u64) -> (String, bool) {
    run("/bin/sh", &["-c", cmd], ms)
}

#[cfg(target_os = "macos")]
fn num_after(text: &str, key: &str) -> Option<f64> {
    let i = text.find(key)?;
    let rest = &text[i + key.len()..];
    let digits: String = rest
        .chars()
        .skip_while(|c| !c.is_ascii_digit() && *c != '-')
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits.parse::<f64>().ok()
}

fn gb(bytes: f64) -> i64 {
    (bytes / 1_073_741_824.0).round() as i64
}

pub fn battery() -> String {
    #[cfg(target_os = "macos")]
    {
        let (out, _) = sh("pmset -g batt", 4000);
        let pct = num_after(&out, "InternalBattery")
            .or_else(|| {
                // 形如 "-InternalBattery-0 (id=...)  85%; discharging;"
                out.split(';').next().and_then(|s| {
                    s.rsplit(|c: char| !c.is_ascii_digit())
                        .find(|x| !x.is_empty())
                        .and_then(|x| x.parse::<f64>().ok())
                })
            })
            .map(|v| v as i64);
        let ac = out.contains("AC Power");
        return match pct {
            Some(p) => format!("{}%{}", p, if ac { " · 充电" } else { "" }),
            None => {
                if ac {
                    "外接电源".into()
                } else {
                    "—".into()
                }
            }
        };
    }
    #[cfg(windows)]
    {
        let (out, _) = sh(
            "$b=Get-CimInstance Win32_Battery; \"$($b.EstimatedChargeRemaining)|$($b.BatteryStatus)\"",
            6000,
        );
        let mut it = out.trim().split('|');
        let pct = it.next().unwrap_or("").trim();
        let st = it.next().unwrap_or("").trim();
        let ac = st == "2";
        if !pct.is_empty() && pct != "0" {
            return format!("{}%{}", pct, if ac { " · 充电" } else { "" });
        }
        return if ac { "外接电源".into() } else { "—".into() };
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "—".into()
    }
}

pub fn disk() -> String {
    #[cfg(unix)]
    {
        let (out, ok) = sh("df -k /", 4000);
        if ok {
            if let Some(line) = out.lines().nth(1) {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() > 3 {
                    if let Ok(avail_kb) = f[3].parse::<f64>() {
                        return format!("剩 {} GB", gb(avail_kb * 1024.0));
                    }
                }
            }
        }
        "—".into()
    }
    #[cfg(windows)]
    {
        let (out, _) = sh(
            "$d=Get-PSDrive C; [math]::Round($d.Free/1GB)",
            6000,
        );
        let t = out.trim();
        if t.is_empty() {
            "—".into()
        } else {
            format!("剩 {} GB", t)
        }
    }
}

pub fn mem() -> String {
    #[cfg(target_os = "macos")]
    {
        let (vm, _) = sh("vm_stat", 4000);
        let mut page = 16384f64;
        if let Some(i) = vm.find("page size of ") {
            let rest: String = vm[i + 13..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = rest.parse::<f64>() {
                page = v;
            }
        }
        let get = |k: &str| -> f64 {
            vm.lines()
                .find(|l| l.trim_start().starts_with(k))
                .and_then(|l| {
                    l.split(':')
                        .nth(1)
                        .map(|x| x.trim().trim_end_matches('.').to_string())
                })
                .and_then(|x| x.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        // macOS 的「空闲」几乎永远是 0（缓存占满），必须把 inactive 算进来
        let free_b = (get("Pages free") + get("Pages inactive")) * page;
        let (total, _) = sh("sysctl -n hw.memsize", 3000);
        let total_b = total.trim().parse::<f64>().unwrap_or(0.0);
        if total_b > 0.0 {
            return format!("剩 {} / {} GB", gb(free_b), gb(total_b));
        }
        "—".into()
    }
    #[cfg(windows)]
    {
        let (out, _) = sh(
            "$o=Get-CimInstance Win32_OperatingSystem; \"$($o.FreePhysicalMemory)|$($o.TotalVisibleMemorySize)\"",
            6000,
        );
        let mut it = out.trim().split('|');
        let free = it.next().and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
        let total = it.next().and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
        if total > 0.0 {
            return format!("剩 {} / {} GB", gb(free * 1024.0), gb(total * 1024.0));
        }
        "—".into()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "—".into()
    }
}

pub fn load() -> String {
    #[cfg(target_os = "macos")]
    {
        let (out, _) = sh("sysctl -n vm.loadavg", 3000);
        if let Some(v) = num_after(&out, "{") {
            return format!("{:.2}", v);
        }
        "—".into()
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Windows 没有 loadavg 这个概念，别硬编一个假的数字
        "—".into()
    }
}

fn human(sec: f64) -> String {
    let d = (sec / 86400.0).floor();
    let h = ((sec % 86400.0) / 3600.0).floor();
    let m = ((sec % 3600.0) / 60.0).floor();
    if d > 0.0 {
        format!("{} 天 {} 小时", d as i64, h as i64)
    } else if h > 0.0 {
        format!("{} 小时 {} 分", h as i64, m as i64)
    } else {
        format!("{} 分", m as i64)
    }
}

pub fn uptime() -> String {
    #[cfg(target_os = "macos")]
    {
        let (out, _) = sh("sysctl -n kern.boottime", 3000);
        if let Some(boot) = num_after(&out, "sec =") {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            return human((now - boot).max(0.0));
        }
        "—".into()
    }
    #[cfg(windows)]
    {
        let (out, _) = sh(
            "[int]((Get-Date)-(Get-CimInstance Win32_OperatingSystem).LastBootUpTime).TotalSeconds",
            6000,
        );
        if let Ok(s) = out.trim().parse::<f64>() {
            return human(s);
        }
        "—".into()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(txt) = std::fs::read_to_string("/proc/uptime") {
            if let Some(v) = txt.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()) {
                return human(v);
            }
        }
        "—".into()
    }
}
