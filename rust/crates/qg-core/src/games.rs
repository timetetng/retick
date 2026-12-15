//! 联机对战房间：建房、加入、推进、结算、回放。
//!
//! 核心规则（DESIGN-MULTIPLAYER.md）：
//! - 共享：股票代码、区间、5m 数据、限时
//! - 独立：每人的 current_ts、资金、持仓、挂单
//! - 可见性：任何「看别人」的数据都截断在 min(我的 tick, 他的 tick)
//! - 结算：按各人当时 tick 的收盘价强制平仓，比较总资产

use crate::config;
use crate::db;
use crate::fees::{calc_fees, q2};
use crate::market;
use crate::matcher::{self, now_iso, round2, round_at};
use crate::report;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug)]
pub struct GameError(pub String);
impl std::fmt::Display for GameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for GameError {}

type R<T> = Result<T, GameError>;
fn gerr<T>(m: impl Into<String>) -> R<T> {
    Err(GameError(m.into()))
}

/// A-Z + 0-9 随机 6 位邀请码
fn code6() -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let chars: Vec<char> = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".chars().collect();
    let mut h = DefaultHasher::new();
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        .hash(&mut h);
    let mut seed = h.finish();
    let mut s = String::new();
    for _ in 0..6 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        s.push(chars[(seed >> 33) as usize % chars.len()]);
    }
    s
}

/// 随机数（纳秒 + 递增计数混合，避免同一纳秒连抽撞车）
pub(crate) fn rng_u64() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    static CTR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let c = CTR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = n ^ (c.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x
}

/// 从「开局日可交易」的股票里随机抽一只。
/// 硬性条件：开局日收盘价 × 100 股 ≤ 初始资金（一手都买不起没法玩），
/// 且整个区间都有 5m 数据。
fn random_pick(
    conn: &Connection,
    db_path: &str,
    start_date: &str,
    end_date: &str,
    initial_cash: f64,
) -> R<String> {
    let max_price = (initial_cash / 100.0).min(config::POOL_MAX_PRICE);
    let mut pool = market::tradeable_on(db_path, start_date, max_price)
        .map_err(|e| GameError(e.to_string()))?;
    // 区间内要有 5m 数据（走主键 code）
    if let Ok(mut st) = conn.prepare(
        "SELECT 1 FROM bars_5m WHERE code=? AND substr(ts,1,10)>=? AND substr(ts,1,10)<=? LIMIT 1",
    ) {
        pool.retain(|c| {
            st.query_row(params![c, start_date, end_date], |r| r.get::<_, i64>(0))
                .optional()
                .ok()
                .flatten()
                .is_some()
        });
    }
    if pool.is_empty() {
        return gerr("初始资金太少，没有买得起的股票（或该日没有数据）");
    }
    Ok(pool[(rng_u64() as usize) % pool.len()].clone())
}

/// 给成员建绑定房间的存档（起点是区间前一根收盘哨兵）
fn make_save(
    conn: &Connection,
    user_id: i64,
    name: &str,
    start_date: &str,
    initial_cash: f64,
) -> R<i64> {
    let start_ts: String = match conn
        .query_row(
            "SELECT ts FROM calendar WHERE date<? ORDER BY ts DESC LIMIT 1",
            params![start_date],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?
    {
        Some(ts) => ts,
        None => {
            let has: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM calendar WHERE date=? LIMIT 1",
                    params![start_date],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| GameError(e.to_string()))?;
            if has.is_none() {
                return gerr(format!("{start_date} 无行情数据"));
            }
            format!("{start_date} 09:30:00")
        }
    };
    conn.execute(
        "INSERT INTO saves(user_id,name,start_ts,current_ts,initial_cash,cash,frozen_cash,\
         status,created_at,game_id) VALUES(?,?,?,?,?,?,0,'active',?,NULL)",
        params![user_id, name, start_ts, start_ts, initial_cash, initial_cash, now_iso()],
    )
    .map_err(|e| GameError(e.to_string()))?;
    Ok(conn.last_insert_rowid())
}

// ---------------- 建房间 / 加入 ----------------

#[derive(Debug, Serialize)]
pub struct CreateGameReq {
    pub title: String,
    pub code: Option<String>,
    pub start_date: String,
    pub end_date: Option<String>,
    pub days: Option<i64>,
    pub time_limit_sec: i64,
    pub initial_cash: Option<f64>,
}

