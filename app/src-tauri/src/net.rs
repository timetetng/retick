//! 局域网联机：房主开服务 + 其他人把 API 转发过去。
//!
//! 房主模式下在 0.0.0.0 上监听一个随机端口，同时开一个 UDP 广播应答；
//! 加入方通过广播扫描找到房主，或手动填 IP。加入后所有 API 请求都转发到
//! 房主那台机器，本地库不动（本地只保留页面和缓存）。

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use axum::Router;

/// UDP 发现端口（固定，客户端广播到这个端口）
pub const DISCOVER_PORT: u16 = 47821;
const MAGIC: &str = "QGAME_DISCOVER";

/// 房主服务端口；0 表示没开
static LAN_PORT: AtomicU16 = AtomicU16::new(0);
/// 广播应答线程开关
static DISCOVER_RUN: AtomicBool = AtomicBool::new(false);
/// 加入方模式下的房主地址，形如 "192.168.1.5:47123"
static REMOTE: Mutex<Option<String>> = Mutex::new(None);
/// 加入方自己的身份。房里所有请求都用它，不依赖 token 换发，
/// 避免「换 token 期间旧请求 401 把新 token 清掉」这类竞态。
static REMOTE_USER: Mutex<Option<String>> = Mutex::new(None);

pub fn lan_port() -> u16 {
    LAN_PORT.load(Ordering::Relaxed)
}

pub fn remote_addr() -> Option<String> {
    REMOTE.lock().ok().and_then(|r| r.clone())
}

pub fn set_remote(addr: Option<String>) {
    if let Ok(mut r) = REMOTE.lock() {
        *r = addr;
    }
}

pub fn remote_user() -> Option<String> {
    REMOTE_USER.lock().ok().and_then(|r| r.clone())
}

pub fn set_remote_user(u: Option<String>) {
    if let Ok(mut r) = REMOTE_USER.lock() {
        *r = u;
    }
}

/// 起房主服务：axum 监听 0.0.0.0:0，再起 UDP 广播应答
pub fn start_server(router: Router, title: String) -> std::io::Result<u16> {
    if lan_port() != 0 {
        return Ok(lan_port());
    }
    let listener = TcpListener::bind("0.0.0.0:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();

    std::thread::spawn(move || {
        // 多线程：联机时多个加入方并发请求，单线程 runtime 会互相排队
        let rt = match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(_) => return,
        };
        rt.block_on(async move {
            let tl = match tokio::net::TcpListener::from_std(listener) {
                Ok(tl) => tl,
                Err(_) => return,
            };
            let _ = axum::serve(tl, router).await;
        });
    });

    LAN_PORT.store(port, Ordering::Relaxed);
    start_discover(port, title);
    Ok(port)
}

pub fn stop_server() {
    // axum::serve 没留关闭句柄，这里只是停止对外宣告；实际端口随下次启动变化
    DISCOVER_RUN.store(false, Ordering::Relaxed);
    LAN_PORT.store(0, Ordering::Relaxed);
}

fn start_discover(port: u16, title: String) {
    DISCOVER_RUN.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let Ok(sock) = UdpSocket::bind(("0.0.0.0", DISCOVER_PORT)) else {
            return;
        };
        sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
        let mut buf = [0u8; 256];
        while DISCOVER_RUN.load(Ordering::Relaxed) {
            let Ok((n, from)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let msg = String::from_utf8_lossy(&buf[..n]);
            if msg.trim() == MAGIC {
                let reply = format!("QGAME_SERVER\t{port}\t{title}");
                let _ = sock.send_to(reply.as_bytes(), from);
            }
        }
    });
}

