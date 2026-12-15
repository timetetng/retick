//! 图表数据：日K / 周K / 分时 / 近5日分时 / 快照。
//!
//! - 股票：日K、周K 用 bars_daily（真实前复权日线）；分时用 bars_5m
//! - 指数：日K、周K 用 bars_daily；分时无真实数据，按成分股等权合成

use crate::config;
use crate::db;
use crate::matcher::round2;
use crate::market;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct KBar {
    pub date: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tick {
    pub ts: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blank: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

fn conn(cfg: &config::Config) -> anyhow::Result<Connection> {
    Ok(db::open(&cfg.db_path)?)
}

pub fn is_index(cfg: &config::Config, code: &str) -> bool {
    market::symbol_of(&cfg.db_path, code)
        .ok()
        .flatten()
        .and_then(|s| s.r#type)
        .as_deref()
        == Some("index")
}

const SH_PREFIX: &[&str] = &["6"];
const SZ_PREFIX: &[&str] = &["0", "3"];

fn constituents(cfg: &config::Config, index_code: &str) -> Vec<String> {
    let stocks: Vec<String> = market::symbols(&cfg.db_path)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.r#type.as_deref() == Some("stock"))
        .map(|s| s.code)
        .collect();
    let prefix = if index_code.starts_with("39") { SZ_PREFIX } else { SH_PREFIX };
    stocks.into_iter().filter(|c| prefix.iter().any(|p| c.starts_with(p))).collect()
}

pub fn prev_date(conn: &Connection, date: &str) -> Option<String> {
    conn.query_row(
        "SELECT date FROM calendar WHERE date<? ORDER BY date DESC LIMIT 1",
        params![date],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn prev_close_map(conn: &Connection, codes: &[String], date: &str) -> std::collections::HashMap<String, f64> {
    let mut out = std::collections::HashMap::new();
    let Some(prev) = prev_date(conn, date) else { return out };
    let last: Option<String> = conn
        .query_row(
            "SELECT MAX(ts) FROM bars_5m WHERE ts>=? AND ts<=?",
            params![format!("{prev} 00:00:00"), format!("{prev} 23:59:59")],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let Some(last) = last else { return out };
    if codes.is_empty() {
        return out;
    }
    let marks = vec!["?"; codes.len()].join(",");
    let sql = format!("SELECT code, close FROM bars_5m WHERE ts=? AND code IN ({marks})");
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(_) => return out,
    };
    let mut args: Vec<rusqlite::types::Value> = vec![last.into()];
    for c in codes {
        args.push(c.clone().into());
    }
    if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(args), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    }) {
        for row in rows.flatten() {
            out.insert(row.0, row.1);
        }
    }
    out
}

/// 日K：整只有 5m 就全用 5m 聚合，否则回退 bars_daily。
pub fn day_bars(cfg: &config::Config, code: &str, end_date: &str, count: i64) -> anyhow::Result<Vec<KBar>> {
    let c = conn(cfg)?;
    let has5m: Option<i64> = c
        .query_row(
            "SELECT 1 FROM bars_5m WHERE code=? AND substr(ts,1,10)<=? LIMIT 1",
            params![code, end_date],
            |r| r.get(0),
        )
        .optional()?;
    if has5m.is_some() {
        let mut stmt = c.prepare(
            "SELECT substr(ts,1,10) AS date, \
              (SELECT x.open FROM bars_5m x WHERE x.code=b.code AND substr(x.ts,1,10)=substr(b.ts,1,10) ORDER BY x.ts LIMIT 1), \
              MAX(b.high), MIN(b.low), \
              (SELECT x.close FROM bars_5m x WHERE x.code=b.code AND substr(x.ts,1,10)=substr(b.ts,1,10) ORDER BY x.ts DESC LIMIT 1), \
              SUM(b.volume), SUM(b.amount) \
              FROM bars_5m b WHERE b.code=? AND substr(b.ts,1,10)<=? \
              GROUP BY substr(b.ts,1,10) ORDER BY date DESC LIMIT ?",
        )?;
        let rows: Vec<KBar> = stmt
            .query_map(params![code, end_date, count], |r| {
                Ok(KBar {
                    date: r.get(0)?,
                    open: r.get(1)?,
                    high: r.get(2)?,
                    low: r.get(3)?,
                    close: r.get(4)?,
                    volume: r.get(5)?,
                    amount: r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if !rows.is_empty() {
            return Ok(rows.into_iter().rev().collect());
        }
    }
    let mut stmt = c.prepare(
        "SELECT date,open,high,low,close,volume,amount FROM bars_daily \
         WHERE code=? AND date<=? ORDER BY date DESC LIMIT ?",
    )?;
    let rows: Vec<KBar> = stmt
        .query_map(params![code, end_date, count], |r| {
            Ok(KBar {
                date: r.get(0)?,
                open: r.get(1)?,
                high: r.get(2)?,
                low: r.get(3)?,
                close: r.get(4)?,
                volume: r.get(5)?,
                amount: r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows.into_iter().rev().collect())
}

/// ISO 周键 (year, week)，周起始为周一
fn iso_week(d: chrono::NaiveDate) -> (i32, u32) {
    use chrono::Datelike;
    let iso = d.iso_week();
    (iso.year(), iso.week())
}

pub fn week_bars(cfg: &config::Config, code: &str, end_date: &str, count: i64) -> anyhow::Result<Vec<KBar>> {
    let daily = day_bars(cfg, code, end_date, count * 6)?;
    let mut out: Vec<KBar> = Vec::new();
    let mut cur_key: Option<(i32, u32)> = None;
    for b in daily {
        let Ok(d) = chrono::NaiveDate::parse_from_str(&b.date, "%Y-%m-%d") else {
            continue;
        };
        let key = iso_week(d);
        match cur_key {
            Some(k) if k == key => {
                if let Some(cur) = out.last_mut() {
                    cur.date = b.date;
                    cur.high = cur.high.max(b.high);
                    cur.low = cur.low.min(b.low);
                    cur.close = b.close;
                    cur.volume += b.volume;
                    cur.amount += b.amount;
                }
            }
            _ => {
                out.push(b.clone());
                cur_key = Some(key);
            }
        }
    }
    let n = out.len();
    let skip = n.saturating_sub(count as usize);
    Ok(out.into_iter().skip(skip).collect())
}

fn stock_intraday(conn: &Connection, code: &str, date: &str, cutoff: Option<&str>) -> rusqlite::Result<Vec<Tick>> {
    let mut sql = String::from(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m WHERE code=? AND ts LIKE ? || '%'",
    );
    if cutoff.is_some() {
        sql.push_str(" AND ts<=?");
    }
    sql.push_str(" ORDER BY ts");
    let mut stmt = conn.prepare(&sql)?;
    let r_tick = |r: &rusqlite::Row| -> rusqlite::Result<Tick> {
        Ok(Tick {
            ts: r.get(0)?,
            open: r.get(1)?,
            high: r.get(2)?,
            low: r.get(3)?,
            close: r.get(4)?,
            volume: r.get(5)?,
            amount: r.get(6)?,
            pct: None,
            blank: None,
            date: None,
        })
    };
    let rows: Vec<Tick> = match cutoff {
        Some(cut) => stmt.query_map(params![code, date, cut], r_tick)?,
        None => stmt.query_map(params![code, date], r_tick)?,
    }
    .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn index_intraday(cfg: &config::Config, conn: &Connection, code: &str, date: &str, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    let codes = constituents(cfg, code);
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let prev = prev_close_map(conn, &codes, date);
    let marks = vec!["?"; codes.len()].join(",");
    let end = cutoff.map(|c| c.to_string()).unwrap_or_else(|| format!("{date} 23:59:59"));
    let sql = format!(
        "SELECT ts, code, close, amount FROM bars_5m WHERE ts>=? AND ts<=? AND code IN ({marks}) ORDER BY ts"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut args: Vec<rusqlite::types::Value> =
        vec![format!("{date} 00:00:00").into(), end.into()];
    for c in &codes {
        args.push(c.clone().into());
    }
    let rows: Vec<(String, String, f64, Option<f64>)> = stmt
        .query_map(rusqlite::params_from_iter(args), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    use std::collections::BTreeMap;
    let mut buckets: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for (ts, c, close, amount) in rows {
        if let Some(&pc) = prev.get(&c) {
            if pc > 0.0 {
                buckets.entry(ts).or_default().push((close / pc - 1.0, amount.unwrap_or(0.0)));
            }
        }
    }
    let mut out = Vec::new();
    for (ts, vals) in buckets {
        let pct_avg = vals.iter().map(|v| v.0).sum::<f64>() / vals.len() as f64;
        let amount = vals.iter().map(|v| v.1).sum::<f64>();
        out.push(Tick {
            ts,
            open: 0.0,
            high: 0.0,
            low: 0.0,
            close: round3((1.0 + pct_avg) * 1000.0),
            volume: 0.0,
            amount,
            pct: Some(round3(pct_avg * 100.0)),
            blank: None,
            date: None,
        });
    }
    Ok(out)
}

fn round3(x: f64) -> f64 {
    ((x * 1000.0 + 0.5).floor()) / 1000.0
}

pub fn intraday(cfg: &config::Config, conn: &Connection, code: &str, date: &str, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    if is_index(cfg, code) {
        return index_intraday(cfg, conn, code, date, cutoff);
    }
    let mut bars = stock_intraday(conn, code, date, cutoff)?;
    let prev = prev_close_map(conn, &[code.to_string()], date);
    if let Some(&pc) = prev.get(code) {
        for b in &mut bars {
            b.pct = Some(round3((b.close / pc - 1.0) * 100.0));
        }
    }
    Ok(bars)
}

/// 当日标准 48 个时间槽
pub fn slots(conn: &Connection, date: &str) -> Vec<String> {
    let rows: Vec<String> = conn
        .prepare("SELECT ts FROM calendar WHERE date=? ORDER BY ts")
        .and_then(|mut s| {
            s.query_map(params![date], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .unwrap_or_default();
    if !rows.is_empty() {
        return rows;
    }
    // 手工生成
    use chrono::{Duration, NaiveDateTime};
    let mut out = Vec::new();
    let fmt = "%Y-%m-%d %H:%M";
    if let (Ok(mut t), Ok(end)) = (
        NaiveDateTime::parse_from_str(&format!("{date} 09:35"), fmt),
        NaiveDateTime::parse_from_str(&format!("{date} 15:00"), fmt),
    ) {
        while t <= end {
            out.push(t.format("%Y-%m-%d %H:%M:%S").to_string());
            t += Duration::minutes(5);
            if t.format("%H").to_string() == "11" && t.format("%M").to_string() > "30".to_string() {
                t = t.date().and_hms_opt(13, 0, 0).unwrap();
            }
        }
    }
    out
}

/// 固定 48 槽，cutoff 之后 blank
pub fn intraday_padded(cfg: &config::Config, conn: &Connection, code: &str, date: &str, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    let real = intraday(cfg, conn, code, date, cutoff)?;
    let map: std::collections::HashMap<&str, &Tick> = real.iter().map(|t| (t.ts.as_str(), t)).collect();
    let mut out = Vec::new();
    for ts in slots(conn, date) {
        if let Some(b) = map.get(ts.as_str()) {
            if cutoff.map_or(true, |c| ts.as_str() <= c) {
                out.push((*b).clone());
            } else {
                out.push(blank_tick(ts));
            }
        } else {
            out.push(blank_tick(ts));
        }
    }
    Ok(out)
}

fn blank_tick(ts: String) -> Tick {
    Tick {
        ts,
        open: 0.0,
        high: 0.0,
        low: 0.0,
        close: 0.0,
        volume: 0.0,
        amount: 0.0,
        pct: None,
        blank: Some(true),
        date: None,
    }
}

/// 某日整天 48 根 5m，cutoff 后占位
pub fn day_ticks(_cfg: &config::Config, conn: &Connection, code: &str, date: &str, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    let mut stmt = conn.prepare(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m WHERE code=? AND ts LIKE ? || '%' ORDER BY ts",
    )?;
    let real: std::collections::HashMap<String, Tick> = stmt
        .query_map(params![code, date], |r| {
            Ok((
                r.get::<_, String>(0)?,
                Tick {
                    ts: r.get(0)?,
                    open: r.get(1)?,
                    high: r.get(2)?,
                    low: r.get(3)?,
                    close: r.get(4)?,
                    volume: r.get(5)?,
                    amount: r.get(6)?,
                    pct: None,
                    blank: None,
                    date: None,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for ts in slots(conn, date) {
        match real.get(&ts) {
            Some(b) if cutoff.map_or(true, |c| ts.as_str() <= c) => out.push(b.clone()),
            _ => out.push(blank_tick(ts)),
        }
    }
    Ok(out)
}

pub fn day_ticks_multi(cfg: &config::Config, conn: &Connection, code: &str, end_date: &str, days: i64, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    let dates: Vec<String> = conn
        .prepare("SELECT DISTINCT date FROM calendar WHERE date<=? ORDER BY date DESC LIMIT ?")?
        .query_map(params![end_date, days], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for d in dates.into_iter().rev() {
        let c = if d == end_date { cutoff } else { None };
        for mut b in day_ticks(cfg, conn, code, &d, c)? {
            b.date = Some(d.clone());
            out.push(b);
        }
    }
    Ok(out)
}

pub fn intraday_5day(cfg: &config::Config, conn: &Connection, code: &str, end_date: &str, days: i64, cutoff: Option<&str>) -> anyhow::Result<Vec<Tick>> {
    let dates: Vec<String> = conn
        .prepare("SELECT DISTINCT date FROM calendar WHERE date<=? ORDER BY date DESC LIMIT ?")?
        .query_map(params![end_date, days], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for d in dates.into_iter().rev() {
        let c = if Some(d.as_str()) == Some(end_date) { cutoff } else { None };
        for mut b in intraday(cfg, conn, code, &d, c)? {
            b.date = Some(d.clone());
            out.push(b);
        }
    }
    Ok(out)
}

/// 指数/板块当日涨跌
#[derive(Serialize)]
pub struct IndexQuote {
    pub code: String,
    pub name: String,
    pub kind: String,
    pub close: f64,
    pub pct: f64,
    pub date: Option<String>,
}

pub fn index_quotes(conn: &Connection, date: &str) -> anyhow::Result<Vec<IndexQuote>> {
    let mut stmt = conn.prepare(
        "SELECT s.code, s.name, \
          (SELECT close FROM bars_daily d WHERE d.code=s.code AND d.date<=? ORDER BY d.date DESC LIMIT 1), \
          (SELECT date FROM bars_daily d WHERE d.code=s.code AND d.date<=? ORDER BY d.date DESC LIMIT 1), \
          (SELECT close FROM bars_daily d WHERE d.code=s.code AND d.date<? ORDER BY d.date DESC LIMIT 1) \
          FROM symbols s WHERE s.type='index' ORDER BY s.code",
    )?;
    let rows: Vec<(String, Option<String>, Option<f64>, Option<String>, Option<f64>)> = stmt
        .query_map(params![date, date, date], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (code, name, close, d1, prev) in rows {
        let (Some(close), Some(prev)) = (close, prev) else { continue };
        if prev == 0.0 {
            continue;
        }
        let pct = (close / prev - 1.0) * 100.0;
        let tail = &code[3.min(code.len())..];
        let is_sector = code.starts_with("000")
            && tail.chars().all(|c| c.is_ascii_digit())
            && tail.parse::<i32>().map(|n| (32..=41).contains(&n)).unwrap_or(false);
        out.push(IndexQuote {
            code: code.clone(),
            name: name.unwrap_or_default(),
            kind: if is_sector { "sector".into() } else { "index".into() },
            close: round2(close),
            pct: round2(pct),
            date: d1,
        });
    }
    out.sort_by(|a, b| {
        (a.kind != "index", &a.code).cmp(&(b.kind != "index", &b.code))
    });
    Ok(out)
}

/// 实时快照
#[derive(Serialize, Default)]
pub struct Quote {
    pub code: String,
    pub ts: String,
    pub last: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<f64>,
    pub high: f64,
    pub low: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev_close: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chg_pct: Option<f64>,
    pub volume: f64,
    pub amount: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_ratio: Option<f64>,
}

fn bars_since_open(ts: &str) -> i64 {
    let hhmm = ts.get(11..16).unwrap_or("09:35");
    let (Ok(h), Ok(m)) = (hhmm[..2].parse::<i64>(), hhmm[3..5].parse::<i64>()) else {
        return 1;
    };
    let mut mins = (h * 60 + m) - (9 * 60 + 30);
    if h >= 13 {
        mins -= 90;
    }
    (mins / 5).max(1)
}

pub fn quote_snapshot(cfg: &config::Config, conn: &Connection, code: &str, cutoff: &str) -> anyhow::Result<Option<Quote>> {
    if is_index(cfg, code) {
        return index_quote(cfg, conn, code, cutoff);
    }
    let d = &cutoff[..cutoff.len().min(10)];
    let now_ts: Option<String> = conn
        .query_row(
            "SELECT MAX(ts) FROM bars_5m WHERE code=? AND ts<=?",
            params![code, cutoff],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(now_ts) = now_ts else { return Ok(None) };
    let row: Option<(f64, f64, f64, f64, f64, Option<f64>)> = conn
        .query_row(
            "SELECT open,high,low,close,volume,amount FROM bars_5m WHERE code=? AND ts=?",
            params![code, now_ts],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?;
    let Some((_, _, _, last, _, _)) = row else { return Ok(None) };
    let agg: (Option<f64>, Option<f64>, Option<f64>) = conn.query_row(
        "SELECT MAX(high), MIN(low), SUM(amount) FROM bars_5m WHERE code=? AND ts LIKE ? || '%' AND ts<=?",
        params![code, d, cutoff],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let first_open: Option<f64> = conn
        .query_row(
            "SELECT open FROM bars_5m WHERE code=? AND ts LIKE ? || '%' AND ts<=? ORDER BY ts LIMIT 1",
            params![code, d, cutoff],
            |r| r.get(0),
        )
        .optional()?;
    let vol: f64 = conn.query_row(
        "SELECT COALESCE(SUM(volume),0) FROM bars_5m WHERE code=? AND ts LIKE ? || '%' AND ts<=?",
        params![code, d, cutoff],
        |r| r.get(0),
    )?;
    // 量比 = 今日至今每分钟均量 / 过去 ~10 日均每分钟均量
    let bars_so_far = bars_since_open(&now_ts).max(1);
    let since: Option<String> = conn
        .query_row("SELECT DATE(?, '-10 day')", params![d], |r| r.get(0))
        .optional()?;
    let mut volume_ratio: Option<f64> = None;
    if let Some(since) = since {
        let v5: (Option<f64>, i64) = conn.query_row(
            "SELECT SUM(volume), COUNT(DISTINCT substr(ts,1,10)) FROM bars_5m \
             WHERE code=? AND ts<? AND ts>=?",
            params![code, format!("{d} 00:00:00"), since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if let (Some(sum), n) = (v5.0, v5.1) {
            if n > 0 {
                let avg_per_bar = sum / (n as f64 * 48.0);
                if avg_per_bar > 0.0 {
                    volume_ratio = Some(round2((vol / bars_so_far as f64) / avg_per_bar));
                }
            }
        }
    }
    let prev: Option<f64> = conn
        .query_row(
            "SELECT close FROM bars_5m WHERE code=? AND ts < ? ORDER BY ts DESC LIMIT 1",
            params![code, format!("{d} 00:00:00")],
            |r| r.get(0),
        )
        .optional()?
        .filter(|x: &f64| *x > 0.0);
    Ok(Some(Quote {
        code: code.into(),
        ts: now_ts,
        last: round3(last),
        open: first_open.map(round3),
        high: round3(agg.0.unwrap_or(0.0)),
        low: round3(agg.1.unwrap_or(0.0)),
        prev_close: prev.map(round3),
        chg: prev.map(|p| round3(last - p)),
        chg_pct: prev.map(|p| round2((last / p - 1.0) * 100.0)),
        volume: round2(vol),
        amount: round2(agg.2.unwrap_or(0.0)),
        volume_ratio,
    }))
}

fn index_quote(cfg: &config::Config, conn: &Connection, code: &str, cutoff: &str) -> anyhow::Result<Option<Quote>> {
    let d = &cutoff[..cutoff.len().min(10)];
    let prev_d = prev_date(conn, d);
    let mut prev_close: Option<f64> = None;
    if let Some(pd) = &prev_d {
        prev_close = conn
            .query_row(
                "SELECT close FROM bars_daily WHERE code=? AND date<=? ORDER BY date DESC LIMIT 1",
                params![code, pd],
                |r| r.get::<_, f64>(0),
            )
            .optional()?;
    }
    let synth = index_intraday(cfg, conn, code, d, Some(cutoff))?;
    let Some(pc) = prev_close else { return Ok(None) };
    if synth.is_empty() {
        return Ok(None);
    }
    let px: Vec<f64> = synth.iter().map(|b| pc * (1.0 + b.pct.unwrap_or(0.0) / 100.0)).collect();
    let last = *px.last().unwrap_or(&0.0);
    let amt: f64 = synth.iter().map(|b| b.amount).sum();
    Ok(Some(Quote {
        code: code.into(),
        ts: synth.last().map(|b| b.ts.clone()).unwrap_or_default(),
        last: round2(last),
        open: px.first().map(|x| round2(*x)),
        high: round2(px.iter().cloned().fold(f64::NEG_INFINITY, f64::max)),
        low: round2(px.iter().cloned().fold(f64::INFINITY, f64::min)),
        prev_close: Some(round2(pc)),
        chg: Some(round2(last - pc)),
        chg_pct: Some(round2((last / pc - 1.0) * 100.0)),
        volume: 0.0,
        amount: round2(amt),
        volume_ratio: None,
    }))
}

// (helper trait removed)
