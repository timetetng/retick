//! 结算报告：收益、回撤、胜率、盈亏比、双基准。

use crate::config;
use crate::db;
use crate::market;
use crate::matcher::{self, round2, TradeError};
use rusqlite::params;

type R<T> = Result<T, TradeError>;

/// 把成交流水重建成「每笔完整买卖」（FIFO）
pub fn rebuild_trades(
    rows: &[TradeRow],
) -> Vec<ClosedTrade> {
    use std::collections::{HashMap, VecDeque};
    let mut books: HashMap<String, VecDeque<[f64; 3]>> = HashMap::new();
    let mut closed = Vec::new();
    for t in rows {
        let code = t.code.clone();
        if t.side == "buy" {
            books.entry(code).or_default().push_back([t.qty as f64, t.price, 0.0]);
        } else {
            let mut remain = t.qty as f64;
            let q = books.entry(code.clone()).or_default();
            while remain > 0.0 {
                let Some(lot) = q.front_mut() else { break };
                let use_qty = remain.min(lot[0]);
                let entry_px = lot[1];
                let pnl = (t.price - entry_px) * use_qty;
                closed.push(ClosedTrade {
                    code: code.clone(),
                    buy_ts: String::new(),
                    sell_ts: t.ts.clone(),
                    buy_price: round3(entry_px),
                    sell_price: round3(t.price),
                    qty: use_qty as i64,
                    pnl: round2(pnl),
                    pnl_pct: if entry_px != 0.0 { round2((t.price / entry_px - 1.0) * 100.0) } else { 0.0 },
                    name: None,
                });
                lot[0] -= use_qty;
                remain -= use_qty;
                if lot[0] == 0.0 {
                    q.pop_front();
                }
            }
        }
    }
    closed
}