fn has_bars(conn: &Connection, code: &str, start_date: &str, end_date: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM bars_5m WHERE code=? AND substr(ts,1,10)>=? AND substr(ts,1,10)<=? LIMIT 1",
        params![code, start_date, end_date],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub fn create_game(cfg: &config::Config, user_id: i64, req: CreateGameReq) -> R<serde_json::Value> {
    let title = if req.title.trim().is_empty() { "对战".to_string() } else { req.title.trim().to_string() };
    if title.chars().count() > 30 {
        return gerr("房间名最长 30 字");
    }
    if req.time_limit_sec < 60 || req.time_limit_sec > 3600 {
        return gerr("限时需在 60 ~ 3600 秒之间");
    }
    let initial_cash = req.initial_cash.unwrap_or(config::INITIAL_CASH);
    if !(initial_cash >= 5000.0) || !initial_cash.is_finite() {
        return gerr("初始资金至少 5000");
    }
    if initial_cash > 1e9 {
        return gerr("初始资金太大");
    }
    let initial_cash = round2(initial_cash);
    let days_list = market::trading_days(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let max = config::latest_start();
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;

    // 随机开局：房主没填起始日时，在数据覆盖范围里随机一段连续 days 个交易日
    let want_random = req.start_date.trim().is_empty();
    let mut start_date = String::new();
    let mut end_date_opt = req.end_date.clone();
    let code_given = req.code.as_deref().filter(|c| !c.trim().is_empty()).map(|s| s.to_string());

    if want_random {
        let days = req.days.unwrap_or(30);
        if days < 30 {
            return gerr("区间至少 30 个交易日");
        }
        let valid: Vec<&String> = days_list
            .iter()
            .filter(|d| d.as_str() >= config::START_MIN && d.as_str() <= max.as_str())
            .collect();
        if valid.len() < days as usize {
            return gerr(format!("数据不够 {days} 个交易日"));
        }
        let mut picked: Option<(String, String)> = None;
        for _ in 0..30 {
            let i = (rng_u64() as usize) % (valid.len() - days as usize + 1);
            let s = valid[i].clone();
            let e = valid[i + days as usize - 1].clone();
            let ok = match &code_given {
                Some(c) => has_bars(&conn, c, &s, &e),
                None => true,
            };
            if ok {
                picked = Some((s, e));
                break;
            }
        }
        let Some((s, e)) = picked else {
            return gerr("随机不到合适的区间，换个天数试试");
        };
        start_date = s;
        end_date_opt = Some(e);
    } else {
        start_date = req.start_date.trim().to_string();
        if config::START_MIN > start_date.as_str() || start_date.as_str() > max.as_str() {
            return gerr(format!("起始日期需在 {} ~ {} 之间", config::START_MIN, max));
        }
        if !days_list.contains(&start_date) {
            match days_list.iter().find(|d| d.as_str() >= start_date.as_str()) {
                Some(d) => start_date = d.clone(),
                None => return gerr("该日期之后没有行情数据"),
            }
        }
    }

    let mut end_date = end_date_opt;
    if !want_random {
        if let Some(days) = req.days {
            let i = match days_list.iter().position(|d| d == &start_date) {
                Some(i) => i,
                None => return gerr("起始日不在交易日历里"),
            };
            let j = (i as i64 + days - 1) as usize;
            if j >= days_list.len() {
                return gerr(format!("数据不够 {days} 个交易日，请提前开局日"));
            }
            end_date = Some(days_list[j].clone());
        }
    }
    let Some(mut end_date) = end_date else { return gerr("必须给结束日或区间天数") };
    if !days_list.contains(&end_date) {
        match days_list.iter().rev().find(|d| d.as_str() <= end_date.as_str()) {
            Some(d) => end_date = d.clone(),
            None => return gerr("结束日之前没有行情数据"),
        }
    }
    if end_date <= start_date {
        return gerr("结束日必须晚于起始日");
    }
    let idx_start = days_list.iter().position(|d| d == &start_date).unwrap_or(0) as i64;
    let idx_end = days_list.iter().position(|d| d == &end_date).unwrap_or(0) as i64;
    if idx_end - idx_start + 1 < 30 {
        return gerr("区间至少 30 个交易日");
    }

    // 随机抽股（打码）；指定代码则不打码
    let masked = code_given.is_none();
    let code = match &code_given {
        Some(c) => c.clone(),
        None => random_pick(&conn, &cfg.db_path, &start_date, &end_date, initial_cash)?,
    };
    let sym = market::symbol_of(&cfg.db_path, &code).map_err(|e| GameError(e.to_string()))?;
    if sym.as_ref().and_then(|s| s.r#type.as_deref()) != Some("stock") {
        return gerr("只能选股票");
    }
    if !has_bars(&conn, &code, &start_date, &end_date) {
        return gerr("该股票在所选区间内没有 5m 数据");
    }

    let tx = conn.unchecked_transaction().map_err(|e| GameError(e.to_string()))?;
    // 邀请码去重
    let mut ic = String::new();
    for _ in 0..10 {
        let cand = code6();
        let exists: Option<i64> = tx
            .query_row("SELECT 1 FROM games WHERE invite_code=?", params![cand], |r| r.get(0))
            .optional()
            .map_err(|e| GameError(e.to_string()))?;
        if exists.is_none() {
            ic = cand;
            break;
        }
    }
    if ic.is_empty() {
        return gerr("邀请码生成失败，请重试");
    }
    tx.execute(
        "INSERT INTO games(host_user_id,invite_code,title,code,start_date,end_date,\
         initial_cash,time_limit_sec,masked,status,created_at) VALUES(?,?,?,?,?,?,?,?,?, 'waiting', ?)",
        params![user_id, ic, title, code, start_date, end_date, initial_cash,
                req.time_limit_sec, masked as i64, now_iso()],
    )
    .map_err(|e| GameError(e.to_string()))?;
    let gid = tx.last_insert_rowid();
    let sid = make_save(&tx, user_id, &title, &start_date, initial_cash)?;
    tx.execute("UPDATE saves SET game_id=? WHERE id=?", params![gid, sid])
        .map_err(|e| GameError(e.to_string()))?;
    tx.execute(
        "INSERT INTO game_members(game_id,user_id,save_id,joined_at) VALUES(?,?,?,?)",
        params![gid, user_id, sid, now_iso()],
    )
    .map_err(|e| GameError(e.to_string()))?;
    tx.commit().map_err(|e| GameError(e.to_string()))?;
    game_detail(cfg, gid, user_id)
}

pub fn join_game(cfg: &config::Config, user_id: i64, game_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g: Option<(String, String, String, f64)> = conn
        .query_row(
            "SELECT status, title, start_date, initial_cash FROM games WHERE id=?",
            params![game_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    let Some((status, title, start_date, initial_cash)) = g else { return gerr("房间不存在") };
    if status != "waiting" {
        return gerr("本局已开始，无法加入");
    }
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM game_members WHERE game_id=?", params![game_id], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    if n >= 5 {
        return gerr("房间已满（最多 5 人）");
    }
    let already: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM game_members WHERE game_id=? AND user_id=?",
            params![game_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    if already.is_some() {
        return gerr("已在这个房间");
    }
    let tx = conn.unchecked_transaction().map_err(|e| GameError(e.to_string()))?;
    let sid = make_save(&tx, user_id, &title, &start_date, initial_cash)?;
    tx.execute("UPDATE saves SET game_id=? WHERE id=?", params![game_id, sid])
        .map_err(|e| GameError(e.to_string()))?;
    tx.execute(
        "INSERT INTO game_members(game_id,user_id,save_id,joined_at) VALUES(?,?,?,?)",
        params![game_id, user_id, sid, now_iso()],
    )
    .map_err(|e| GameError(e.to_string()))?;
    tx.commit().map_err(|e| GameError(e.to_string()))?;
    game_detail(cfg, game_id, user_id)
}

/// 房主解散房间（只允许还没开始的）。
///
/// 之前建了房就没法撤，列表里越堆越多。这里把房间、成员、以及每个人的
/// 房间存档（持仓/委托/成交/净值）一起删干净。
pub fn delete_game(cfg: &config::Config, user_id: i64, game_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g: Option<(i64, String)> = conn
        .query_row("SELECT host_user_id, status FROM games WHERE id=?", params![game_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    let Some((host, status)) = g else { return gerr("房间不存在") };
    if host != user_id {
        return gerr("只有房主能解散房间");
    }
    if status != "waiting" {
        return gerr("本局已经开始，不能解散");
    }
    let sids: Vec<i64> = {
        let mut st = conn
            .prepare("SELECT save_id FROM game_members WHERE game_id=?")
            .map_err(|e| GameError(e.to_string()))?;
        let v: Vec<i64> = st
            .query_map(params![game_id], |r| r.get(0))
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| GameError(e.to_string()))?;
        v
    };
    let tx = conn.unchecked_transaction().map_err(|e| GameError(e.to_string()))?;
    for sid in &sids {
        for t in ["positions", "orders", "trades", "nav_history", "watchlist"] {
            tx.execute(&format!("DELETE FROM {t} WHERE save_id=?"), params![sid])
                .map_err(|e| GameError(e.to_string()))?;
        }
        tx.execute("DELETE FROM saves WHERE id=?", params![sid])
            .map_err(|e| GameError(e.to_string()))?;
    }
    tx.execute("DELETE FROM game_members WHERE game_id=?", params![game_id])
        .map_err(|e| GameError(e.to_string()))?;
    tx.execute("DELETE FROM games WHERE id=?", params![game_id])
        .map_err(|e| GameError(e.to_string()))?;
    tx.commit().map_err(|e| GameError(e.to_string()))?;
    Ok(serde_json::json!({ "ok": true }))
}

pub fn join_by_code(cfg: &config::Config, user_id: i64, invite_code: &str) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let gid: Option<i64> = conn
        .query_row(
            "SELECT id FROM games WHERE invite_code=?",
            params![invite_code.trim().to_uppercase()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    let Some(gid) = gid else { return gerr("邀请码不存在") };
    drop(conn);
    join_game(cfg, user_id, gid)
}

// ---------------- 查询 ----------------

pub fn list_open_games(cfg: &config::Config, user_id: Option<i64>) -> R<Vec<serde_json::Value>> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let mut stmt = conn
        .prepare(
            "SELECT g.*, (SELECT COUNT(*) FROM game_members m WHERE m.game_id=g.id) members \
             FROM games g WHERE g.status IN ('waiting','running') ORDER BY g.id DESC LIMIT 50",
        )
        .map_err(|e| GameError(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>("id")?,
                "host_user_id": r.get::<_, i64>("host_user_id")?,
                "invite_code": r.get::<_, String>("invite_code")?,
                "title": r.get::<_, String>("title")?,
                "code": r.get::<_, String>("code")?,
                "start_date": r.get::<_, String>("start_date")?,
                "end_date": r.get::<_, String>("end_date")?,
                "initial_cash": r.get::<_, f64>("initial_cash")?,
                "time_limit_sec": r.get::<_, i64>("time_limit_sec")?,
                "masked": r.get::<_, i64>("masked")? != 0,
                "status": r.get::<_, String>("status")?,
                "members": r.get::<_, i64>("members")?,
            }))
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| GameError(e.to_string()))?;
    let mine: std::collections::HashSet<i64> = match user_id {
        Some(uid) => conn
            .prepare("SELECT game_id FROM game_members WHERE user_id=?")
            .and_then(|mut s| {
                s.query_map(params![uid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()
            })
            .map_err(|e| GameError(e.to_string()))?,
        None => Default::default(),
    };
    let mut out = Vec::new();
    for mut v in rows {
        let code = v.get("code").and_then(|c| c.as_str()).unwrap_or("").to_string();
        let sym = market::symbol_of(&cfg.db_path, &code).ok().flatten();
        let name = sym.as_ref().and_then(|s| s.name.clone()).unwrap_or_default();
        let board = sym.as_ref().and_then(|s| s.board.clone()).unwrap_or_default();
        v["name"] = serde_json::json!(name);
        v["board"] = serde_json::json!(board);
        let gid = v.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
        v["joined"] = serde_json::json!(mine.contains(&gid));
        out.push(v);
    }
    Ok(out)
}

fn require_member(conn: &Connection, game_id: i64, user_id: i64) -> R<i64> {
    conn.query_row(
        "SELECT save_id FROM game_members WHERE game_id=? AND user_id=?",
        params![game_id, user_id],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| GameError(e.to_string()))?
    .ok_or_else(|| GameError("你不在这个房间".into()))
}

#[derive(Debug, Clone)]
struct GameRow {
    id: i64,
    host_user_id: i64,
    invite_code: String,
    title: String,
    code: String,
    start_date: String,
    end_date: String,
    initial_cash: f64,
    time_limit_sec: i64,
    masked: bool,
    status: String,
    started_at: Option<String>,
    settled_at: Option<String>,
    created_at: String,
}

fn read_game(r: &rusqlite::Row) -> rusqlite::Result<GameRow> {
    Ok(GameRow {
        id: r.get("id")?,
        host_user_id: r.get("host_user_id")?,
        invite_code: r.get("invite_code")?,
        title: r.get("title")?,
        code: r.get("code")?,
        start_date: r.get("start_date")?,
        end_date: r.get("end_date")?,
        initial_cash: r.get("initial_cash")?,
        time_limit_sec: r.get("time_limit_sec")?,
        masked: r.get::<_, i64>("masked").unwrap_or(0) != 0,
        status: r.get("status")?,
        started_at: r.get("started_at")?,
        settled_at: r.get("settled_at")?,
        created_at: r.get("created_at")?,
    })
}

fn get_game(conn: &Connection, game_id: i64) -> R<GameRow> {
    conn.query_row("SELECT * FROM games WHERE id=?", params![game_id], read_game)
        .optional()
        .map_err(|e| GameError(e.to_string()))?
        .ok_or_else(|| GameError("房间不存在".into()))
}

fn remaining_sec(g: &GameRow) -> Option<i64> {
    if g.status != "running" {
        return None;
    }
    let start = chrono::DateTime::parse_from_rfc3339(&format!("{}+08:00", g.started_at.clone()?))
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(g.started_at.as_deref()?, "%Y-%m-%dT%H:%M:%S")
                .ok()
                .map(|n| n.and_utc().fixed_offset())
        })?;
    let end = start + chrono::Duration::seconds(g.time_limit_sec);
    let left = (end.fixed_offset() - chrono::Local::now().fixed_offset()).num_seconds();
    Some(left.max(0))
}

pub fn game_detail(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g = get_game(&conn, game_id)?;
    let me: Option<i64> = conn
        .query_row(
            "SELECT save_id FROM game_members WHERE game_id=? AND user_id=?",
            params![game_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    let mut stmt = conn
        .prepare(
            "SELECT m.user_id, u.username, m.save_id, m.joined_at, u.nickname, u.avatar \
             FROM game_members m JOIN users u ON u.id=m.user_id WHERE m.game_id=? ORDER BY m.joined_at",
        )
        .map_err(|e| GameError(e.to_string()))?;
    let members = stmt
        .query_map(params![game_id], |r| {
            Ok(serde_json::json!({
                "user_id": r.get::<_, i64>(0)?,
                "username": r.get::<_, String>(1)?,
                "save_id": r.get::<_, i64>(2)?,
                "joined_at": r.get::<_, String>(3)?,
                "nickname": r.get::<_, String>(4)?,
                "avatar": r.get::<_, String>(5)?,
            }))
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| GameError(e.to_string()))?;
    let sym = market::symbol_of(&cfg.db_path, &g.code).ok().flatten();
    let name = sym.as_ref().and_then(|s| s.name.clone()).unwrap_or_default();
    let board = sym.as_ref().and_then(|s| s.board.clone()).unwrap_or_default();
    Ok(serde_json::json!({
        "id": g.id, "host_user_id": g.host_user_id, "invite_code": g.invite_code,
        "title": g.title, "code": g.code, "name": name, "board": board,
        "start_date": g.start_date, "end_date": g.end_date,
        "initial_cash": g.initial_cash, "time_limit_sec": g.time_limit_sec,
        "masked": g.masked,
        "status": g.status, "started_at": g.started_at, "settled_at": g.settled_at,
        "created_at": g.created_at,
        "members": members, "member_count": members.len(),
        "my_save_id": me, "is_host": g.host_user_id == user_id,
        "remaining_sec": remaining_sec(&g),
    }))
}

pub fn start_game(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g = get_game(&conn, game_id)?;
    if g.host_user_id != user_id {
        return gerr("只有房主能开始");
    }
    if g.status != "waiting" {
        return gerr("本局已开始或已结束");
    }
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM game_members WHERE game_id=?", params![game_id], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    if n < 2 {
        return gerr("至少 2 人才能开始");
    }
    conn.execute(
        "UPDATE games SET status='running', started_at=? WHERE id=?",
        params![now_iso(), game_id],
    )
    .map_err(|e| GameError(e.to_string()))?;
    drop(conn);
    game_detail(cfg, game_id, user_id)
}

// ---------------- 推进 ----------------

fn _close_at(db_path: &str, code: &str, cap_ts: &str) -> Option<f64> {
    let conn = db::open(db_path).ok()?;
    conn.query_row(
        "SELECT close FROM bars_5m WHERE code=? AND ts<=? ORDER BY ts DESC LIMIT 1",
        params![code, cap_ts],
        |r| r.get::<_, f64>(0),
    )
    .optional()
    .ok()
    .flatten()
}

pub fn all_done(cfg: &config::Config, game_id: i64) -> bool {
    let Ok(conn) = db::open(&cfg.db_path) else { return false };
    let Ok(g) = get_game(&conn, game_id) else { return false };
    if g.status != "running" {
        return false;
    }
    let rows: Vec<String> = match conn
        .prepare(
            "SELECT s.current_ts FROM game_members m JOIN saves s ON s.id=m.save_id WHERE m.game_id=?",
        )
        .and_then(|mut s| {
            s.query_map(params![game_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()
        }) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if rows.is_empty() {
        return false;
    }
    for ts in rows {
        match conn
            .query_row("SELECT ts FROM calendar WHERE ts>? ORDER BY ts LIMIT 1", params![ts], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        {
            Ok(Some(next)) => {
                if &next[..next.len().min(10)] <= g.end_date.as_str() {
                    return false;
                }
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    true
}

pub fn check_settle(cfg: &config::Config, game_id: i64) -> R<bool> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g = match get_game(&conn, game_id) {
        Ok(g) => g,
        Err(_) => return Ok(false),
    };
    if g.status == "settled" {
        return Ok(true);
    }
    let timed_out = remaining_sec(&g) == Some(0);
    drop(conn);
    if g.status == "running" && (timed_out || all_done(cfg, game_id)) {
        settle_game(cfg, game_id)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn advance_member(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g = get_game(&conn, game_id)?;
    let save_id = require_member(&conn, game_id, user_id)?;
    if g.status == "settled" {
        return gerr("本局已结算");
    }
    if g.status != "running" {
        return gerr("本局还没开始");
    }
    if remaining_sec(&g) == Some(0) {
        drop(conn);
        let _ = settle_game(cfg, game_id);
        return gerr("时间到，本局已结算");
    }

    // 不能越过区间结束日
    let cur_ts: String = conn
        .query_row("SELECT current_ts FROM saves WHERE id=?", params![save_id], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    let nxt: Option<String> = conn
        .query_row("SELECT ts FROM calendar WHERE ts>? ORDER BY ts LIMIT 1", params![cur_ts], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    drop(conn);
    let beyond = match &nxt {
        None => true,
        Some(n) => &n[..n.len().min(10)] > g.end_date.as_str(),
    };
    if beyond {
        let settled = all_done(cfg, game_id);
        if settled {
            let _ = settle_game(cfg, game_id);
        }
        let conn2 = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let nav = matcher::nav_of(&conn2, &cfg.db_path, save_id).map_err(|e| GameError(e.to_string()))?;
        return Ok(serde_json::json!({
            "ts": cur_ts, "fills": [], "done": true, "settled": settled, "nav": nav,
        }));
    }
    let r = matcher::advance(cfg, save_id).map_err(|e| GameError(e.to_string()))?;
    serde_json::to_value(&r).map_err(|e| GameError(e.to_string()))
}

// ---------------- 裁剪可见性 ----------------

pub fn view_at(cfg: &config::Config, save_id: i64, cap_ts: &str) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| GameError(e.to_string()))?;
    let mut stmt = conn
        .prepare("SELECT code, side, price, qty, amount, fee, ts FROM trades WHERE save_id=? AND ts<=? ORDER BY ts, id")
        .map_err(|e| GameError(e.to_string()))?;
    struct T { code: String, side: String, qty: i64, amount: f64, fee: f64 }
    let rows: Vec<T> = stmt
        .query_map(params![save_id, cap_ts], |r| {
            Ok(T {
                code: r.get(0)?,
                side: r.get(1)?,
                qty: r.get(3)?,
                amount: r.get(4)?,
                fee: r.get(5)?,
            })
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    drop(stmt);

    let mut cash = save.initial_cash;
    let mut pos: HashMap<String, (i64, f64)> = HashMap::new(); // code -> (qty, cost_amt)
    for t in &rows {
        let e = pos.entry(t.code.clone()).or_insert((0, 0.0));
        if t.side == "buy" {
            cash -= t.amount + t.fee;
            e.0 += t.qty;
            e.1 += t.amount + t.fee;
        } else {
            if e.0 > 0 {
                let avg = e.1 / e.0 as f64;
                e.1 -= avg * t.qty as f64;
            }
            e.0 = (e.0 - t.qty).max(0);
            cash += t.amount - t.fee;
        }
    }
    let mut items = Vec::new();
    let mut mv = 0.0f64;
    for (code, (qty, cost_amt)) in &pos {
        if *qty <= 0 {
            continue;
        }
        let last = _close_at(&cfg.db_path, code, cap_ts)
            .unwrap_or(if *qty > 0 { cost_amt / *qty as f64 } else { 0.0 });
        let cost = cost_amt / *qty as f64;
        let value = last * *qty as f64;
        mv += value;
        let name = market::symbol_of(&cfg.db_path, code)
            .ok()
            .flatten()
            .and_then(|s| s.name)
            .unwrap_or_default();
        items.push(serde_json::json!({
            "code": code, "name": name, "qty": qty,
            "cost": round3(cost), "last": round3(last),
            "market_value": round2(value),
            "pnl": round2((last - cost) * *qty as f64),
            "pnl_pct": if cost != 0.0 { round2((last / cost - 1.0) * 100.0) } else { 0.0 },
        }));
    }
    let nav = cash + mv;
    let init = save.initial_cash;
    // 对手视角也补当日/本月盈亏：用他自己（裁剪后）的 nav_history 当基准
    let day = &cap_ts[..cap_ts.len().min(10)];
    let prev_nav = |before: &str| -> f64 {
        conn.query_row(
            "SELECT nav FROM nav_history WHERE save_id=? AND ts<? ORDER BY ts DESC LIMIT 1",
            params![save_id, before],
            |r| r.get::<_, f64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(init)
    };
    let base = prev_nav(&format!("{day} 00:00:00"));
    let month_first = format!("{}01", &day[..day.len().min(8)]);
    let mbase = prev_nav(&month_first);
    let today_pnl = nav - base;
    let month_pnl = nav - mbase;
    let pos_pnl: f64 = items.iter().map(|x| x["pnl"].as_f64().unwrap_or(0.0)).sum();
    let pos_cost = mv - pos_pnl;
    Ok(serde_json::json!({
        "ts": cap_ts,
        "nav": round2(nav),
        "cash": round2(cash),
        "market_value": round2(mv),
        "pnl": round2(nav - init),
        "pnl_pct": if init != 0.0 { round2((nav / init - 1.0) * 100.0) } else { 0.0 },
        "today_pnl": round2(today_pnl),
        "today_pnl_pct": if base > 0.0 { round2(today_pnl / base * 100.0) } else { 0.0 },
        "month_pnl": round2(month_pnl),
        "month_pnl_pct": if mbase > 0.0 { round2(month_pnl / mbase * 100.0) } else { 0.0 },
        "position_pnl": round2(pos_pnl),
        "position_pnl_pct": if pos_cost > 0.0 { round2(pos_pnl / pos_cost * 100.0) } else { 0.0 },
        "positions": items,
        "trade_count": rows.len(),
    }))
}

pub fn game_state(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    let my_save_id = d.get("my_save_id").and_then(|x| x.as_i64());
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let my_ts: Option<String> = match my_save_id {
        Some(sid) => conn
            .query_row("SELECT current_ts FROM saves WHERE id=?", params![sid], |r| r.get(0))
            .optional()
            .map_err(|e| GameError(e.to_string()))?,
        None => None,
    };
    let members = d.get("members").and_then(|m| m.as_array()).cloned().unwrap_or_default();
    let end_date = d.get("end_date").and_then(|x| x.as_str()).unwrap_or("").to_string();

    let mut players = Vec::new();
    for m in &members {
        let m_uid = m.get("user_id").and_then(|x| x.as_i64()).unwrap_or(0);
        let username = m.get("username").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let nickname = m.get("nickname").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let avatar = m.get("avatar").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let sid = m.get("save_id").and_then(|x| x.as_i64()).unwrap_or(0);
        let s_ts: Option<String> = conn
            .query_row("SELECT current_ts FROM saves WHERE id=?", params![sid], |r| r.get(0))
            .optional()
            .map_err(|e| GameError(e.to_string()))?;
        let Some(s_ts) = s_ts else { continue };
        if m_uid == user_id {
            let nav = matcher::nav_of(&conn, &cfg.db_path, sid).map_err(|e| GameError(e.to_string()))?;
            players.push(serde_json::json!({
                "user_id": m_uid, "username": username, "nickname": nickname, "avatar": avatar, "me": true,
                "ts": s_ts, "tick_date": &s_ts[..s_ts.len().min(10)],
                "nav": nav.nav, "pnl": nav.pnl, "pnl_pct": nav.pnl_pct,
                "today_pnl": nav.today_pnl, "today_pnl_pct": nav.today_pnl_pct,
                "month_pnl": nav.month_pnl, "month_pnl_pct": nav.month_pnl_pct,
                "position_pnl": nav.position_pnl, "position_pnl_pct": nav.position_pnl_pct,
                "positions": nav.positions,
                "finished": &s_ts[..s_ts.len().min(10)] >= end_date.as_str(),
            }));
        } else {
            let cap = match &my_ts {
                Some(mt) => s_ts.as_str().min(mt.as_str()).to_string(),
                None => s_ts.clone(),
            };
            let snap = view_at(cfg, sid, &cap)?;
            players.push(serde_json::json!({
                "user_id": m_uid, "username": username, "nickname": nickname, "avatar": avatar, "me": false,
                "ts": cap, "tick_date": &cap[..cap.len().min(10)],
                "nav": snap["nav"], "pnl": snap["pnl"], "pnl_pct": snap["pnl_pct"],
                "today_pnl": snap["today_pnl"], "today_pnl_pct": snap["today_pnl_pct"],
                "month_pnl": snap["month_pnl"], "month_pnl_pct": snap["month_pnl_pct"],
                "position_pnl": snap["position_pnl"], "position_pnl_pct": snap["position_pnl_pct"],
                "positions": snap["positions"],
                "ahead_of_me": s_ts > my_ts.clone().unwrap_or_default(),
                "finished": &cap[..cap.len().min(10)] >= end_date.as_str(),
            }));
        }
    }

    Ok(serde_json::json!({
        "game": {
            "id": d["id"], "title": d["title"], "code": d["code"], "name": d["name"],
            "status": d["status"], "start_date": d["start_date"], "end_date": d["end_date"],
            "time_limit_sec": d["time_limit_sec"], "member_count": d["member_count"],
            "is_host": d["is_host"], "my_save_id": d["my_save_id"],
            "initial_cash": d["initial_cash"], "masked": d["masked"], "board": d["board"],
        },
        "remaining_sec": d["remaining_sec"],
        "my_ts": my_ts,
        "players": players,
        "settled": d["status"] == "settled",
    }))
}

pub fn game_marks(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    let Some(my_save_id) = d.get("my_save_id").and_then(|x| x.as_i64()) else {
        return gerr("你不在这个房间");
    };
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let my_ts: String = conn
        .query_row("SELECT current_ts FROM saves WHERE id=?", params![my_save_id], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    let members = d.get("members").and_then(|m| m.as_array()).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for m in &members {
        let m_uid = m.get("user_id").and_then(|x| x.as_i64()).unwrap_or(0);
        let username = m.get("username").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let nickname = m.get("nickname").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let avatar = m.get("avatar").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let sid = m.get("save_id").and_then(|x| x.as_i64()).unwrap_or(0);
        let s_ts: Option<String> = conn
            .query_row("SELECT current_ts FROM saves WHERE id=?", params![sid], |r| r.get(0))
            .optional()
            .map_err(|e| GameError(e.to_string()))?;
        let Some(s_ts) = s_ts else { continue };
        let cap = s_ts.as_str().min(my_ts.as_str()).to_string();
        let mut stmt = conn
            .prepare("SELECT ts, code, side, price, qty, amount, fee FROM trades WHERE save_id=? AND ts<=? ORDER BY ts, id")
            .map_err(|e| GameError(e.to_string()))?;
        let rows = stmt
            .query_map(params![sid, cap], |r| {
                let amount: f64 = r.get(5)?;
                let fee: f64 = r.get(6)?;
                let qty: i64 = r.get(4)?;
                let side: String = r.get(2)?;
                let eff = if side == "buy" {
                    (amount + fee) / qty as f64
                } else {
                    (amount - fee) / qty as f64
                };
                Ok(serde_json::json!({
                    "ts": r.get::<_, String>(0)?, "code": r.get::<_, String>(1)?,
                    "side": side, "price": r.get::<_, f64>(3)?, "qty": qty,
                    "fee": round2(fee), "eff_price": round4(eff),
                    "user_id": m_uid, "username": username, "nickname": nickname, "avatar": avatar,
                    "me": m_uid == user_id,
                }))
            })
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| GameError(e.to_string()))?;
        out.extend(rows);
    }
    out.sort_by(|a, b| {
        a.get("ts").and_then(|x| x.as_str()).cmp(&b.get("ts").and_then(|x| x.as_str()))
    });
    Ok(serde_json::json!({ "marks": out, "my_ts": my_ts }))
}

fn round4(x: f64) -> f64 {
    round_at(x, 4)
}

/// 舍入到 3 位小数（价格展示用）
fn round3(x: f64) -> f64 {
    round_at(x, 3)
}

// ---------------- 结算 ----------------

/// 强制平仓结算（幂等）
pub fn settle_game(cfg: &config::Config, game_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let g = get_game(&conn, game_id)?;
    if g.status == "settled" {
        return Ok(serde_json::json!({ "ok": true, "already": true }));
    }
    let members: Vec<(i64, i64)> = conn
        .prepare("SELECT user_id, save_id FROM game_members WHERE game_id=?")
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![game_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    drop(conn);

    let mut results = Vec::new();
    for (uid, sid) in members {
        // 撤掉所有未成挂单（解冻）
        {
            let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
            let opens: Vec<i64> = c
                .prepare("SELECT id FROM orders WHERE save_id=? AND status='open'")
                .map_err(|e| GameError(e.to_string()))?
                .query_map(params![sid], |r| r.get(0))
                .map_err(|e| GameError(e.to_string()))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| GameError(e.to_string()))?;
            drop(c);
            for oid in opens {
                let _ = matcher::cancel_order(cfg, sid, oid);
            }
        }

        // 强制平仓
        loop {
            let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
            let save = matcher::get_save(&c, sid).map_err(|e| GameError(e.to_string()))?;
            let ts = save.current_ts.clone();
            let poss = matcher::open_positions(&c, sid).map_err(|e| GameError(e.to_string()))?;
            drop(c);
            let Some(p) = poss.into_iter().next() else { break };
            let qty = p.qty;
            if qty <= 0 {
                break;
            }
            let Some(px) = _close_at(&cfg.db_path, &p.code, &ts) else { break };
            let amount = q2(px * qty as f64);
            let f = calc_fees("sell", amount);
            let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
            let save = matcher::get_save(&c, sid).map_err(|e| GameError(e.to_string()))?;
            let cash = q2(save.cash + amount - f.total);
            c.execute("UPDATE saves SET cash=? WHERE id=?", params![cash, sid])
                .map_err(|e| GameError(e.to_string()))?;
            c.execute(
                "INSERT INTO trades(save_id,order_id,code,side,price,qty,amount,fee,ts) \
                 VALUES(?,0,?, 'sell', ?,?,?,?,?)",
                params![sid, p.code, px, qty, amount, f.total, ts],
            )
            .map_err(|e| GameError(e.to_string()))?;
            c.execute("DELETE FROM positions WHERE save_id=? AND code=?", params![sid, p.code])
                .map_err(|e| GameError(e.to_string()))?;
        }

        let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let snap = matcher::nav_of(&c, &cfg.db_path, sid).map_err(|e| GameError(e.to_string()))?;
        let ts: String = c
            .query_row("SELECT current_ts FROM saves WHERE id=?", params![sid], |r| r.get(0))
            .map_err(|e| GameError(e.to_string()))?;
        c.execute(
            "UPDATE saves SET status='settled', settled_at=? WHERE id=?",
            params![now_iso(), sid],
        )
        .map_err(|e| GameError(e.to_string()))?;
        // INSERT OR REPLACE：结算时刻可能撞上当天 15:00 的 nav_history
        c.execute(
            "INSERT OR REPLACE INTO nav_history(save_id,ts,nav,cash,market_value) VALUES(?,?,?,?,?)",
            params![sid, ts, snap.nav, snap.cash, 0.0],
        )
        .map_err(|e| GameError(e.to_string()))?;
        results.push(serde_json::json!({
            "user_id": uid, "save_id": sid,
            "final_nav": snap.nav, "pnl": snap.pnl, "pnl_pct": snap.pnl_pct,
        }));
    }

    conn_update_settled(cfg, game_id)?;
    results.sort_by(|a, b| {
        b["final_nav"].as_f64().unwrap_or(0.0).partial_cmp(&a["final_nav"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, r) in results.iter_mut().enumerate() {
        r["rank"] = serde_json::json!(i + 1);
    }
    // 战绩落库：一局只存结果，不存过程
    let days = hold_days(cfg, &g.start_date, &g.end_date);
    for r in &results {
        let uid = r["user_id"].as_i64().unwrap_or(0);
        let _ = crate::account::record_match(
            cfg,
            uid,
            game_id,
            &g.code,
            &g.title,
            r["rank"].as_i64().unwrap_or(0),
            r["final_nav"].as_f64().unwrap_or(0.0),
            r["pnl_pct"].as_f64().unwrap_or(0.0),
            days,
        );
    }
    Ok(serde_json::json!({ "ok": true, "results": results }))
}

fn conn_update_settled(cfg: &config::Config, game_id: i64) -> R<()> {
    let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    c.execute(
        "UPDATE games SET status='settled', settled_at=? WHERE id=?",
        params![now_iso(), game_id],
    )
    .map_err(|e| GameError(e.to_string()))?;
    Ok(())
}

// ---------------- 结果 / 回放 ----------------

pub fn hold_days(cfg: &config::Config, start_ts: &str, current_ts: &str) -> i64 {
    let Ok(c) = db::open(&cfg.db_path) else { return 1 };
    let n: i64 = c
        .query_row(
            "SELECT COUNT(DISTINCT date) FROM calendar WHERE date>=? AND date<=?",
            params![&start_ts[..start_ts.len().min(10)], &current_ts[..current_ts.len().min(10)]],
            |r| r.get(0),
        )
        .unwrap_or(1);
    n.max(1)
}

pub fn annual_pct(init: f64, nav: f64, days: i64) -> f64 {
    if init <= 0.0 || days <= 0 {
        return 0.0;
    }
    let tr = nav / init - 1.0;
    let years = days as f64 / 244.0;
    if years <= 0.0 || tr <= -1.0 {
        return 0.0;
    }
    round2(((1.0 + tr).powf(1.0 / years) - 1.0) * 100.0)
}

fn conn_nav(cfg: &config::Config, save_id: i64) -> R<(f64, f64, f64)> {
    let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let save = matcher::get_save(&c, save_id).map_err(|e| GameError(e.to_string()))?;
    let nav: Option<f64> = c
        .query_row(
            "SELECT nav FROM nav_history WHERE save_id=? ORDER BY ts DESC LIMIT 1",
            params![save_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| GameError(e.to_string()))?;
    match nav {
        Some(n) => {
            let init = save.initial_cash;
            Ok((round2(n), round2(n - init), if init != 0.0 { round2((n / init - 1.0) * 100.0) } else { 0.0 }))
        }
        None => {
            let snap = matcher::nav_of(&c, &cfg.db_path, save_id).map_err(|e| GameError(e.to_string()))?;
            Ok((snap.nav, snap.pnl, snap.pnl_pct))
        }
    }
}

pub fn game_result(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let members: Vec<(i64, String, i64, String, String)> = conn
        .prepare(
            "SELECT m.user_id, u.username, m.save_id, u.nickname, u.avatar FROM game_members m \
             JOIN users u ON u.id=m.user_id WHERE m.game_id=?",
        )
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![game_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    drop(conn);
    let mut board = Vec::new();
    for (uid, uname, sid, nick, avatar) in members {
        let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let save = matcher::get_save(&c, sid).map_err(|e| GameError(e.to_string()))?;
        let (nav, pnl, pnl_pct) = conn_nav(cfg, sid)?;
        let days = hold_days(cfg, &save.start_ts, &save.current_ts);
        board.push(serde_json::json!({
            "user_id": uid, "username": uname, "nickname": nick, "avatar": avatar,
            "nav": nav, "pnl": pnl, "pnl_pct": pnl_pct,
            "days": days, "annual_pct": annual_pct(save.initial_cash, nav, days),
            "me": uid == user_id,
        }));
    }
    board.sort_by(|a, b| {
        b["nav"].as_f64().unwrap_or(0.0).partial_cmp(&a["nav"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, b) in board.iter_mut().enumerate() {
        b["rank"] = serde_json::json!(i + 1);
    }
    Ok(serde_json::json!({ "game": d, "board": board }))
}

pub fn game_replay(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    if d["status"] != "settled" {
        return gerr("本局还没结束，不能看回放");
    }
    let code0 = d["code"].as_str().unwrap_or("").to_string();
    let start_date = d["start_date"].as_str().unwrap_or("").to_string();
    let end_date = d["end_date"].as_str().unwrap_or("").to_string();
    let init = d["initial_cash"].as_f64().unwrap_or(config::INITIAL_CASH);
    let name0 = d["name"].as_str().unwrap_or("").to_string();

    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let members: Vec<(i64, String, i64, String, String)> = conn
        .prepare(
            "SELECT m.user_id, u.username, m.save_id, u.nickname, u.avatar FROM game_members m \
             JOIN users u ON u.id=m.user_id WHERE m.game_id=? ORDER BY m.save_id",
        )
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![game_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    // 基准：本局标的买入持有（日线 15:00 收盘）
    let base: Vec<(String, f64)> = conn
        .prepare(
            "SELECT substr(ts,1,10) AS date, close FROM bars_5m WHERE code=? \
             AND substr(ts,12,8)='15:00:00' AND substr(ts,1,10)>=? AND substr(ts,1,10)<=? ORDER BY ts",
        )
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![code0, start_date, end_date], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    let bench: Vec<serde_json::Value> = match base.first() {
        Some(&(_, b0)) if b0 != 0.0 => base
            .iter()
            .map(|(dt, c)| serde_json::json!({"date": dt, "value": round6(c / b0)}))
            .collect(),
        _ => Vec::new(),
    };
    drop(conn);

    let mut players = Vec::new();
    let mut all_closed = Vec::new();
    for (uid, uname, sid, nick, avatar) in &members {
        let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let navs: Vec<(String, f64)> = c
            .prepare("SELECT ts, nav FROM nav_history WHERE save_id=? ORDER BY ts")
            .map_err(|e| GameError(e.to_string()))?
            .query_map(params![sid], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| GameError(e.to_string()))?;
        let trs: Vec<report::TradeRow> = c
            .prepare("SELECT code, side, price, qty, ts, fee FROM trades WHERE save_id=? ORDER BY ts, id")
            .map_err(|e| GameError(e.to_string()))?
            .query_map(params![sid], |r| {
                Ok(report::TradeRow {
                    code: r.get(0)?,
                    side: r.get(1)?,
                    price: r.get(2)?,
                    qty: r.get(3)?,
                    ts: r.get(4)?,
                    fee: r.get(5)?,
                })
            })
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| GameError(e.to_string()))?;
        drop(c);

        let mut series: Vec<serde_json::Value> = vec![serde_json::json!({"ts": format!("{start_date} 09:30:00"), "nav": round2(init)})];
        for (ts, nav) in &navs {
            series.push(serde_json::json!({"ts": ts, "nav": round2(*nav)}));
        }
        let (fnav, fpnl, fpct) = conn_nav(cfg, *sid)?;
        if series.last().and_then(|p| p["nav"].as_f64()) != Some(fnav) {
            series.push(serde_json::json!({"ts": format!("{end_date} 15:00:00"), "nav": fnav}));
        }
        let markers: Vec<serde_json::Value> = trs
            .iter()
            .map(|t| {
                let amt = t.price * t.qty as f64;
                let eff = if t.side == "buy" { (amt + t.fee) / t.qty as f64 } else { (amt - t.fee) / t.qty as f64 };
                serde_json::json!({"ts": t.ts, "side": t.side, "price": round3(t.price), "qty": t.qty, "eff_price": round3(eff)})
            })
            .collect();
        let mut closed = report::rebuild_trades(&trs);
        for cl in closed.iter_mut() {
            cl.name = market::symbol_of(&cfg.db_path, &cl.code).ok().flatten().and_then(|s| s.name);
        }
        let win_rate = if closed.is_empty() {
            0.0
        } else {
            round2(closed.iter().filter(|c| c.pnl > 0.0).count() as f64 / closed.len() as f64 * 100.0)
        };
        let trade_count = closed.len();

        let c2 = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let save = matcher::get_save(&c2, *sid).map_err(|e| GameError(e.to_string()))?;
        let days = hold_days(cfg, &save.start_ts, &save.current_ts);
        let mut closed_json: Vec<serde_json::Value> = closed
            .into_iter()
            .map(|mut x| {
                x.name = None;
                serde_json::to_value(x).unwrap_or_default()
            })
            .collect();
        for x in closed_json.iter_mut() {
            x["user_id"] = serde_json::json!(uid);
            x["username"] = serde_json::json!(uname);
        }
        all_closed.extend(closed_json);
        players.push(serde_json::json!({
            "user_id": uid, "username": uname, "nickname": nick, "avatar": avatar,
            "me": uid == &user_id,
            "nav": fnav, "pnl": fpnl, "pnl_pct": fpct,
            "days": days, "annual_pct": annual_pct(init, fnav, days),
            "series": series, "markers": markers,
            "trade_count": trade_count, "win_rate": win_rate,
        }));
    }
    players.sort_by(|a, b| {
        b["nav"].as_f64().unwrap_or(0.0).partial_cmp(&a["nav"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, p) in players.iter_mut().enumerate() {
        p["rank"] = serde_json::json!(i + 1);
    }

    // 5 分钟粒度净值曲线
    let sid_by_uid: HashMap<i64, i64> = members.iter().map(|(u, _, s, _, _)| (*u, *s)).collect();
    let mut last_ts: Option<String> = None;
    for p in &players {
        if let Some(ms) = p["markers"].as_array() {
            for m in ms {
                if let Some(ts) = m["ts"].as_str() {
                    if last_ts.as_deref().map_or(true, |l| ts > l) {
                        last_ts = Some(ts.to_string());
                    }
                }
            }
        }
    }
    let span0 = format!("{start_date} 09:30:00");
    let span1 = format!("{end_date} 15:00:00");
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let mut px_by_ts: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT ts, close FROM bars_5m WHERE code=? AND ts>=? AND ts<=? ORDER BY ts")
            .map_err(|e| GameError(e.to_string()))?;
        let rows = stmt
            .query_map(params![code0, span0, span1], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| GameError(e.to_string()))?;
        for (ts, c) in rows {
            px_by_ts.insert(ts, c);
        }
    }
    drop(conn);
    let mut tss: Vec<String> = px_by_ts.keys().cloned().collect();
    if let Some(lt) = &last_ts {
        tss.retain(|t| t <= lt);
    }
    let bench5m: Vec<serde_json::Value> = {
        let c0 = tss.first().and_then(|t| px_by_ts.get(t)).copied().unwrap_or(0.0);
        if c0 != 0.0 {
            tss.iter()
                .map(|ts| serde_json::json!({"ts": ts, "value": round6(px_by_ts.get(ts).copied().unwrap_or(c0) / c0)}))
                .collect()
        } else {
            Vec::new()
        }
    };
    // 上证指数 000001 的 5m 曲线（归一为 1.0 起），和净值同刻度
    let index5m: Vec<serde_json::Value> = {
        let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
        let rows: Vec<(String, f64)> = c
            .prepare("SELECT ts, close FROM bars_5m WHERE code='000001' AND ts>=? AND ts<=? ORDER BY ts")
            .map_err(|e| GameError(e.to_string()))?
            .query_map(params![span0, span1], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| GameError(e.to_string()))?;
        let mut base: Option<f64> = None;
        let mut out = Vec::new();
        for (ts, close) in rows {
            if let Some(lt) = &last_ts {
                if &ts > lt {
                    break;
                }
            }
            if close <= 0.0 {
                continue;
            }
            let b = *base.get_or_insert(close);
            out.push(serde_json::json!({"ts": ts, "value": round6(close / b)}));
        }
        out
    };
    for p in players.iter_mut() {
        let uid = p["user_id"].as_i64().unwrap_or(0);
        let sid = sid_by_uid.get(&uid).copied();
        let mut pts: Vec<serde_json::Value> = Vec::new();
        if let Some(sid) = sid {
            let c = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
            let trs: Vec<(String, String, f64, i64, f64)> = c
                .prepare("SELECT ts, side, price, qty, fee FROM trades WHERE save_id=? ORDER BY ts, id")
                .map_err(|e| GameError(e.to_string()))?
                .query_map(params![sid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(|e| GameError(e.to_string()))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| GameError(e.to_string()))?;
            let mut cash = init;
            let mut qty: i64 = 0;
            let mut ti = 0usize;
            if tss.is_empty() {
                pts.push(serde_json::json!({"ts": span0, "nav": round2(init)}));
            }
            for ts in &tss {
                while ti < trs.len() && &trs[ti].0 <= ts {
                    let t = &trs[ti];
                    let amt = t.2 * t.3 as f64;
                    if t.1 == "buy" {
                        cash -= amt + t.4;
                        qty += t.3;
                    } else {
                        cash += amt - t.4;
                        qty = (qty - t.3).max(0);
                    }
                    ti += 1;
                }
                let nav = cash + qty as f64 * px_by_ts.get(ts).copied().unwrap_or(0.0);
                pts.push(serde_json::json!({"ts": ts, "nav": round2(nav)}));
            }
            if let Some(first) = pts.first_mut() {
                first["nav"] = serde_json::json!(round2(init));
            }
        }
        p["series5m"] = serde_json::json!(pts);
    }

    let mut best: Vec<&serde_json::Value> = all_closed.iter().filter(|c| c["pnl"].as_f64().unwrap_or(0.0) > 0.0).collect();
    best.sort_by(|a, b| b["pnl"].as_f64().unwrap_or(0.0).partial_cmp(&a["pnl"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    let best: Vec<serde_json::Value> = best.into_iter().take(5).cloned().collect();
    let mut worst: Vec<&serde_json::Value> = all_closed.iter().filter(|c| c["pnl"].as_f64().unwrap_or(0.0) < 0.0).collect();
    worst.sort_by(|a, b| a["pnl"].as_f64().unwrap_or(0.0).partial_cmp(&b["pnl"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    let worst: Vec<serde_json::Value> = worst.into_iter().take(5).cloned().collect();

    Ok(serde_json::json!({
        "game": d, "players": players, "bench": bench, "bench5m": bench5m,
        "index5m": index5m,
        "best": best, "worst": worst,
        "symbol": { "code": code0, "name": name0 },
    }))
}

fn round6(x: f64) -> f64 {
    ((x * 1_000_000.0).round()) / 1_000_000.0
}

pub fn game_price5m(cfg: &config::Config, game_id: i64, user_id: i64) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    let code = d["code"].as_str().unwrap_or("").to_string();
    let start_date = d["start_date"].as_str().unwrap_or("").to_string();
    let end_date = d["end_date"].as_str().unwrap_or("").to_string();
    let name = d["name"].as_str().unwrap_or("").to_string();
    let start_ts = format!("{start_date} 09:30:00");
    let end_cap = format!("{end_date} 15:00:00");

    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let members = d["members"].as_array().cloned().unwrap_or_default();
    let mut last_trade: Option<String> = None;
    for m in &members {
        let sid = m["save_id"].as_i64().unwrap_or(0);
        let t: Option<String> = conn
            .query_row("SELECT MAX(ts) FROM trades WHERE save_id=?", params![sid], |r| r.get(0))
            .optional()
            .map_err(|e| GameError(e.to_string()))?
            .flatten();
        if let Some(t) = t {
            if last_trade.as_deref().map_or(true, |l| t > l.to_string()) {
                last_trade = Some(t);
            }
        }
    }
    let mut end_ts = match &last_trade {
        Some(t) if t < &end_cap => t.clone(),
        _ => end_cap.clone(),
    };
    if end_ts <= start_ts {
        let days: Vec<String> = conn
            .prepare(
                "SELECT DISTINCT substr(ts,1,10) d FROM bars_5m WHERE code=? AND ts>=? AND ts<=? ORDER BY d LIMIT 3",
            )
            .map_err(|e| GameError(e.to_string()))?
            .query_map(params![code, start_ts, end_cap], |r| r.get(0))
            .map_err(|e| GameError(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| GameError(e.to_string()))?;
        let last_day = days.last().cloned().unwrap_or(start_date.clone());
        end_ts = format!("{last_day} 15:00:00");
    }
    let rows: Vec<(String, f64)> = conn
        .prepare("SELECT ts, close FROM bars_5m WHERE code=? AND ts>=? AND ts<=? ORDER BY ts")
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![code, start_ts, end_ts], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;
    Ok(serde_json::json!({
        "code": code, "name": name,
        "start_ts": start_ts, "end_ts": end_ts,
        "bars": rows.iter().map(|(ts, c)| serde_json::json!({"ts": ts, "close": round3(*c)})).collect::<Vec<_>>(),
    }))
}

pub fn game_bars(cfg: &config::Config, game_id: i64, user_id: i64) -> R<Vec<crate::chart::KBar>> {
    let d = game_detail(cfg, game_id, user_id)?;
    let code = d["code"].as_str().unwrap_or("");
    let end_date = d["end_date"].as_str().unwrap_or("");
    let start_date = d["start_date"].as_str().unwrap_or("");
    let rows = crate::chart::day_bars(cfg, code, end_date, 400)
        .map_err(|e| GameError(e.to_string()))?;
    Ok(rows
        .into_iter()
        .filter(|b| b.date.as_str() >= start_date)
        .collect())
}

pub fn game_watch(
    cfg: &config::Config,
    game_id: i64,
    user_id: i64,
    target_user_id: i64,
    period: &str,
    count: i64,
) -> R<serde_json::Value> {
    let d = game_detail(cfg, game_id, user_id)?;
    let my_save_id = d["my_save_id"].as_i64().ok_or_else(|| GameError("你不在这个房间".into()))?;
    let conn = db::open(&cfg.db_path).map_err(|e| GameError(e.to_string()))?;
    let my_ts: String = conn
        .query_row("SELECT current_ts FROM saves WHERE id=?", params![my_save_id], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    let members = d["members"].as_array().cloned().unwrap_or_default();
    let member = members
        .iter()
        .find(|m| m["user_id"].as_i64() == Some(target_user_id))
        .ok_or_else(|| GameError("该玩家不在这局里".into()))?
        .clone();
    let sid = member["save_id"].as_i64().unwrap_or(0);
    let s_ts: String = conn
        .query_row("SELECT current_ts FROM saves WHERE id=?", params![sid], |r| r.get(0))
        .map_err(|e| GameError(e.to_string()))?;
    let cap = s_ts.as_str().min(my_ts.as_str()).to_string();
    let is_me = target_user_id == user_id;
    let snap = if is_me {
        serde_json::to_value(matcher::nav_of(&conn, &cfg.db_path, sid).map_err(|e| GameError(e.to_string()))?)
            .unwrap_or_default()
    } else {
        view_at(cfg, sid, &cap)?
    };

    let code = d["code"].as_str().unwrap_or("").to_string();
    let date = cap[..cap.len().min(10)].to_string();
    let preopen = cap.ends_with("09:30:00");
    let cutoff = if preopen { None } else { Some(cap.as_str()) };
    let bars: Vec<serde_json::Value> = match period {
        "day" => crate::chart::day_bars(cfg, &code, &date, 240)
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        "week" => crate::chart::week_bars(cfg, &code, &date, if count > 0 { count } else { 120 })
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        "m5" => crate::chart::intraday_padded(cfg, &conn, &code, &date, cutoff)
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        "m5d" => crate::chart::day_ticks_multi(cfg, &conn, &code, &date, count.clamp(1, 10), cutoff)
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        "intraday" => crate::chart::intraday_padded(cfg, &conn, &code, &date, cutoff)
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        "intraday5" => crate::chart::intraday_5day(cfg, &conn, &code, &date, 5, cutoff)
            .map_err(|e| GameError(e.to_string()))?
            .into_iter()
            .map(|b| serde_json::to_value(b).unwrap_or_default())
            .collect(),
        _ => return gerr("period 只能是 day/week/m5/m5d/intraday/intraday5"),
    };
    let quote = crate::chart::quote_snapshot(cfg, &conn, &code, &cap)
        .ok()
        .flatten();
    let marks: Vec<serde_json::Value> = conn
        .prepare("SELECT * FROM trades WHERE save_id=? AND ts<=? ORDER BY ts, id")
        .map_err(|e| GameError(e.to_string()))?
        .query_map(params![sid, cap], |r| {
            let amount: f64 = r.get("amount")?;
            let fee: f64 = r.get("fee")?;
            let qty: i64 = r.get("qty")?;
            let side: String = r.get("side")?;
            let eff = if side == "buy" { (amount + fee) / qty as f64 } else { (amount - fee) / qty as f64 };
            Ok(serde_json::json!({
                "ts": r.get::<_, String>("ts")?, "code": r.get::<_, String>("code")?,
                "side": side, "price": r.get::<_, f64>("price")?, "qty": qty,
                "fee": round2(fee), "eff_price": round4(eff),
            }))
        })
        .map_err(|e| GameError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| GameError(e.to_string()))?;

    Ok(serde_json::json!({
        "user_id": target_user_id,
        "username": member["username"],
        "nickname": member["nickname"],
        "avatar": member["avatar"],
        "me": is_me,
        "ts": cap, "their_ts": s_ts, "my_ts": my_ts,
        "ahead_of_me": s_ts > my_ts,
        "capped": s_ts > my_ts,
        "nav": snap["nav"], "pnl": snap["pnl"], "pnl_pct": snap["pnl_pct"],
        "today_pnl": snap["today_pnl"], "today_pnl_pct": snap["today_pnl_pct"],
        "month_pnl": snap["month_pnl"], "month_pnl_pct": snap["month_pnl_pct"],
        "position_pnl": snap["position_pnl"], "position_pnl_pct": snap["position_pnl_pct"],
        "cash": snap["cash"], "positions": snap["positions"],
        "finished": &cap[..cap.len().min(10)] >= d["end_date"].as_str().unwrap_or(""),
        "period": period, "bars": bars, "marks": marks, "quote": quote,
        "code": code, "name": d["name"],
    }))
}
