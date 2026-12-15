//! 行情只读访问。
//! 全部读游戏库：bars_5m / calendar / bars_daily / symbols。

use crate::db;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug, Clone, serde::Serialize)]
pub struct Symbol {
    pub code: String,
    pub name: Option<String>,
    pub board: Option<String>,
    pub r#type: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Bar {
    pub ts: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
}

fn conn(db_path: &str) -> rusqlite::Result<Connection> {
    db::open(db_path)
}

fn row_bar(r: &rusqlite::Row) -> rusqlite::Result<Bar> {
    Ok(Bar {
        ts: r.get(0)?,
        open: r.get(1)?,
        high: r.get(2)?,
        low: r.get(3)?,
        close: r.get(4)?,
        volume: r.get(5)?,
        amount: r.get(6)?,
    })
}

pub fn symbols(db_path: &str) -> rusqlite::Result<Vec<Symbol>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT code,name,board,type FROM symbols ORDER BY code")?;
    let rows = stmt.query_map([], |r| {
        Ok(Symbol {
            code: r.get(0)?,
            name: r.get(1)?,
            board: r.get(2)?,
            r#type: r.get(3)?,
        })
    })?;
    rows.collect()
}

/// 单只标的（code -> Symbol），不存在返回 None
pub fn symbol_of(db_path: &str, code: &str) -> rusqlite::Result<Option<Symbol>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT code,name,board,type FROM symbols WHERE code=?")?;
    stmt.query_row(params![code], |r| {
        Ok(Symbol {
            code: r.get(0)?,
            name: r.get(1)?,
            board: r.get(2)?,
            r#type: r.get(3)?,
        })
    })
    .optional()
}

/// 所有有 5 分钟数据的交易日（升序）
pub fn trading_days(db_path: &str) -> rusqlite::Result<Vec<String>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT DISTINCT date FROM calendar ORDER BY date")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// ts -> (date, 当日第几根)
pub fn calendar_row(db_path: &str, ts: &str) -> rusqlite::Result<Option<(String, i64)>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT date, idx FROM calendar WHERE ts=?")?;
    stmt.query_row(params![ts], |r| Ok((r.get(0)?, r.get(1)?))).optional()
}

/// 标的最新的 limit 根 5 分钟线（升序）
pub fn bars_5m(db_path: &str, code: &str, limit: i64) -> rusqlite::Result<Vec<Bar>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m \
         WHERE code=? ORDER BY ts DESC LIMIT ?",
    )?;
    let rows: Vec<Bar> = stmt
        .query_map(params![code, limit], row_bar)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows.into_iter().rev().collect())
}

/// [start_ts, end_ts] 区间内的 5 分钟线
pub fn bars_5m_range(
    db_path: &str,
    code: &str,
    start_ts: &str,
    end_ts: &str,
) -> rusqlite::Result<Vec<Bar>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m \
         WHERE code=? AND ts>=? AND ts<=? ORDER BY ts",
    )?;
    let rows = stmt.query_map(params![code, start_ts, end_ts], row_bar)?;
    rows.collect()
}

pub fn bars_5m_at(db_path: &str, code: &str, ts: &str) -> rusqlite::Result<Option<Bar>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m WHERE code=? AND ts=?",
    )?;
    stmt.query_row(params![code, ts], row_bar).optional()
}