#[derive(Debug, Clone)]
pub struct TradeRow {
    pub code: String,
    pub side: String,
    pub price: f64,
    pub qty: i64,
    pub ts: String,
    pub fee: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ClosedTrade {
    pub code: String,
    pub buy_ts: String,
    pub sell_ts: String,
    pub buy_price: f64,
    pub sell_price: f64,
    pub qty: i64,
    pub pnl: f64,
    pub pnl_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

fn round3(x: f64) -> f64 {
    crate::matcher::round_at(x, 3)
}

pub fn max_drawdown(navs: &[f64]) -> f64 {
    let mut peak = f64::NEG_INFINITY;
    let mut mdd = 0.0f64;
    for &v in navs {
        if v > peak {
            peak = v;
        }
        if peak > 0.0 {
            mdd = mdd.max((peak - v) / peak);
        }
    }
    mdd
}

#[derive(Debug, serde::Serialize)]
pub struct BenchPoint {
    pub date: String,
    pub value: f64,
}

#[derive(Debug, serde::Serialize, Default)]
pub struct Bench {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hs300: Option<Vec<BenchPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equal: Option<Vec<BenchPoint>>,
}

pub fn bench_series(cfg: &config::Config, start: &str, end: &str) -> R<Bench> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let mut out = Bench::default();
    // 510300 日线
    let mut stmt = conn
        .prepare("SELECT date, close FROM bars_daily WHERE code='510300' AND date>=? AND date<=? ORDER BY date")
        .map_err(|e| TradeError(e.to_string()))?;
    let rows: Vec<(String, f64)> = stmt
        .query_map(params![start, end], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    if let Some(&(_, base)) = rows.first() {
        if base != 0.0 {
            out.hs300 = Some(
                rows.iter()
                    .map(|(d, c)| BenchPoint { date: d.clone(), value: round6(c / base) })
                    .collect(),
            );
        }
    }
    drop(stmt);
    // 全股票等权日线：每日平均涨跌幅累乘
    let mut stmt = conn
        .prepare(
            "SELECT date, AVG(pct) FROM (
               SELECT date, (close / LAG(close) OVER (PARTITION BY code ORDER BY date) - 1) pct
               FROM bars_daily WHERE date>=? AND date<=?) GROUP BY date ORDER BY date",
        )
        .map_err(|e| TradeError(e.to_string()))?;
    let rows: Vec<(String, Option<f64>)> = stmt
        .query_map(params![start, end], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    if !rows.is_empty() {
        let mut v = 1.0f64;
        let mut series = Vec::new();
        for (d, pct) in rows {
            if let Some(p) = pct {
                v *= 1.0 + p;
            }
            series.push(BenchPoint { date: d, value: round6(v) });
        }
        out.equal = Some(series);
    }
    Ok(out)
}

fn round6(x: f64) -> f64 {
    ((x * 1_000_000.0).round()) / 1_000_000.0
}

#[derive(Debug, serde::Serialize)]
pub struct SaveBrief {
    pub id: i64,
    pub name: String,
    pub start: String,
    pub current: String,
    pub status: String,
}

#[derive(Debug, serde::Serialize)]
pub struct Summary {
    pub initial_cash: f64,
    pub nav: f64,
    pub total_return: f64,
    pub annual_return: f64,
    pub max_drawdown: f64,
    pub trade_count: usize,
    pub win_rate: f64,
    pub profit_loss_ratio: f64,
    pub total_fee: f64,
    pub days: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct NavPoint {
    pub ts: String,
    pub nav: f64,
}

#[derive(Debug, serde::Serialize)]
pub struct Report {
    pub save: SaveBrief,
    pub summary: Summary,
    pub nav_series: Vec<NavPoint>,
    pub bench: Bench,
    pub closed_trades: Vec<ClosedTrade>,
}

pub fn build_report(cfg: &config::Config, save_id: i64) -> R<Report> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id)?;
    let snap = matcher::nav_of(&conn, &cfg.db_path, save_id)?;

    let mut stmt = conn
        .prepare("SELECT ts, nav FROM nav_history WHERE save_id=? ORDER BY ts")
        .map_err(|e| TradeError(e.to_string()))?;
    let navs: Vec<(String, f64)> = stmt
        .query_map(params![save_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    drop(stmt);
    let mut stmt = conn
        .prepare("SELECT code, side, price, qty, ts, fee FROM trades WHERE save_id=? ORDER BY ts, id")
        .map_err(|e| TradeError(e.to_string()))?;
    let trades: Vec<TradeRow> = stmt
        .query_map(params![save_id], |r| {
            Ok(TradeRow {
                code: r.get(0)?,
                side: r.get(1)?,
                price: r.get(2)?,
                qty: r.get(3)?,
                ts: r.get(4)?,
                fee: r.get(5)?,
            })
        })
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    drop(stmt);

    let mut nav_points: Vec<NavPoint> = navs
        .iter()
        .map(|(ts, nav)| NavPoint { ts: ts.clone(), nav: round2(*nav) })
        .collect();
    let start = &save.start_ts;
    if nav_points.is_empty()
        || nav_points[0].ts.get(..10).unwrap_or("") > start.get(..10).unwrap_or("")
    {
        nav_points.insert(0, NavPoint { ts: start.clone(), nav: round2(save.initial_cash) });
    }
    if nav_points.last().map(|p| p.ts.as_str()) != Some(save.current_ts.as_str()) {
        nav_points.push(NavPoint { ts: save.current_ts.clone(), nav: snap.nav });
    }
    let nav_list: Vec<f64> = nav_points.iter().map(|p| p.nav).collect();
    let initial = save.initial_cash;
    let total_ret = snap.nav / initial - 1.0;

    let start_day = &start[..start.len().min(10)];
    let cur_day = &save.current_ts[..save.current_ts.len().min(10)];
    let days_raw: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT date) FROM calendar WHERE date>=? AND date<=?",
            params![start_day, cur_day],
            |r| r.get(0),
        )
        .map_err(|e| TradeError(e.to_string()))?;
    let days = days_raw.max(1);
    let years = days as f64 / 244.0;
    let annual = if years > 0.0 && total_ret > -1.0 {
        (1.0 + total_ret).powf(1.0 / years) - 1.0
    } else {
        0.0
    };

    let mut closed = rebuild_trades(&trades);
    let wins: Vec<&ClosedTrade> = closed.iter().filter(|c| c.pnl > 0.0).collect();
    let losses: Vec<&ClosedTrade> = closed.iter().filter(|c| c.pnl <= 0.0).collect();
    let win_rate = if closed.is_empty() { 0.0 } else { wins.len() as f64 / closed.len() as f64 };
    let avg_win = if wins.is_empty() {
        0.0
    } else {
        wins.iter().map(|c| c.pnl).sum::<f64>() / wins.len() as f64
    };
    let avg_loss = if losses.is_empty() {
        0.0
    } else {
        (losses.iter().map(|c| c.pnl).sum::<f64>() / losses.len() as f64).abs()
    };
    let profit_ratio = if avg_loss > 0.0 { avg_win / avg_loss } else { 0.0 };
    let total_fee: f64 = trades.iter().map(|t| t.fee).sum();
    for c in closed.iter_mut() {
        c.name = market::symbol_of(&cfg.db_path, &c.code)
            .ok()
            .flatten()
            .and_then(|s| s.name);
    }
    closed.sort_by(|a, b| b.sell_ts.cmp(&a.sell_ts));
    closed.truncate(500);

    let bench = bench_series(cfg, start_day, cur_day)?;

    Ok(Report {
        save: SaveBrief {
            id: save_id,
            name: save.name.clone(),
            start: start_day.to_string(),
            current: cur_day.to_string(),
            status: save.status.clone(),
        },
        summary: Summary {
            initial_cash: initial,
            nav: snap.nav,
            total_return: round2(total_ret * 100.0),
            annual_return: round2(annual * 100.0),
            max_drawdown: round2(max_drawdown(&nav_list) * 100.0),
            trade_count: closed.len(),
            win_rate: round2(win_rate * 100.0),
            profit_loss_ratio: round2(profit_ratio),
            total_fee: round2(total_fee),
            days,
        },
        nav_series: nav_points,
        bench,
        closed_trades: closed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(code: &str, side: &str, price: f64, qty: i64, ts: &str) -> TradeRow {
        TradeRow { code: code.into(), side: side.into(), price, qty, ts: ts.into(), fee: 0.0 }
    }

    #[test]
    fn fifo_pairs() {
        let rows = vec![
            t("A", "buy", 10.0, 100, "1"),
            t("A", "buy", 12.0, 100, "2"),
            t("A", "sell", 15.0, 150, "3"),
        ];
        let closed = rebuild_trades(&rows);
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0].qty, 100);
        assert!((closed[0].pnl - 500.0).abs() < 1e-6);
        assert_eq!(closed[1].qty, 50);
        assert!((closed[1].pnl - 150.0).abs() < 1e-6);
    }

    #[test]
    fn mdd() {
        let navs = [100.0, 120.0, 90.0, 110.0];
        assert!((max_drawdown(&navs) - 0.25).abs() < 1e-9);
    }
}
