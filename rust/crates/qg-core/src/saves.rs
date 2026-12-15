//! 存档管理：创建、列表、删除、自选。
//!
//! 注意 list_saves 只开一次连接复用给所有存档算净值，别在循环里重开。

use crate::config;
use crate::db;
use crate::market;
use crate::matcher::{self, now_iso, Nav, Save, TradeError};
use rusqlite::{params, Connection, OptionalExtension};

type R<T> = Result<T, TradeError>;

fn terr<T>(m: impl Into<String>) -> R<T> {
    Err(TradeError(m.into()))
}

#[derive(Debug, serde::Serialize)]
pub struct CreateResult {
    pub save_id: i64,
    pub name: String,
    pub current_ts: String,
    pub first_date: String,
    pub initial_cash: f64,
}

pub fn create_save(
    cfg: &config::Config,
    user_id: i64,
    name: &str,
    start_date: &str,
    days_opt: Option<i64>,
    end_date_opt: Option<&str>,
    initial_cash_opt: Option<f64>,
) -> R<CreateResult> {
    let name = if name.trim().is_empty() { "新存档".to_string() } else { name.trim().to_string() };
    if name.chars().count() > 30 {
        return terr("存档名最长 30 字");
    }
    let initial_cash = initial_cash_opt.unwrap_or(config::INITIAL_CASH);
    if !(initial_cash >= 5000.0) || !initial_cash.is_finite() {
        return terr("初始资金至少 5000");
    }
    if initial_cash > 1e9 {
        return terr("初始资金太大");
    }
    let initial_cash = (initial_cash * 100.0).round() / 100.0;

    let max = config::latest_start();
    let days = market::trading_days(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;

    // 起始日留空 = 在数据覆盖范围里随机抽一段连续区间（同联机房间）
    let want_random = start_date.trim().is_empty();
    let mut start_date = start_date.trim().to_string();
    let mut end_date: Option<String> = end_date_opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if want_random {
        let n = days_opt.unwrap_or(30);
        if n < 30 {
            return terr("区间至少 30 个交易日");
        }
        let valid: Vec<&String> = days
            .iter()
            .filter(|d| d.as_str() >= config::START_MIN && d.as_str() <= max.as_str())
            .collect();
        if valid.len() < n as usize {
            return terr(format!("数据不够 {n} 个交易日"));
        }
        let i = (crate::games::rng_u64() as usize) % (valid.len() - n as usize + 1);
        start_date = valid[i].clone();
        end_date = Some(valid[i + n as usize - 1].clone());
    } else {
        if !(config::START_MIN <= start_date.as_str() && start_date.as_str() <= max.as_str()) {
            return terr(format!("起始日期需在 {} ~ {} 之间", config::START_MIN, max));
        }
        if !days.contains(&start_date) {
            match days.iter().find(|d| d.as_str() >= start_date.as_str()) {
                Some(d) => start_date = d.clone(),
                None => return terr("该日期之后没有行情数据"),
            }
        }
        if let (Some(first), true) = (days.first(), days.len() > 1) {
            if &start_date == first {
                start_date = days[1].clone();
            }
        }
        if end_date.is_none() {
            if let Some(n) = days_opt {
                let i = match days.iter().position(|d| d == &start_date) {
                    Some(i) => i,
                    None => return terr("起始日不在交易日历里"),
                };
                let j = (i as i64 + n - 1) as usize;
                if j >= days.len() {
                    return terr(format!("数据不够 {n} 个交易日，请提前开局日"));
                }
                end_date = Some(days[j].clone());
            }
        }
    }
    // 结束日不在日历里就回退到最近一个交易日；早于起始日则报错
    if let Some(ed) = end_date.clone() {
        let mut ed = ed;
        if !days.contains(&ed) {
            match days.iter().rev().find(|d| d.as_str() <= ed.as_str()) {
                Some(d) => ed = d.clone(),
                None => return terr("结束日之前没有行情数据"),
            }
        }
        if ed <= start_date {
            return terr("结束日必须晚于起始日");
        }
        if let Some(e0) = end_date.as_mut() {
            *e0 = ed;
        }
    }

    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let tx = conn.unchecked_transaction().map_err(|e| TradeError(e.to_string()))?;
    let cnt: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM saves WHERE user_id=? AND game_id IS NULL",
            params![user_id],
            |r| r.get(0),
        )
        .map_err(|e| TradeError(e.to_string()))?;
    if cnt >= 20 {
        return terr("存档数量已达上限 20");
    }
    let start_ts: String = match tx
        .query_row(
            "SELECT ts FROM calendar WHERE date<? ORDER BY ts DESC LIMIT 1",
            params![start_date],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| TradeError(e.to_string()))?
    {
        Some(ts) => ts,
        None => {
            let first: Option<String> = tx
                .query_row(
                    "SELECT ts FROM calendar WHERE date=? ORDER BY ts LIMIT 1",
                    params![start_date],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| TradeError(e.to_string()))?;
            match first {
                Some(_) => format!("{start_date} 09:30:00"),
                None => return terr("该日期无行情数据"),
            }
        }
    };
    let now = now_iso();
    tx.execute(
        "INSERT INTO saves(user_id,name,start_ts,current_ts,initial_cash,cash,frozen_cash,status,created_at,end_date) \
         VALUES(?,?,?,?,?,?,0,'active',?,?)",
        params![user_id, name, start_ts, start_ts, initial_cash, initial_cash, now, end_date],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    let sid = tx.last_insert_rowid();
    tx.commit().map_err(|e| TradeError(e.to_string()))?;
    Ok(CreateResult {
        save_id: sid,
        name,
        current_ts: start_ts,
        first_date: start_date,
        initial_cash,
    })
}

#[derive(Debug, serde::Serialize)]
pub struct SaveRow {
    pub id: i64,
    pub name: String,
    pub current_ts: String,
    pub start_ts: String,
    pub nav: f64,
    pub pnl_pct: f64,
    pub date: String,
    pub preopen: bool,
    pub status: String,
}

pub fn list_saves(cfg: &config::Config, user_id: i64) -> R<Vec<serde_json::Value>> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let mut stmt = conn
        .prepare("SELECT * FROM saves WHERE user_id=? AND game_id IS NULL ORDER BY id DESC")
        .map_err(|e| TradeError(e.to_string()))?;
    let saves: Vec<Save> = stmt
        .query_map(params![user_id], read_save_row)
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    drop(stmt);
    let mut out = Vec::with_capacity(saves.len());
    for s in saves {
        let nav: Nav = matcher::nav_of(&conn, &cfg.db_path, s.id)?;
        let (date, preopen) = if s.start_ts == s.current_ts {
            let first: Option<String> = conn
                .query_row(
                    "SELECT date FROM calendar WHERE ts>? ORDER BY ts LIMIT 1",
                    params![s.start_ts],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| TradeError(e.to_string()))?;
            (first.unwrap_or_else(|| s.current_ts[..10.min(s.current_ts.len())].to_string()), true)
        } else {
            (s.current_ts[..10.min(s.current_ts.len())].to_string(), false)
        };
        // 整行存档 + 当前净值 / 展示用日期
        let mut v = serde_json::to_value(&s).unwrap_or_default();
        v["nav"] = serde_json::json!(nav.nav);
        v["pnl_pct"] = serde_json::json!(nav.pnl_pct);
        v["date"] = serde_json::json!(date);
        v["preopen"] = serde_json::json!(preopen);
        out.push(v);
    }
    Ok(out)
}

