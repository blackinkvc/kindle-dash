// 极小的 HTTP/1.x 服务：只做这台设备真的会发出的请求。
//
// 为什么自己写：整个项目需要的 HTTP 面就是「accept → 读请求行 + 头 + 可选 body
// → 回一段带 Content-Length 的字节」。tiny_http 为这点事拉进来 8 个传递依赖，
// 而我们连 keep-alive、分块传输、HTTP/2 都不用：设备每次 wget 都是新连接。
//
// 明确不支持（也永远不会发来）的东西：chunked 请求体、Expect: 100-continue、
// 大文件上传、HTTP/2。遇到不认识的东西就回 400/关闭连接，不猜。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// body 上限：控制台的 state 只有几十 KB，超过这个数的请求一律不读。
pub const MAX_BODY: usize = 2 * 1024 * 1024;
/// 请求行 + 头部的上限，防止一直不给 \r\n\r\n 的连接吃满内存。
const MAX_HEAD: usize = 32 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Get,
    Post,
    Head,
    Other,
}

pub struct Request {
    pub method: Method,
    /// 原始请求目标，含 query（`/screen.png?w=1248&h=1648`）。
    pub target: String,
    pub body: Vec<u8>,
    pub peer: SocketAddr,
    headers: Vec<(String, String)>,
    stream: Option<TcpStream>,
}

impl Request {
    /// 取请求头（名字不区分大小写），没有就 None。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// 路径部分（去掉 query）。
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    pub fn remote_addr(&self) -> Option<SocketAddr> {
        Some(self.peer)
    }

    /// 回一段字节。HEAD 请求按 HTTP 要求回同样的头但不带 body。
    pub fn respond(mut self, code: u16, mime: &str, body: &[u8]) {
        let head_only = self.method == Method::Head;
        let mut out = Vec::with_capacity(256 + if head_only { 0 } else { body.len() });
        let _ = write!(
            out,
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            code,
            reason(code),
            mime,
            body.len()
        );
        if !head_only {
            out.extend_from_slice(body);
        }
        if let Some(mut s) = self.stream.take() {
            let _ = s.set_write_timeout(Some(Duration::from_secs(15)));
            let _ = s.write_all(&out);
            let _ = s.flush();
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

/// 监听 + 逐个 accept。监听失败（端口被占、地址不可用）原样把 io::Error 交出去，
/// 上层要靠它区分「自己已经在跑」和「真的起不来」。
pub struct Server {
    listener: TcpListener,
}

impl Server {
    pub fn http<A: ToSocketAddrs>(addr: A) -> std::io::Result<Server> {
        let listener = TcpListener::bind(addr)?;
        Ok(Server { listener })
    }

    /// 阻塞等下一个请求。连接层面的错误（对端断开、超时）返回 Err，调用方继续等。
    pub fn accept(&self) -> std::io::Result<Request> {
        let (stream, peer) = self.listener.accept()?;
        parse(stream, peer)
    }
}

fn parse(stream: TcpStream, peer: SocketAddr) -> std::io::Result<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    stream.set_nodelay(true).ok();

    let mut reader = BufReader::new(stream.try_clone()?);

    // ---- 请求行
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "空连接"));
    }
    let mut it = line.trim_end().split_whitespace();
    let method = match it.next().unwrap_or("") {
        "GET" => Method::Get,
        "POST" => Method::Post,
        "HEAD" => Method::Head,
        _ => Method::Other,
    };
    let target = it.next().unwrap_or("/").to_string();
    if target.len() > MAX_HEAD {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "请求目标过长"));
    }

    // ---- 头
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut used = 0usize;
    loop {
        let mut h = String::new();
        let n = reader.read_line(&mut h)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "头没读完"));
        }
        used += n;
        if used > MAX_HEAD {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "头部过大"));
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    // ---- body：只认 Content-Length。chunked 是浏览器上传才用的，这里没有上传接口。
    let mut body = Vec::new();
    let want = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    if want > MAX_BODY {
        let r = Request {
            method,
            target,
            body,
            peer,
            headers,
            stream: Some(stream),
        };
        r.respond(413, "text/plain; charset=utf-8", b"body too large");
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "body 过大"));
    }
    if want > 0 {
        body.resize(want, 0);
        reader.read_exact(&mut body)?;
    }

    Ok(Request {
        method,
        target,
        body,
        peer,
        headers,
        stream: Some(stream),
    })
}

/// 百分号解码（query 用）。`+` 当空格，因为传统表单就这么编码。
/// 坏转义（`%zz`、结尾半个 `%4`）原样保留，不报错 —— 这一层不该因为一个
/// 手写的 URL 把整个请求拒掉。
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match (hex(b[i + 1]), hex(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 3;
                }
                _ => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}
