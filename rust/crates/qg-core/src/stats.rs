//! 涨跌统计：涨跌家数、涨跌停、涨跌榜、成交额榜。
//! 基于当日 5m 最后一根 vs 前一日收盘。单独成模块方便 axum 路由调用。

use crate::config;
use crate::db;
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct StatItem {
    pub code: String,
    pub name: String,
    pub last: f64,
    pub pct: f64,
    pub amount: f64,
    pub limit_up: bool,
    pub limit_down: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoardStats {
    pub date: String,
    pub up: i64,
    pub down: i64,
    pub flat: i64,
    pub limit_up: i64,
    pub limit_down: i64,
    pub total: i64,
    pub gainers: Vec<StatItem>,
    pub losers: Vec<StatItem>,
    pub limit_up_list: Vec<StatItem>,
    pub limit_down_list: Vec<StatItem>,
    pub amount_top: Vec<StatItem>,
}

fn empty(date: &str) -> BoardStats {
    BoardStats {
        date: date.into(),
        up: 0,
        down: 0,
        flat: 0,
        limit_up: 0,
        limit_down: 0,
        total: 0,
        gainers: vec![],
        losers: vec![],
        limit_up_list: vec![],
        limit_down_list: vec![],
        amount_top: vec![],
    }
}

fn round2(x: f64) -> f64 {
    ((x * 100.0).round()) / 100.0
}

/// 逐只取当日最后一根 close/amount，与前一交易日收盘对比统计涨跌。
pub fn board_stats(cfg: &config::Config, date: &str) -> anyhow::Result<BoardStats> {
    let c: Connection = db::open(&cfg.db_path)?;
    let codes: Vec<String> = c
        .prepare("SELECT code FROM symbols WHERE type='stock'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let have: std::collections::HashSet<String> = c
        .prepare("SELECT DISTINCT code FROM bars_5m")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let codes: Vec<String> = codes.into_iter().filter(|x| have.contains(x)).collect();
    if codes.is_empty() {
        return Ok(empty(date));
    }

    // 前一交易日收盘
    let prev_date: Option<String> = {
        let mut stmt =
            c.prepare("SELECT DISTINCT date FROM calendar WHERE date<? ORDER BY date DESC LIMIT 1")?;
        rusqlite::OptionalExtension::optional(stmt.query_row(params![date], |r| r.get::<_, String>(0)))?
    };
    let Some(prev_date) = prev_date else { return Ok(empty(date)) };
    let prev_map: std::collections::HashMap<String, f64> = {
        // 用 ts 等值/范围查询走 idx_bars5_code(code, ts)，
        // 不能对 ts 套 substr()：那样索引失效，全表扫 4 秒
        let mut stmt = c.prepare(
            "SELECT code, close FROM bars_5m WHERE ts>? AND ts<?",
        )?;
        let rows: Vec<(String, f64)> = stmt
            .query_map(params![format!("{prev_date} 14:59:59"), format!("{prev_date} 15:00:01")], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().collect()
    };

    let last_ts: Option<String> = {
        let mut stmt = c.prepare(
            "SELECT MAX(ts) FROM bars_5m WHERE ts>=? AND ts<=?",
        )?;
        rusqlite::OptionalExtension::optional(stmt.query_row(
            params![format!("{date} 00:00:00"), format!("{date} 23:59:59")],
            |r| r.get::<_, Option<String>>(0),
        ))?
        .flatten()
    };
    if last_ts.is_none() { return Ok(empty(date)) }

    let names: std::collections::HashMap<String, String> = {
        let mut stmt = c.prepare("SELECT code, name FROM symbols")?;
        let rows: Vec<(String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(k, v)| (k, v.unwrap_or_default())).collect()
    };

    // 取当日每只的最后一根（同一 tick 共用），并且第 15:00 那根可能不存在，
    // 所以直接按 code 分组取 MAX(ts) 的行最稳。
    let marks = vec!["?"; codes.len()].join(",");
    // 每个 code 当日最后一根：先按 code 分组取 MAX(ts) 再一次 JOIN。
    // 原来写成相关子查询，SQLite 对 200 个 code 各扫一遍范围，2.8 秒。
    let sql = format!(
        "SELECT b.code, b.close, b.amount, b.ts FROM bars_5m b \
         JOIN (SELECT code, MAX(ts) AS mt FROM bars_5m \
               WHERE ts>=? AND ts<=? GROUP BY code) m \
           ON m.code=b.code AND b.ts=m.mt \
         WHERE b.code IN ({marks})"
    );
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(format!("{date} 00:00:00")),
        Box::new(format!("{date} 23:59:59")),
    ];
    for cd in &codes {
        args.push(Box::new(cd.clone()));
    }
    let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
    let mut stmt = c.prepare(&sql)?;
    let rows: Vec<(String, f64, f64, String)> = stmt
        .query_map(refs.as_slice(), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<f64>>(2)?.unwrap_or(0.0), r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;

    // 全天成交额（按 code 汇总）
    let group_sql = format!(
        "SELECT code, SUM(amount) FROM bars_5m WHERE ts>=? AND ts<=? AND code IN ({marks}) GROUP BY code"
    );
    let mut args2: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(format!("{date} 00:00:00")),
        Box::new(format!("{date} 23:59:59")),
    ];
    for cd in &codes {
        args2.push(Box::new(cd.clone()));
    }
    let refs2: Vec<&dyn rusqlite::ToSql> = args2.iter().map(|b| b.as_ref()).collect();
    let amt: std::collections::HashMap<String, f64> = {
        let mut stmt = c.prepare(&group_sql)?;
        let rows: Vec<(String, Option<f64>)> = stmt
            .query_map(refs2.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(k, v)| (k, v.unwrap_or(0.0))).collect()
    };
    let mut up = 0i64;
    let mut down = 0i64;
    let mut flat = 0i64;
    let mut lu = 0i64;
    let mut ld = 0i64;
    let mut items = Vec::new();
    for (code, close, _, _) in rows {
        let Some(&pc) = prev_map.get(&code) else { continue };
        if pc <= 0.0 {
            continue;
        }
        let pct = (close / pc - 1.0) * 100.0;
        let ratio = if code.starts_with("300")
            || code.starts_with("301")
            || code.starts_with("688")
            || code.starts_with("689")
        {
            0.20
        } else {
            0.10
        };
        let limit = round2(pc * (1.0 + ratio));
        let dlimit = round2(pc * (1.0 - ratio));
        let is_lu = close >= limit - 0.011;
        let is_ld = close <= dlimit + 0.011;
        if is_lu {
            lu += 1;
        } else if is_ld {
            ld += 1;
        } else if pct > 0.001 {
            up += 1;
        } else if pct < -0.001 {
            down += 1;
        } else {
            flat += 1;
        }
        items.push(StatItem {
            code: code.clone(),
            name: names.get(&code).cloned().unwrap_or_default(),
            last: round2(close),
            pct: round2(pct),
            amount: amt.get(&code).copied().unwrap_or(0.0),
            limit_up: is_lu,
            limit_down: is_ld,
        });
    }
    items.sort_by(|a, b| b.pct.partial_cmp(&a.pct).unwrap_or(std::cmp::Ordering::Equal));
    let total = items.len() as i64;
    let gainers: Vec<StatItem> = items.iter().take(10).cloned().collect();
    // 取跌幅最大的 10 只（items 已按涨幅降序）
    let losers: Vec<StatItem> = items.iter().rev().take(10).cloned().collect();
    let limit_up_list: Vec<StatItem> = items.iter().filter(|x| x.limit_up).take(30).cloned().collect();
    let limit_down_list: Vec<StatItem> =
        items.iter().filter(|x| x.limit_down).take(30).cloned().collect();
    let mut by_amt: Vec<StatItem> = items.clone();
    by_amt.sort_by(|a, b| b.amount.partial_cmp(&a.amount).unwrap_or(std::cmp::Ordering::Equal));
    let amount_top: Vec<StatItem> = by_amt.into_iter().take(10).collect();

    Ok(BoardStats {
        date: date.into(),
        up,
        down,
        flat,
        limit_up: lu,
        limit_down: ld,
        total,
        gainers,
        losers,
        limit_up_list,
        limit_down_list,
        amount_top,
    })
}
