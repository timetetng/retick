//! baostock 行情客户端：直连 TCP 明文协议，无第三方 SDK。
//!
//! 协议要点：
//! - TCP 明文 public-api.baostock.com:10030
//! - 字段分隔 \\x01，消息尾 `<![CDATA[]]>\\n`
//! - 头 21 字节 = 版本(00.9.40) + \\x01 + 类型(2位) + \\x01 + 体长(左补0到10位)
//! - 发送 = 头 + 体 + \\x01 + crc32(头+体 的 UTF-8) + \\n
//! - 登录类型 00 → 响应 01；K 线类型 95 → 响应 96（zlib 压缩，头第 3 段=解压后长度）
//! - 分页 2000 行/页，page 从 1 开始，返回 < 2000 即最后一页
//!
//! 重要约束：baostock 同一时间只允许一个会话，**必须单进程串行**，并发会互相踢。

use anyhow::{bail, Context, Result};
use flate2::read::ZlibDecoder;
use serde_json::Value;
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub const HOST: &str = "public-api.baostock.com";
pub const PORT: u16 = 10030;
const VER: &str = "00.9.40";
const S: char = '\u{1}';
const TAIL: &[u8] = b"<![CDATA[]]>\n";
const HEADER_LEN: usize = 21;
pub const PAGE_SIZE: usize = 2000;

/// 5 分钟线字段
pub const FIELDS_5M: &str = "date,time,open,high,low,close,volume,amount";
/// 日线字段
pub const FIELDS_DAILY: &str = "date,open,high,low,close,volume,amount";

/// 股票代码 -> baostock 代码：6/5 开头沪市，其它深市。
pub fn bscode(code: &str) -> String {
    let p = match code.chars().next() {
        Some('5') | Some('6') => "sh.",
        _ => "sz.",
    };
    format!("{p}{code}")
}

/// `20250417093500000` -> `2025-04-17 09:35:00`
pub fn fmt_ts(s: &str) -> String {
    if s.len() < 12 {
        return s.to_string();
    }
    format!("{}-{}-{} {}:{}:00", &s[0..4], &s[4..6], &s[6..8], &s[8..10], &s[10..12])
}

#[derive(Debug, Clone)]
pub struct KBar {
    pub date: String,
    pub time: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
}