fn read_save_row(r: &rusqlite::Row) -> rusqlite::Result<Save> {
    Ok(Save {
        id: r.get("id")?,
        user_id: r.get("user_id")?,
        name: r.get("name")?,
        start_ts: r.get("start_ts")?,
        current_ts: r.get("current_ts")?,
        initial_cash: r.get("initial_cash")?,
        cash: r.get("cash")?,
        frozen_cash: r.get("frozen_cash")?,
        status: r.get("status")?,
        settled_at: r.get("settled_at")?,
        created_at: r.get("created_at")?,
        game_id: r.get("game_id")?,
        end_date: r.get("end_date").unwrap_or(None),
    })
}

pub fn delete_save(cfg: &config::Config, user_id: i64, save_id: i64) -> R<()> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let row: Option<(i64, Option<i64>)> = conn
        .query_row("SELECT user_id, game_id FROM saves WHERE id=?", params![save_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(|e| TradeError(e.to_string()))?;
    let Some((owner, game_id)) = row else { return terr("存档不存在") };
    if owner != user_id {
        return terr("存档不存在");
    }
    if game_id.is_some() {
        return terr("联机存档不能在这里删，请到联机对战里处理");
    }
    let tx = conn.unchecked_transaction().map_err(|e| TradeError(e.to_string()))?;
    for t in ["positions", "orders", "trades", "nav_history", "watchlist"] {
        tx.execute(&format!("DELETE FROM {t} WHERE save_id=?"), params![save_id])
            .map_err(|e| TradeError(e.to_string()))?;
    }
    tx.execute("DELETE FROM saves WHERE id=?", params![save_id])
        .map_err(|e| TradeError(e.to_string()))?;
    tx.commit().map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}

pub fn ensure_owner(conn: &Connection, user_id: i64, save_id: i64) -> R<Save> {
    let s = matcher::get_save(conn, save_id)?;
    if s.user_id != user_id {
        return terr("存档不存在");
    }
    Ok(s)
}

#[derive(Debug, serde::Serialize)]
pub struct WatchRow {
    pub code: String,
    pub name: String,
    pub added_at: String,
}

pub fn watchlist(cfg: &config::Config, save_id: i64) -> R<Vec<WatchRow>> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let mut stmt = conn
        .prepare("SELECT code, added_at FROM watchlist WHERE save_id=? ORDER BY added_at")
        .map_err(|e| TradeError(e.to_string()))?;
    let rows: Vec<(String, String)> = stmt
        .query_map(params![save_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|(code, added_at)| {
            let name = market::symbol_of(&cfg.db_path, &code)
                .ok()
                .flatten()
                .and_then(|s| s.name)
                .unwrap_or_default();
            WatchRow { code, name, added_at }
        })
        .collect())
}

pub fn add_watch(cfg: &config::Config, save_id: i64, code: &str) -> R<()> {
    if market::symbol_of(&cfg.db_path, code).map_err(|e| TradeError(e.to_string()))?.is_none() {
        return terr("标的不存在");
    }
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    conn.execute(
        "INSERT OR IGNORE INTO watchlist(save_id,code,added_at) VALUES(?,?,?)",
        params![save_id, code, now_iso()],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}

pub fn remove_watch(cfg: &config::Config, save_id: i64, code: &str) -> R<()> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    conn.execute("DELETE FROM watchlist WHERE save_id=? AND code=?", params![save_id, code])
        .map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}