/// 广播找房主，返回 (ip, port, title)
pub fn discover(timeout_ms: u64) -> Vec<(String, u16, String)> {
    let mut out = Vec::new();
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return out;
    };
    sock.set_broadcast(true).ok();
    sock.set_read_timeout(Some(Duration::from_millis(300))).ok();
    // 全局广播在部分路由器/AP 隔离下会被丢掉，再往本网段的定向广播发一份
    let mut targets: Vec<String> = vec!["255.255.255.255".into()];
    if let Ok(v4) = local_ip_address::local_ip() {
        if let std::net::IpAddr::V4(v4) = v4 {
            let o = v4.octets();
            targets.push(format!("{}.{}.{}.255", o[0], o[1], o[2]));
        }
    }
    // 广播本身可能丢包（热点/路由器不稳定），多轮发几次，每轮发两个目标
    for _ in 0..3 {
        for t in &targets {
            let _ = sock.send_to(MAGIC.as_bytes(), (t.as_str(), DISCOVER_PORT));
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    let mut buf = [0u8; 512];
    while std::time::Instant::now() < deadline {
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let msg = String::from_utf8_lossy(&buf[..n]).to_string();
        let mut it = msg.split('\t');
        if it.next() != Some("QGAME_SERVER") {
            continue;
        }
        let port = it.next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(0);
        let title = it.next().unwrap_or("").to_string();
        if port == 0 {
            continue;
        }
        let item = (from.ip().to_string(), port, title);
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// 本机在局域网里的 IPv4。
///
/// 不能用 local_ip_address::local_ip()：它只是取任意一张网表里的第一张网卡，
/// 手机上可能拿到 docker/veth（172.28.x.x）、rmnet、tun 这类地址，
/// 开热点给别人时显示出来的根本不是 WiFi/热点网段的地址。
/// 改成「UDP 连一次公网地址，看内核选了哪张网卡」（不会真的发包），
/// 拿到的就是默认路由那张；再回退到枚举网卡里的热点/无线地址。
pub fn local_ip() -> String {
    use std::net::UdpSocket as Us;
    if let Ok(s) = Us::bind("0.0.0.0:0") {
        if s.connect(("223.5.5.5", 80)).is_ok() {
            if let Ok(a) = s.local_addr() {
                let ip = a.ip();
                if !ip.is_loopback() && !ip.is_unspecified() {
                    return ip.to_string();
                }
            }
        }
    }
    // 回退：枚举网卡。droidspaces / docker 的 veth 会报 172.28.x.x 这种
    // NAT 地址，朋友那边看到的根本不是热点网段，所以这些接口必须排除掉。
    // 有些机型热点接口叫 wlan1、ap0、swlan0、softap0，都按前缀/包含判断。
    let bad = |name: &str| {
        name.starts_with("docker")
            || name.starts_with("veth")
            || name.starts_with("br-")
            || name.starts_with("virbr")
            || name.starts_with("tun")
            || name.starts_with("rmnet")
            || name == "lo"
    };
    let hotspot = |name: &str| {
        name.starts_with("wlan") || name.starts_with("ap") || name.contains("softap") || name.starts_with("swlan")
    };
    if let Ok(list) = local_ip_address::list_afinet_netifas() {
        for (name, ip) in &list {
            if let std::net::IpAddr::V4(v4) = ip {
                if hotspot(name) && !v4.is_loopback() {
                    return v4.to_string();
                }
            }
        }
        for (name, ip) in &list {
            if let std::net::IpAddr::V4(v4) = ip {
                let o = v4.octets();
                let private = o[0] == 10
                    || (o[0] == 172 && (16..32).contains(&o[1]))
                    || (o[0] == 192 && o[1] == 168);
                if private && !v4.is_loopback() && !bad(name) {
                    return v4.to_string();
                }
            }
        }
    }
    "127.0.0.1".into()
}

/// 到房主的持久连接池。
///
/// 加入方每次操作会并发发出好几个 API 调用，每个都新建 TCP 要握手两次
/// （建连 + 断开），WiFi 上叠加起来就是肉眼可见的延迟。这里按地址复用连接。
static POOL: Mutex<Vec<(String, TcpStream)>> = Mutex::new(Vec::new());

fn take_conn(addr: &str) -> std::io::Result<TcpStream> {
    {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = pool.iter().position(|(a, _)| a == addr) {
            let (_, s) = pool.swap_remove(i);
            // 对端可能已经关了（久未使用/服务重启）。
            // 注意 peek 是阻塞的：连接空闲时它会一直等到 read_timeout（30 秒）
            // 才返回，之前联机每次请求都因此卡半分钟。
            // 这里临时把超时调到 2ms：超时说明「没数据可读、连接还活着」，
            // 读到 0 字节才是对方关了。
            if s.set_read_timeout(Some(std::time::Duration::from_millis(2))).is_ok() {
                let alive = match s.peek(&mut [0u8; 1]) {
                    Ok(0) => false,
                    Ok(_) => true,
                    Err(e) => e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut,
                };
                let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(30)));
                if alive {
                    return Ok(s);
                }
            }
        }
    }
    let s = TcpStream::connect(addr)?;
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    s.set_nodelay(true).ok();
    Ok(s)
}

fn put_conn(addr: &str, s: TcpStream) {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    // 每台房主最多留 8 条空闲连接
    if pool.iter().filter(|(a, _)| a == addr).count() < 8 {
        pool.push((addr.to_string(), s));
    }
}

/// 读一条完整响应：头部 + Content-Length 指定长度的正文
fn read_response(s: &mut TcpStream) -> std::io::Result<(u16, bool, bool, Vec<u8>)> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(p) = find_sub(&buf, b"\r\n\r\n") {
            break p;
        }
        let n = s.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::Error::other("连接被关闭"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 8 * 1024 * 1024 {
            return Err(std::io::Error::other("响应头过大"));
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let lower = head.to_ascii_lowercase();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    let chunked = lower.contains("transfer-encoding: chunked");
    // keep-alive：HTTP/1.1 默认保持；显式 close 则不复用
    let keep = !lower.contains("connection: close");

    let rest = &buf[head_end + 4..];
    if chunked {
        let mut body: Vec<u8> = rest.to_vec();
        // 一直读到 0 长度块
        loop {
            if let Some((data, consumed, done)) = try_parse_chunked(&body) {
                if done {
                    return Ok((status, chunked, false, data));
                }
                // 尚未读到结尾，继续收
                let _ = consumed;
            }
            let n = s.read(&mut chunk)?;
            if n == 0 {
                return Err(std::io::Error::other("chunked 响应被截断"));
            }
            body.extend_from_slice(&chunk[..n]);
        }
    }
    let len = lower
        .lines()
        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().to_string()))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body: Vec<u8> = rest.to_vec();
    while body.len() < len {
        let n = s.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Ok((status, chunked, keep, body))
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// 解析 chunked：返回 (正文, 已消费字节, 是否结束)
fn try_parse_chunked(buf: &[u8]) -> Option<(Vec<u8>, usize, bool)> {
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let line_end = find_sub(&buf[i..], b"\r\n")? + i;
        let size_str = std::str::from_utf8(&buf[i..line_end]).ok()?.trim();
        let size = usize::from_str_radix(size_str, 16).ok()?;
        if size == 0 {
            return Some((out, line_end + 2, true));
        }
        let start = line_end + 2;
        if buf.len() < start + size + 2 {
            return None;
        }
        out.extend_from_slice(&buf[start..start + size]);
        i = start + size + 2;
    }
}

/// 极简 HTTP/1.1 请求：只用于访问局域网内的房主。
/// 返回 (status, body)。
pub fn http_request(
    addr: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> std::io::Result<(u16, String)> {
    http_request_h(addr, method, path, body, token, None)
}

/// 带局域网身份头的请求。lan_hex 是用户名 UTF-8 的 hex。
pub fn http_request_h(
    addr: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
    lan_hex: Option<&str>,
) -> std::io::Result<(u16, String)> {
    let body_bytes = body.map(|b| b.as_bytes()).unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: keep-alive\r\n"
    );
    if let Some(h) = lan_hex.filter(|h| !h.is_empty()) {
        req.push_str(&format!("x-qg-lan: {h}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    req.push_str("\r\n");

    // 失败重试一次：池里的连接可能已被对端关掉
    let mut last_err = None;
    for _ in 0..2 {
        let mut s = match take_conn(addr) {
            Ok(s) => s,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        let sent = s
            .write_all(req.as_bytes())
            .and_then(|_| {
                if body_bytes.is_empty() {
                    Ok(())
                } else {
                    s.write_all(body_bytes)
                }
            })
            .and_then(|_| s.flush());
        if let Err(e) = sent {
            last_err = Some(e);
            continue;
        }
        match read_response(&mut s) {
            Ok((status, _chunked, keep, bytes)) => {
                if keep {
                    put_conn(addr, s);
                }
                return Ok((status, String::from_utf8_lossy(&bytes).to_string()));
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("请求失败")))
}