impl KBar {
    /// 五分钟线的时间戳，入库用
    pub fn ts(&self) -> String {
        fmt_ts(&self.time)
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

pub struct Sock {
    r: BufReader<TcpStream>,
    w: TcpStream,
}

impl Sock {
    pub fn connect() -> Result<Self> {
        let s = TcpStream::connect((HOST, PORT)).context("连接 baostock 失败")?;
        s.set_read_timeout(Some(Duration::from_secs(120)))?;
        s.set_nodelay(true)?;
        let w = s.try_clone()?;
        Ok(Sock { r: BufReader::with_capacity(1 << 16, s), w })
    }

    fn read_msg(&mut self) -> Result<Vec<u8>> {
        let mut buf = Vec::with_capacity(1 << 16);
        let mut chunk = [0u8; 16384];
        loop {
            let n = self.r.read(&mut chunk).context("读响应失败")?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() >= TAIL.len() && &buf[buf.len() - TAIL.len()..] == TAIL {
                break;
            }
        }
        Ok(buf)
    }

    fn send(&mut self, msg_type: &str, body: &str) -> Result<(String, String)> {
        let header = format!("{VER}{S}{msg_type}{S}{:0>10}", body.len());
        let head_body = format!("{header}{body}");
        let crc = crc32(head_body.as_bytes());
        let payload = format!("{head_body}{S}{crc}\n");
        self.w.write_all(payload.as_bytes())?;
        self.w.flush()?;

        let buf = self.read_msg()?;
        if buf.is_empty() {
            bail!("服务端返回空（可能被限流/断线）");
        }
        let head = String::from_utf8_lossy(&buf[..HEADER_LEN.min(buf.len())]).to_string();
        let parts_h: Vec<&str> = head.split(S).collect();
        let head_type = parts_h.get(1).copied().unwrap_or("").to_string();
        if head_type == "96" {
            let inner_len: usize = parts_h
                .get(2)
                .and_then(|s| s.trim().parse().ok())
                .context("响应头缺少解压长度")?;
            let end = (HEADER_LEN + inner_len).min(buf.len());
            let mut d = ZlibDecoder::new(&buf[HEADER_LEN..end]);
            let mut out = String::new();
            d.read_to_string(&mut out)?;
            Ok((head_type, out))
        } else {
            Ok((head_type, String::from_utf8_lossy(&buf[HEADER_LEN..]).to_string()))
        }
    }

    pub fn login(&mut self) -> Result<()> {
        let (ty, body) = self.send("00", &format!("login{S}anonymous{S}123456{S}0"))?;
        let parts: Vec<&str> = body.split(S).collect();
        if ty != "01" || parts.first() != Some(&"0") {
            bail!("登录失败 type={ty}: {body}");
        }
        Ok(())
    }

    /// 拉一页原始字符串行（每行字段字符串），供 parse 成强类型。
    fn kpage_raw(
        &mut self,
        user: &str,
        page: u32,
        code: &str,
        start: &str,
        end: &str,
        freq: &str,
        adj: &str,
        fields: &str,
    ) -> Result<Vec<Vec<String>>> {
        let body = format!(
            "query_history_k_data_plus{S}{user}{S}{page}{S}{PAGE_SIZE}{S}{code}{S}{fields}{S}{start}{S}{end}{S}{freq}{S}{adj}"
        );
        let (_ty, resp) = self.send("95", &body)?;
        let parts: Vec<&str> = resp.split(S).collect();
        if parts.first() != Some(&"0") {
            // 错误响应不压缩、字段少，先按 错误码 + 说明 报
            let code = parts.first().unwrap_or(&"");
            let msg = parts
                .get(1)
                .unwrap_or(&"")
                .split("<![CDATA[")
                .next()
                .unwrap_or("")
                .trim();
            bail!("baostock 错误 {code}: {msg}");
        }
        if parts.len() < 7 {
            bail!("响应格式异常: {:?}", parts);
        }
        Ok(parse_records(parts[6]))
    }

    /// 拉全部页，返回原始字符串二维数组。
    pub fn query_k_raw(
        &mut self,
        code: &str,
        start: &str,
        end: &str,
        freq: &str,
        adj: &str,
        fields: &str,
    ) -> Result<Vec<Vec<String>>> {
        let code = bscode(code);
        let mut rows = Vec::new();
        let mut page = 1u32;
        loop {
            let batch = self.kpage_raw("anonymous", page, &code, start, end, freq, adj, fields)?;
            let n = batch.len();
            rows.extend(batch);
            if n < PAGE_SIZE {
                break;
            }
            page += 1;
            if page > 500 {
                bail!("分页超过 500 页，疑似死循环");
            }
        }
        Ok(rows)
    }

    /// 5 分钟线（默认复权 adjustflag=2）
    pub fn query_5m(&mut self, code: &str, start: &str, end: &str) -> Result<Vec<KBar>> {
        let raw = self.query_k_raw(code, start, end, "5", "2", FIELDS_5M)?;
        Ok(raw.iter().filter_map(|r| parse_bar(r, true)).collect())
    }

    /// 日线（默认不复权 adjustflag=3）
    pub fn query_daily(&mut self, code: &str, start: &str, end: &str) -> Result<Vec<KBar>> {
        let raw = self.query_k_raw(code, start, end, "d", "3", FIELDS_DAILY)?;
        Ok(raw.iter().filter_map(|r| parse_bar(r, false)).collect())
    }
}

fn f(s: Option<&String>) -> f64 {
    s.and_then(|x| x.parse().ok()).unwrap_or(0.0)
}

/// 5m 行：date,time,open,high,low,close,volume,amount
/// 日线行：date,open,high,low,close,volume,amount
fn parse_bar(r: &[String], intraday: bool) -> Option<KBar> {
    if intraday {
        if r.len() < 8 {
            return None;
        }
        Some(KBar {
            date: r[0].clone(),
            time: r[1].clone(),
            open: f(r.get(2)),
            high: f(r.get(3)),
            low: f(r.get(4)),
            close: f(r.get(5)),
            volume: f(r.get(6)),
            amount: f(r.get(7)),
        })
    } else {
        if r.len() < 7 {
            return None;
        }
        Some(KBar {
            date: r[0].clone(),
            time: r[0].clone(),
            open: f(r.get(1)),
            high: f(r.get(2)),
            low: f(r.get(3)),
            close: f(r.get(4)),
            volume: f(r.get(5)),
            amount: f(r.get(6)),
        })
    }
}

/// 解析 `{"record":[["a","b"],...]}`，返回字符串二维数组。
fn parse_records(js: &str) -> Vec<Vec<String>> {
    let Ok(v) = serde_json::from_str::<Value>(js) else {
        return Vec::new();
    };
    let Some(recs) = v.get("record").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    recs.iter()
        .map(|row| {
            row.as_array()
                .map(|cols| {
                    cols.iter()
                        .map(|c| match c {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bscode_map() {
        assert_eq!(bscode("600036"), "sh.600036");
        assert_eq!(bscode("510300"), "sh.510300");
        assert_eq!(bscode("000001"), "sz.000001");
        assert_eq!(bscode("300750"), "sz.300750");
    }

    #[test]
    fn fmt_ts_ok() {
        assert_eq!(fmt_ts("20250417093500000"), "2025-04-17 09:35:00");
        assert_eq!(fmt_ts("20261210150000000"), "2026-12-10 15:00:00");
    }

    #[test]
    fn parse_records_basic() {
        let js = r#"{"record":[["2025-04-17","20250417093500000","38.3"],["a","b","c"]]}"#;
        let r = parse_records(js);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0][0], "2025-04-17");
        assert_eq!(r[1][2], "c");
    }
}