/// 从 start_date 起的 5 分钟刻度序列
pub fn timeline(
    db_path: &str,
    start_date: &str,
    end_date: Option<&str>,
) -> rusqlite::Result<Vec<String>> {
    let c = conn(db_path)?;
    let sql = if end_date.is_some() {
        "SELECT ts FROM calendar WHERE date>=? AND date<=? ORDER BY date, idx"
    } else {
        "SELECT ts FROM calendar WHERE date>=? ORDER BY date, idx"
    };
    let mut stmt = c.prepare(sql)?;
    let rows: Vec<String> = if let Some(e) = end_date {
        stmt.query_map(params![start_date, e], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        stmt.query_map(params![start_date], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    Ok(rows)
}

/// 某交易日的最后一根 5m 时间戳（全市场共用）
pub fn last_ts_of(db_path: &str, date: &str) -> rusqlite::Result<Option<String>> {
    let c = conn(db_path)?;
    let mut stmt =
        c.prepare("SELECT MAX(ts) t FROM bars_5m WHERE ts>=? AND ts<=?")?;
    let t: Option<String> = stmt
        .query_row(params![format!("{date} 00:00:00"), format!("{date} 23:59:59")], |r| {
            r.get(0)
        })
        .optional()?
        .flatten();
    Ok(t.or_else(|| None))
}

/// 某交易日某标的收盘价（该日最后一根 5m 的 close）
pub fn close_on(db_path: &str, code: &str, date: &str) -> rusqlite::Result<Option<f64>> {
    let Some(ts) = last_ts_of(db_path, date)? else {
        return Ok(None);
    };
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT close FROM bars_5m WHERE code=? AND ts=?")?;
    Ok(stmt.query_row(params![code, ts], |r| r.get::<_, f64>(0)).optional()?)
}

/// 某交易日之前最近一根 5m 的收盘价（用于算涨跌停）
pub fn prev_close(db_path: &str, code: &str, date: &str) -> rusqlite::Result<Option<f64>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT close FROM bars_5m WHERE code=? AND ts < ? ORDER BY ts DESC LIMIT 1",
    )?;
    Ok(stmt
        .query_row(params![code, format!("{date} 00:00:00")], |r| r.get::<_, f64>(0))
        .optional()?)
}

/// 下一个交易日
pub fn prev_trade_day(db_path: &str, day: &str) -> rusqlite::Result<Option<String>> {
    let c = conn(db_path)?;
    let mut stmt =
        c.prepare("SELECT DISTINCT date FROM calendar WHERE date<? ORDER BY date DESC LIMIT 1")?;
    Ok(stmt.query_row(params![day], |r| r.get::<_, String>(0)).optional()?)
}

/// 开局日可交易池：有行情且收盘价 ≤ max_price 的股票
pub fn tradeable_on(db_path: &str, date: &str, max_price: f64) -> rusqlite::Result<Vec<String>> {
    let Some(ts) = last_ts_of(db_path, date)? else {
        return Ok(Vec::new());
    };
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT b.code FROM bars_5m b JOIN symbols s ON s.code=b.code \
         WHERE b.ts=? AND s.type='stock' AND b.close IS NOT NULL AND b.close>0 AND b.close<=?",
    )?;
    let rows = stmt.query_map(params![ts, max_price], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// 全市场在 `before_ts` 之前那个交易日的收盘价（用于涨跌幅基准）
pub fn prev_close_all(
    db_path: &str,
    before_ts: &str,
) -> rusqlite::Result<std::collections::HashMap<String, f64>> {
    let c = conn(db_path)?;
    let day0 = format!("{} 00:00:00", &before_ts[..before_ts.len().min(10)]);
    let last: Option<String> = c
        .query_row("SELECT MAX(ts) FROM bars_5m WHERE ts<?", params![day0], |r| r.get(0))
        .optional()?
        .flatten();
    let mut out = std::collections::HashMap::new();
    if let Some(ts) = last {
        let mut stmt = c.prepare("SELECT code, close FROM bars_5m WHERE ts=?")?;
        let rows = stmt.query_map(params![ts], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?;
        for row in rows {
            let (k, v) = row?;
            out.insert(k, v);
        }
    }
    Ok(out)
}

/// 到 cutoff 为止最近 limit 根 5m（返回正序）
pub fn bars_5m_upto(
    db_path: &str,
    code: &str,
    cutoff: &str,
    limit: i64,
) -> rusqlite::Result<Vec<Bar>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare(
        "SELECT ts,open,high,low,close,volume,amount FROM bars_5m \
         WHERE code=? AND ts<=? ORDER BY ts DESC LIMIT ?",
    )?;
    let rows: Vec<Bar> = stmt
        .query_map(params![code, cutoff, limit], row_bar)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows.into_iter().rev().collect())
}

/// cutoff 当根（<=cutoff 的最新一根）各标的的 5m
pub fn bars_5m_multi(
    db_path: &str,
    codes: &[String],
    cutoff: &str,
) -> rusqlite::Result<std::collections::HashMap<String, Vec<Bar>>> {
    let c = conn(db_path)?;
    let last: Option<String> = c
        .query_row("SELECT MAX(ts) FROM bars_5m WHERE ts<=?", params![cutoff], |r| r.get(0))
        .optional()?
        .flatten();
    let mut out = std::collections::HashMap::new();
    let Some(last) = last else { return Ok(out) };
    let mut stmt =
        c.prepare("SELECT ts,open,high,low,close,volume,amount FROM bars_5m WHERE code=? AND ts=?")?;
    for code in codes {
        if let Ok(b) = stmt.query_row(params![code, last], row_bar) {
            out.insert(code.clone(), vec![b]);
        }
    }
    Ok(out)
}

/// 某个 ts 上全市场的 (close, open) 快照（本局可交易池报价用）
pub fn snapshot_all(
    db_path: &str,
    ts: &str,
) -> rusqlite::Result<std::collections::HashMap<String, (f64, f64)>> {
    let c = conn(db_path)?;
    let mut stmt = c.prepare("SELECT code, close, open FROM bars_5m WHERE ts=?")?;
    let rows = stmt.query_map(params![ts], |r| {
        Ok((r.get::<_, String>(0)?, (r.get::<_, f64>(1)?, r.get::<_, f64>(2)?)))
    })?;
    rows.collect()
}

/// cutoff 时刻全市场共用的那一根 ts
pub fn tick_ts_at(db_path: &str, cutoff: &str) -> rusqlite::Result<Option<String>> {
    let c = conn(db_path)?;
    let t: Option<String> = c
        .query_row("SELECT MAX(ts) FROM bars_5m WHERE ts<=?", params![cutoff], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(t)
}
