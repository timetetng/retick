//! tick 撮合引擎：一根 5 分钟 K 线 = 一个 tick。
//!
//! 一根 5 分钟 K = 一个 tick。规则：
//! - 限价买：委托价 >= bar.low 才成，成交价 min(委托价, bar.open)
//! - 限价卖：委托价 <= bar.high 才成，成交价 max(委托价, bar.open)
//! - 市价单：该根 open 成交，受涨跌停约束
//! - 止损卖：bar.low <= 触发价即触发；跳空低开按 open 成交
//! - 单根内 high/low 顺序不可知；同一根内同一张单最多成交一次
//! - 单笔不超过本根成交额的 10%；整手；严格 T+1；涨跌停、停牌、一字板

use crate::config;
use crate::fees::{calc_fees, limit_prices, limit_ratio, q2};
use crate::market;
use crate::{db, Config};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub struct TradeError(pub String);
impl std::fmt::Display for TradeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for TradeError {}

pub type TRes<T> = std::result::Result<T, TradeError>;

fn terr<T>(msg: impl Into<String>) -> TRes<T> {
    Err(TradeError(msg.into()))
}

/// 秒级本地时间戳，号段格式 `YYYY-MM-DDTHH:MM:SS`
pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// 按十进制正确舍入到 nd 位小数（half-to-even）。
///
/// 不能写成 `floor(x * 10^nd + 0.5)`：缩放会引入误差，
/// 例如 39.7915 * 1000 == 39791.499999999996，会舍成 39.792；
/// 而按真实值正确舍入应是 39.791。
/// `format!("{:.*}")` 走的是正确舍入，再解析回 f64 即可。
fn fmt_round(x: f64, nd: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let s = format!("{:.*}", nd.max(0) as usize, x);
    let v: f64 = s.parse().unwrap_or(x);
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

/// 舍入到 2 位小数（金额、涨跌幅用）
pub fn round2(x: f64) -> f64 {
    fmt_round(x, 2)
}

// ---------------- 存档 ----------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct Save {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub start_ts: String,
    pub current_ts: String,
    pub initial_cash: f64,
    pub cash: f64,
    pub frozen_cash: f64,
    pub status: String,
    pub settled_at: Option<String>,
    pub created_at: String,
    pub game_id: Option<i64>,
    pub end_date: Option<String>,
}

fn read_save(r: &rusqlite::Row) -> rusqlite::Result<Save> {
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

pub fn get_save(conn: &Connection, save_id: i64) -> TRes<Save> {
    match conn
        .query_row("SELECT * FROM saves WHERE id=?", params![save_id], read_save)
        .optional()
    {
        Ok(Some(s)) => Ok(s),
        Ok(None) => terr("存档不存在"),
        Err(e) => terr(format!("读存档失败：{e}")),
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Position {
    pub save_id: i64,
    pub code: String,
    pub qty: i64,
    pub avail_qty: i64,
    pub cost: f64,
    pub updated_ts: String,
}

fn read_pos(r: &rusqlite::Row) -> rusqlite::Result<Position> {
    Ok(Position {
        save_id: r.get(0)?,
        code: r.get(1)?,
        qty: r.get(2)?,
        avail_qty: r.get(3)?,
        cost: r.get(4)?,
        updated_ts: r.get(5)?,
    })
}

pub fn open_positions(conn: &Connection, save_id: i64) -> TRes<Vec<Position>> {
    let mut stmt = conn
        .prepare("SELECT * FROM positions WHERE save_id=? AND qty>0 ORDER BY code")
        .map_err(|e| TradeError(e.to_string()))?;
    let rows = stmt.query_map(params![save_id], read_pos).map_err(|e| TradeError(e.to_string()))?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| TradeError(e.to_string()))
}

fn get_position(conn: &Connection, save_id: i64, code: &str) -> TRes<Option<Position>> {
    conn.query_row(
        "SELECT * FROM positions WHERE save_id=? AND code=?",
        params![save_id, code],
        read_pos,
    )
    .optional()
    .map_err(|e| TradeError(e.to_string()))
}

fn upsert_position(
    conn: &Connection,
    save_id: i64,
    code: &str,
    dqty: i64,
    cost: f64,
    ts: &str,
    avail_delta: Option<i64>,
) -> TRes<()> {
    let row = get_position(conn, save_id, code)?;
    let Some(row) = row else {
        let avail = avail_delta.unwrap_or(dqty).max(0);
        conn.execute(
            "INSERT INTO positions(save_id,code,qty,avail_qty,cost,updated_ts) VALUES(?,?,?,?,?,?)",
            params![save_id, code, dqty, avail, cost, ts],
        )
        .map_err(|e| TradeError(e.to_string()))?;
        return Ok(());
    };
    let qty = row.qty + dqty;
    let avail = row.avail_qty + avail_delta.unwrap_or(dqty);
    let mut new_cost = row.cost;
    if dqty > 0 {
        let total_cost = new_cost * row.qty as f64 + cost * dqty as f64;
        new_cost = if qty > 0 { total_cost / qty as f64 } else { 0.0 };
    }
    if qty <= 0 {
        conn.execute("DELETE FROM positions WHERE save_id=? AND code=?", params![save_id, code])
            .map_err(|e| TradeError(e.to_string()))?;
        return Ok(());
    }
    let new_cost = round_at(new_cost, 4);
    conn.execute(
        "UPDATE positions SET qty=?, avail_qty=?, cost=?, updated_ts=? WHERE save_id=? AND code=?",
        params![qty, avail.max(0).min(qty), new_cost, ts, save_id, code],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}

/// 舍入到 nd 位小数（持仓成本等）
pub fn round_at(x: f64, nd: i32) -> f64 {
    fmt_round(x, nd)
}

// ---------------- 行情辅助 ----------------

pub fn bar_limits(
    conn: &Connection,
    db_path: &str,
    code: &str,
    date: &str,
    board: Option<&str>,
) -> TRes<(Option<f64>, Option<f64>)> {
    let _ = conn;
    let prev = market::prev_close(db_path, code, date).map_err(|e| TradeError(e.to_string()))?;
    match prev {
        None => Ok((None, None)),
        Some(p) => {
            let (lo, hi) = limit_prices(p, limit_ratio(code, board));
            Ok((Some(lo), Some(hi)))
        }
    }
}

pub fn first_date(conn: &Connection, save: &Save) -> TRes<Option<String>> {
    conn.query_row(
        "SELECT date FROM calendar WHERE ts>? ORDER BY ts LIMIT 1",
        params![save.start_ts],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(|e| TradeError(e.to_string()))
}

fn pool_ok(conn: &Connection, db_path: &str, save: &Save, code: &str) -> TRes<bool> {
    if save.game_id.is_some() {
        return Ok(true);
    }
    let Some(first) = first_date(conn, save)? else {
        return Ok(false);
    };
    let px = market::close_on(db_path, code, &first).map_err(|e| TradeError(e.to_string()))?;
    Ok(matches!(px, Some(p) if p > 0.0 && p <= config::POOL_MAX_PRICE))
}

// ---------------- 下单 ----------------

pub const TRIGGER_KINDS: [&str; 4] = ["price_ge", "price_le", "pct_ge", "pct_le"];

fn trigger_hit(kind: &str, value: f64, high: f64, low: f64, prev_close: Option<f64>) -> bool {
    match kind {
        "price_ge" => high >= value - 1e-9,
        "price_le" => low <= value + 1e-9,
        "pct_ge" | "pct_le" => {
            let Some(pc) = prev_close else { return false };
            if pc <= 0.0 {
                return false;
            }
            let pct = value / 100.0;
            if kind == "pct_ge" {
                high >= pc * (1.0 + pct) - 1e-9
            } else {
                low <= pc * (1.0 + pct) + 1e-9
            }
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Default)]
pub struct OrderReq {
    pub code: String,
    pub side: String,
    pub order_type: String,
    pub price: Option<f64>,
    pub qty: i64,
    pub trigger_kind: Option<String>,
    pub trigger_value: Option<f64>,
    pub exec_kind: Option<String>,
    pub exec_price: Option<f64>,
}

#[derive(Debug, serde::Serialize)]
pub struct PlaceResult {
    pub order_id: i64,
    pub frozen: f64,
}

pub fn place_order(cfg: &Config, save_id: i64, req: OrderReq) -> TRes<PlaceResult> {
    let mut conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let save = get_save(&conn, save_id)?;
    if save.status != "active" {
        return terr("存档已结算");
    }
    let side = req.side.to_lowercase();
    let order_type = req.order_type.to_lowercase();
    if side != "buy" && side != "sell" {
        return terr("side 只能是 buy/sell");
    }
    if !["limit", "market", "stop", "profit", "trigger"].contains(&order_type.as_str()) {
        return terr("order_type 只能是 limit/market/stop/profit/trigger");
    }
    if (order_type == "stop" || order_type == "profit") && side != "sell" {
        return terr("止损/止盈单只能是卖出");
    }
    if order_type == "profit" && req.price.is_none() {
        return terr("止盈单必须给触发价");
    }

    let mut price = req.price;
    let trigger_kind = req.trigger_kind.clone();
    let mut trigger_value = req.trigger_value;
    let mut exec_kind = req.exec_kind.clone();
    let exec_price = req.exec_price;

    if order_type == "trigger" {
        let ek = exec_kind.clone().unwrap_or_else(|| "market".into()).to_lowercase();
        exec_kind = Some(ek.clone());
        let tk = trigger_kind.clone().unwrap_or_default();
        if !TRIGGER_KINDS.contains(&tk.as_str()) {
            return terr("trigger_kind 只能是 price_ge/price_le/pct_ge/pct_le");
        }
        let tv = match trigger_value {
            Some(v) if v > 0.0 => v,
            _ => return terr("条件单必须给触发值"),
        };
        if ek != "market" && ek != "limit" {
            return terr("exec_kind 只能是 market/limit");
        }
        if ek == "limit" && !matches!(exec_price, Some(p) if p > 0.0) {
            return terr("限价执行必须给执行价");
        }
        if (tk == "pct_ge" || tk == "pct_le") && tv > 50.0 {
            return terr("百分比触发值过大");
        }
        trigger_value = Some(tv);
    }
    if req.qty <= 0 || req.qty % config::LOT_SIZE != 0 {
        return terr(format!("数量必须是 {} 的整数倍", config::LOT_SIZE));
    }

    let sym = market::symbol_of(&cfg.db_path, &req.code).map_err(|e| TradeError(e.to_string()))?;
    let Some(sym) = sym else { return terr("标的不存在") };
    if sym.r#type.as_deref() != Some("stock") {
        return terr("只支持股票（ETF 不开放交易）");
    }

    let ts = save.current_ts.clone();
    let date = ts[..10].to_string();

    if !pool_ok(&conn, &cfg.db_path, &save, &req.code)? {
        return terr("该股票不在本局可交易池（开局日收盘价 > 500 元）");
    }
    let bar = market::bars_5m_at(&cfg.db_path, &req.code, &ts).map_err(|e| TradeError(e.to_string()))?;
    let preopen = bar.is_none() && ts.ends_with("09:30:00");
    if bar.is_none() && !preopen {
        return terr("当前 tick 该标的无行情（停牌或数据缺失）");
    }
    if preopen && order_type == "market" {
        return terr("开盘前只能挂限价单/止损单");
    }

    if order_type == "limit" || order_type == "profit" {
        match price {
            Some(p) if p > 0.0 => price = Some(q2(p)),
            _ => return terr("必须给价格"),
        }
    }
    if order_type == "limit" && !preopen {
        let (lo, hi) = bar_limits(&conn, &cfg.db_path, &req.code, &date, sym.board.as_deref())?;
        if let (Some(lo), Some(hi), Some(p)) = (lo, hi, price) {
            if p > hi + 1e-6 || p < lo - 1e-6 {
                return terr(format!("委托价超出涨跌停范围 [{lo}, {hi}]"));
            }
        }
    }

    let tx = conn.transaction().map_err(|e| TradeError(e.to_string()))?;
    let pos = get_position(&tx, save_id, &req.code)?;
    let avail = pos.as_ref().map(|p| p.avail_qty).unwrap_or(0);
    if side == "sell" {
        if order_type == "trigger" {
            let total = pos.as_ref().map(|p| p.qty).unwrap_or(0);
            if req.qty > total {
                return terr(format!("卖出数量超过持仓（{total} 股）"));
            }
        } else if req.qty > avail {
            let total = pos.as_ref().map(|p| p.qty).unwrap_or(0);
            let extra = if total > avail { "，今日买入部分 T+1 次日才可卖" } else { "" };
            return terr(format!("可卖数量不足：可卖 {avail} 股（持仓 {total}{extra}）"));
        }
    }

    // 冻结估算价
    let mut frozen = 0.0f64;
    let mut ref_px: Option<f64> = None;
    if order_type == "limit" {
        ref_px = price;
    } else if order_type == "trigger" {
        let mut cands: Vec<f64> = Vec::new();
        let tk = trigger_kind.clone().unwrap_or_default();
        let tv = trigger_value.unwrap_or(0.0);
        if tk == "price_ge" || tk == "price_le" {
            cands.push(tv);
        } else if let Ok(Some(pc)) = market::prev_close(&cfg.db_path, &req.code, &date) {
            cands.push(pc * (1.0 + tv / 100.0));
        }
        if let (Some("limit"), Some(ep)) = (exec_kind.as_deref(), exec_price) {
            cands.push(ep);
        }
        if let Some(bar0) = market::bars_5m_at(&cfg.db_path, &req.code, &ts).map_err(|e| TradeError(e.to_string()))? {
            cands.push(bar0.close);
        }
        ref_px = cands.into_iter().fold(None, |acc: Option<f64>, x| Some(acc.map_or(x, |a| a.max(x))));
    }

    if side == "buy" {
        if let Some(rp) = ref_px {
            let need = q2(rp * req.qty as f64);
            let est = calc_fees("buy", need).total;
            frozen = q2(need + est);
            let free = save.cash;
            if frozen > free + 1e-6 {
                return terr(format!("可用资金不足（需约 {frozen:.2}，可用 {free:.2}）"));
            }
            tx.execute(
                "UPDATE saves SET frozen_cash=?, cash=? WHERE id=?",
                params![q2(save.frozen_cash + frozen), q2(save.cash - frozen), save_id],
            )
            .map_err(|e| TradeError(e.to_string()))?;
        } else if save.cash < 1.0 {
            return terr("可用资金不足");
        }
    }

    let now = now_iso();
    tx.execute(
        "INSERT INTO orders(save_id,code,side,order_type,price,qty,trigger_kind,\
         trigger_value,exec_kind,exec_price,status,created_ts,updated_ts) \
         VALUES(?,?,?,?,?,?,?,?,?,?, 'open', ?, ?)",
        params![
            save_id,
            req.code,
            side,
            order_type,
            if ["limit", "stop", "profit"].contains(&order_type.as_str()) { price } else { None },
            req.qty,
            if order_type == "trigger" { trigger_kind.clone() } else { None },
            if order_type == "trigger" { trigger_value } else { None },
            if order_type == "trigger" { exec_kind.clone() } else { None },
            if order_type == "trigger" { exec_price } else { None },
            now,
            now
        ],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    let oid = tx.last_insert_rowid();
    tx.commit().map_err(|e| TradeError(e.to_string()))?;
    Ok(PlaceResult { order_id: oid, frozen })
}

// ---------------- 撤单 ----------------

pub fn cancel_order(cfg: &Config, save_id: i64, order_id: i64) -> TRes<()> {
    let conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let row: Option<Order> = conn
        .query_row("SELECT * FROM orders WHERE id=? AND save_id=?", params![order_id, save_id], read_order)
        .optional()
        .map_err(|e| TradeError(e.to_string()))?;
    let Some(o) = row else { return terr("委托不存在") };
    if o.status != "open" {
        return terr("委托已结束，无法撤单");
    }
    let remaining = o.qty - o.filled_qty;
    if o.side == "buy" && remaining > 0 {
        let mut ref_px = 0.0f64;
        if let Some(p) = o.price {
            ref_px = p;
        } else if o.order_type == "trigger" {
            let mut cands: Vec<f64> = Vec::new();
            if let (Some(k), Some(tv)) = (o.trigger_kind.as_deref(), o.trigger_value) {
                if k == "price_ge" || k == "price_le" {
                    cands.push(tv);
                } else {
                    let created_date = &o.created_ts[..10.min(o.created_ts.len())];
                    if let Ok(Some(pc)) = market::prev_close(&cfg.db_path, &o.code, created_date) {
                        cands.push(pc * (1.0 + tv / 100.0));
                    }
                }
            }
            if let (Some("limit"), Some(ep)) = (o.exec_kind.as_deref(), o.exec_price) {
                cands.push(ep);
            }
            ref_px = cands.into_iter().fold(0.0f64, f64::max);
        }
        if ref_px > 0.0 {
            let need = q2(ref_px * remaining as f64);
            let mut release = q2(need + calc_fees("buy", need).total);
            let (cash, frozen_cash): (f64, f64) = conn
                .query_row("SELECT cash, frozen_cash FROM saves WHERE id=?", params![save_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(|e| TradeError(e.to_string()))?;
            release = release.min(frozen_cash);
            conn.execute(
                "UPDATE saves SET frozen_cash=?, cash=? WHERE id=?",
                params![q2(frozen_cash - release), q2(cash + release), save_id],
            )
            .map_err(|e| TradeError(e.to_string()))?;
        }
    }
    conn.execute(
        "UPDATE orders SET status='cancelled', updated_ts=? WHERE id=?",
        params![now_iso(), order_id],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}

// ---------------- 订单结构 ----------------

#[derive(Debug, Clone)]
pub struct Order {
    pub id: i64,
    pub save_id: i64,
    pub code: String,
    pub side: String,
    pub order_type: String,
    pub price: Option<f64>,
    pub trigger_kind: Option<String>,
    pub trigger_value: Option<f64>,
    pub exec_kind: Option<String>,
    pub exec_price: Option<f64>,
    pub qty: i64,
    pub filled_qty: i64,
    pub filled_amount: f64,
    pub fee: f64,
    pub status: String,
    pub reject_reason: Option<String>,
    pub created_ts: String,
    pub updated_ts: String,
}

fn read_order(r: &rusqlite::Row) -> rusqlite::Result<Order> {
    Ok(Order {
        id: r.get("id")?,
        save_id: r.get("save_id")?,
        code: r.get("code")?,
        side: r.get("side")?,
        order_type: r.get("order_type")?,
        price: r.get("price")?,
        trigger_kind: r.get("trigger_kind")?,
        trigger_value: r.get("trigger_value")?,
        exec_kind: r.get("exec_kind")?,
        exec_price: r.get("exec_price")?,
        qty: r.get("qty")?,
        filled_qty: r.get("filled_qty")?,
        filled_amount: r.get("filled_amount")?,
        fee: r.get("fee")?,
        status: r.get("status")?,
        reject_reason: r.get("reject_reason")?,
        created_ts: r.get("created_ts")?,
        updated_ts: r.get("updated_ts")?,
    })
}

// ---------------- 成交 ----------------

/// 成交结果：status + 实际成交股数
struct FillOutcome {
    status: &'static str,
    qty: i64,
}

fn fill(
    tx: &Transaction,
    save: &mut Save,
    o: &Order,
    price: f64,
    mut qty: i64,
    ts: &str,
) -> TRes<FillOutcome> {
    let code = &o.code;
    let side = &o.side;
    let mut amount = q2(price * qty as f64);
    let mut fee = calc_fees(side, amount).total;
    let save_id = save.id;
    let mut cash = save.cash;
    let mut frozen = save.frozen_cash;
    let mut shrunk = false;

    if side == "buy" {
        let mut need = q2(amount + fee);
        if let Some(op) = o.price {
            let ref_amt = q2(op * qty as f64);
            let mut rel = q2(ref_amt + calc_fees("buy", ref_amt).total);
            rel = rel.min(frozen);
            frozen = q2((frozen - rel).max(0.0));
            cash = q2(cash + rel - need);
        } else {
            let avail = q2(cash);
            if need > avail + 1e-9 {
                // 市价单缩量到能买的最大整手
                let mut lo = 0i64;
                let mut hi = qty / 100;
                let mut best = 0i64;
                while lo <= hi {
                    let mid = (lo + hi) / 2;
                    let q = mid * 100;
                    let amt = q2(price * q as f64);
                    let tot = q2(amt + calc_fees("buy", amt).total);
                    if q > 0 && tot <= avail + 1e-9 {
                        best = q;
                        lo = mid + 1;
                    } else {
                        hi = mid - 1;
                    }
                }
                if best <= 0 {
                    tx.execute(
                        "UPDATE orders SET status='rejected', reject_reason=?, updated_ts=? WHERE id=?",
                        params!["可用资金不足一手", now_iso(), o.id],
                    )
                    .map_err(|e| TradeError(e.to_string()))?;
                    return Ok(FillOutcome { status: "rejected", qty: 0 });
                }
                qty = best;
                amount = q2(price * qty as f64);
                fee = calc_fees("buy", amount).total;
                need = q2(amount + fee);
                shrunk = true;
            }
            cash = q2(cash - need);
        }
        if cash < -0.01 {
            tx.execute(
                "UPDATE orders SET status='rejected', reject_reason=?, updated_ts=? WHERE id=?",
                params!["成交时资金不足", now_iso(), o.id],
            )
            .map_err(|e| TradeError(e.to_string()))?;
            tx.execute("UPDATE saves SET frozen_cash=? WHERE id=?", params![frozen, save_id])
                .map_err(|e| TradeError(e.to_string()))?;
            save.frozen_cash = frozen;
            return Ok(FillOutcome { status: "rejected", qty: 0 });
        }
        let eff_cost = if qty > 0 { (amount + fee) / qty as f64 } else { price };
        upsert_position(tx, save_id, code, qty, eff_cost, ts, Some(0))?;
    } else {
        let pos = get_position(tx, save_id, code)?;
        let avail = pos.as_ref().map(|p| p.avail_qty).unwrap_or(0);
        if qty > avail {
            qty = avail;
            amount = q2(price * qty as f64);
            fee = calc_fees("sell", amount).total;
            if qty <= 0 {
                tx.execute(
                    "UPDATE orders SET status='rejected', reject_reason=?, updated_ts=? WHERE id=?",
                    params!["无可卖数量", now_iso(), o.id],
                )
                .map_err(|e| TradeError(e.to_string()))?;
                return Ok(FillOutcome { status: "rejected", qty: 0 });
            }
        }
        cash = q2(cash + amount - fee);
        upsert_position(tx, save_id, code, -qty, price, ts, Some(-qty))?;
    }

    tx.execute(
        "UPDATE saves SET cash=?, frozen_cash=? WHERE id=?",
        params![cash, frozen, save_id],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    save.cash = cash;
    save.frozen_cash = frozen;

    let filled_qty = o.filled_qty + qty;
    let filled_amount = q2(o.filled_amount + amount);
    let total_fee = q2(o.fee + fee);
    let mut status = if filled_qty >= o.qty { "filled" } else { "open" };
    if shrunk {
        status = "filled";
    }
    tx.execute(
        "UPDATE orders SET filled_qty=?, filled_amount=?, fee=?, status=?, updated_ts=? WHERE id=?",
        params![filled_qty, filled_amount, total_fee, status, now_iso(), o.id],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    if shrunk {
        tx.execute(
            "UPDATE orders SET reject_reason=? WHERE id=?",
            params!["资金不足，已按可用资金缩量成交", o.id],
        )
        .map_err(|e| TradeError(e.to_string()))?;
    }
    tx.execute(
        "INSERT INTO trades(save_id,order_id,code,side,price,qty,amount,fee,ts) \
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![save_id, o.id, code, side, price, qty, amount, fee, ts],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(FillOutcome { status, qty })
}

fn volume_cap(bar: &market::Bar, qty: i64) -> i64 {
    let amount_cap = bar.amount * config::MAX_TURNOVER_RATIO;
    let px = bar.close;
    if px <= 0.0 || amount_cap <= 0.0 {
        return qty;
    }
    let shares = (amount_cap / px) as i64;
    let shares = (shares / config::LOT_SIZE) * config::LOT_SIZE;
    if shares > 0 { qty.min(shares) } else { 0 }
}

// ---------------- 推进 ----------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct Fill {
    pub order_id: i64,
    pub code: String,
    pub side: String,
    pub price: f64,
    pub qty: i64,
    pub reason: String,
}

#[derive(Debug, serde::Serialize)]
pub struct AdvanceResult {
    pub ts: String,
    pub fills: Vec<Fill>,
    pub nav: Nav,
    /// 已走到存档设定的结束日（本根不再推进）
    #[serde(default)]
    pub done: bool,
    /// 走到结束日并已自动结算
    #[serde(default)]
    pub settled: bool,
}

pub fn next_tick(conn: &Connection, ts: &str) -> TRes<Option<String>> {
    conn.query_row("SELECT ts FROM calendar WHERE ts>? ORDER BY ts LIMIT 1", params![ts], |r| {
        r.get::<_, String>(0)
    })
    .optional()
    .map_err(|e| TradeError(e.to_string()))
}

fn is_last_bar(conn: &Connection, date: &str, ts: &str) -> TRes<bool> {
    let last: Option<String> = conn
        .query_row(
            "SELECT ts FROM calendar WHERE date=? ORDER BY ts DESC LIMIT 1",
            params![date],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| TradeError(e.to_string()))?;
    Ok(last.as_deref() == Some(ts))
}

fn record_nav(tx: &Transaction, save_id: i64, ts: &str) -> TRes<()> {
    let (cash, frozen_cash): (f64, f64) = tx
        .query_row("SELECT cash, frozen_cash FROM saves WHERE id=?", params![save_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|e| TradeError(e.to_string()))?;
    let mut stmt = tx
        .prepare("SELECT code, qty FROM positions WHERE save_id=? AND qty>0")
        .map_err(|e| TradeError(e.to_string()))?;
    let poss: Vec<(String, i64)> = stmt
        .query_map(params![save_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    drop(stmt);
    let mut mv = 0.0f64;
    for (code, qty) in poss {
        let close: Option<f64> = tx
            .query_row(
                "SELECT close FROM bars_5m WHERE code=? AND ts<=? ORDER BY ts DESC LIMIT 1",
                params![code, ts],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| TradeError(e.to_string()))?;
        if let Some(c) = close {
            mv += c * qty as f64;
        }
    }
    let nav = cash + frozen_cash + mv;
    tx.execute(
        "INSERT OR REPLACE INTO nav_history(save_id,ts,nav,cash,market_value) VALUES(?,?,?,?,?)",
        params![save_id, ts, round2(nav), round2(cash), round2(mv)],
    )
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(())
}

pub fn advance(cfg: &Config, save_id: i64) -> TRes<AdvanceResult> {
    let mut conn = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let save0 = get_save(&conn, save_id)?;
    if save0.status != "active" {
        return terr("存档已结算");
    }
    let cur_ts = save0.current_ts.clone();
    // 存档设了结束日：再往前一根就要越过结束日 → 直接收尾结算
    if let Some(ed) = save0.end_date.as_deref() {
        let beyond = match next_tick(&conn, &cur_ts)? {
            None => true,
            Some(n) => &n[..n.len().min(10)] > ed,
        };
        if beyond {
            conn.execute(
                "UPDATE saves SET status='settled', settled_at=datetime('now') WHERE id=? AND status='active'",
                params![save_id],
            )
            .map_err(|e| TradeError(e.to_string()))?;
            let nav = nav_of(&conn, &cfg.db_path, save_id)?;
            return Ok(AdvanceResult { ts: cur_ts, fills: Vec::new(), nav, done: true, settled: true });
        }
    }
    let Some(nxt) = next_tick(&conn, &cur_ts)? else {
        return terr("已经到数据末尾");
    };
    let (date, idx) = market::calendar_row(&cfg.db_path, &nxt)
        .map_err(|e| TradeError(e.to_string()))?
        .unwrap_or_else(|| (nxt[..10].to_string(), 0));

    let tx = conn.transaction().map_err(|e| TradeError(e.to_string()))?;
    let mut save = get_save(&tx, save_id)?;

    if cur_ts[..10] != date {
        tx.execute(
            "UPDATE positions SET avail_qty=qty, updated_ts=? WHERE save_id=?",
            params![now_iso(), save_id],
        )
        .map_err(|e| TradeError(e.to_string()))?;
    }

    let mut stmt = tx
        .prepare("SELECT * FROM orders WHERE save_id=? AND status='open' ORDER BY id")
        .map_err(|e| TradeError(e.to_string()))?;
    let mut orders: Vec<Order> = stmt
        .query_map(params![save_id], read_order)
        .map_err(|e| TradeError(e.to_string()))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| TradeError(e.to_string()))?;
    drop(stmt);
    // 条件单排在所有普通单之后
    let (mut normal, triggers): (Vec<Order>, Vec<Order>) =
        orders.into_iter().partition(|o| o.order_type != "trigger");
    normal.extend(triggers);
    orders = normal;

    let mut fills: Vec<Fill> = Vec::new();

    for o in &orders {
        let Some(bar) = market::bars_5m_at(&cfg.db_path, &o.code, &nxt).map_err(|e| TradeError(e.to_string()))? else {
            continue;
        };
        let sym = market::symbol_of(&cfg.db_path, &o.code).ok().flatten();
        let board = sym.as_ref().and_then(|s| s.board.as_deref());
        let (lo, hi) = bar_limits(&tx, &cfg.db_path, &o.code, &date, board)?;
        let is_flat = (bar.high - bar.low).abs() < 1e-9;
        let one_word_up = is_flat && matches!(hi, Some(h) if bar.close >= h - 1e-6);
        let one_word_down = is_flat && matches!(lo, Some(l) if bar.close <= l + 1e-6);

        let push_fill = |fills: &mut Vec<Fill>, oc: FillOutcome, px: f64, reason: &str| {
            if oc.status != "rejected" && oc.qty > 0 {
                fills.push(Fill {
                    order_id: o.id,
                    code: o.code.clone(),
                    side: o.side.clone(),
                    price: q2(px),
                    qty: oc.qty,
                    reason: reason.to_string(),
                });
            }
        };

        match o.order_type.as_str() {
            "market" => {
                let mut px = bar.open;
                if o.side == "buy" && one_word_up {
                    continue;
                }
                if o.side == "sell" && one_word_down {
                    continue;
                }
                if let (Some(lo), Some(hi)) = (lo, hi) {
                    px = if o.side == "buy" { px.min(hi) } else { px.max(lo) };
                }
                let qty = volume_cap(&bar, o.qty - o.filled_qty);
                if qty > 0 {
                    let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                    push_fill(&mut fills, oc, px, "market");
                }
            }
            "limit" => {
                let px_limit = o.price.unwrap_or(0.0);
                if o.side == "buy" {
                    if one_word_up {
                        continue;
                    }
                    if px_limit >= bar.low - 1e-9 {
                        let px = px_limit.min(bar.open);
                        let qty = volume_cap(&bar, o.qty - o.filled_qty);
                        if qty > 0 {
                            let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                            push_fill(&mut fills, oc, px, "limit");
                        }
                    }
                } else {
                    if one_word_down {
                        continue;
                    }
                    if px_limit <= bar.high + 1e-9 {
                        let px = px_limit.max(bar.open);
                        let qty = volume_cap(&bar, o.qty - o.filled_qty);
                        if qty > 0 {
                            let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                            push_fill(&mut fills, oc, px, "limit");
                        }
                    }
                }
            }
            "profit" => {
                let trig = o.price.unwrap_or(0.0);
                if bar.high >= trig - 1e-9 {
                    let mut px = trig.max(bar.open);
                    if let Some(hi) = hi {
                        px = px.min(hi);
                    }
                    let qty = volume_cap(&bar, o.qty - o.filled_qty);
                    if qty > 0 {
                        let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                        push_fill(&mut fills, oc, px, "profit");
                    }
                }
            }
            "stop" => {
                let trig = o.price.unwrap_or(0.0);
                if one_word_down {
                    continue;
                }
                if bar.low <= trig + 1e-9 {
                    let px = trig.min(bar.open);
                    let qty = volume_cap(&bar, o.qty - o.filled_qty);
                    if qty > 0 {
                        let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                        push_fill(&mut fills, oc, px, "stop");
                    }
                }
            }
            "trigger" => {
                let pc = market::prev_close(&cfg.db_path, &o.code, &date)
                    .map_err(|e| TradeError(e.to_string()))?;
                let kind = o.trigger_kind.clone().unwrap_or_default();
                let tv = o.trigger_value.unwrap_or(0.0);
                if !trigger_hit(&kind, tv, bar.high, bar.low, pc) {
                    continue;
                }
                let ek = o.exec_kind.as_deref().unwrap_or("market").to_lowercase();
                if o.side == "buy" && one_word_up {
                    continue;
                }
                if o.side == "sell" && one_word_down {
                    continue;
                }
                let mut px;
                if ek == "market" {
                    px = bar.open;
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        px = if o.side == "buy" { px.min(hi) } else { px.max(lo) };
                    }
                } else {
                    px = o.exec_price.unwrap_or(bar.open);
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        px = px.max(lo).min(hi);
                    }
                }
                let mut qty = o.qty - o.filled_qty;
                if o.side == "sell" {
                    let avail_t: i64 = tx
                        .query_row(
                            "SELECT avail_qty FROM positions WHERE save_id=? AND code=?",
                            params![save_id, o.code],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| TradeError(e.to_string()))?
                        .unwrap_or(0);
                    qty = qty.min((avail_t / config::LOT_SIZE) * config::LOT_SIZE);
                }
                qty = volume_cap(&bar, qty);
                if qty > 0 {
                    let oc = fill(&tx, &mut save, o, q2(px), qty, &nxt)?;
                    push_fill(&mut fills, oc, px, "trigger");
                }
            }
            _ => {}
        }
    }

    if idx == 47 || is_last_bar(&tx, &date, &nxt)? {
        record_nav(&tx, save_id, &nxt)?;
    }
    tx.execute("UPDATE saves SET current_ts=? WHERE id=?", params![nxt, save_id])
        .map_err(|e| TradeError(e.to_string()))?;
    tx.commit().map_err(|e| TradeError(e.to_string()))?;

    // 提交后再算 nav（放在事务外没关系，读的是已提交数据）
    let conn2 = db::open(&cfg.db_path).map_err(|e| TradeError(e.to_string()))?;
    let nav = nav_of(&conn2, &cfg.db_path, save_id)?;
    Ok(AdvanceResult { ts: nxt, fills, nav, done: false, settled: false })
}

// ---------------- 账户快照 ----------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct PositionView {
    pub code: String,
    pub name: String,
    pub qty: i64,
    pub avail_qty: i64,
    pub cost: f64,
    pub last: f64,
    pub market_value: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Nav {
    pub save_id: i64,
    pub name: String,
    pub ts: String,
    pub date: String,
    pub initial_cash: f64,
    pub cash: f64,
    pub frozen_cash: f64,
    pub market_value: f64,
    pub nav: f64,
    pub pnl: f64,
    pub pnl_pct: f64,
    pub today_pnl: f64,
    pub today_pnl_pct: f64,
    pub month_pnl: f64,
    pub month_pnl_pct: f64,
    pub position_pnl: f64,
    pub position_pnl_pct: f64,
    pub positions: Vec<PositionView>,
    pub status: String,
}

fn day_close_nav(conn: &Connection, save_id: i64, day: &str) -> TRes<Option<f64>> {
    conn.query_row(
        "SELECT nav FROM nav_history WHERE save_id=? AND ts LIKE ? || '%' ORDER BY ts DESC LIMIT 1",
        params![save_id, day],
        |r| r.get::<_, f64>(0),
    )
    .optional()
    .map_err(|e| TradeError(e.to_string()))
}

pub fn nav_of(conn: &Connection, db_path: &str, save_id: i64) -> TRes<Nav> {
    let save = get_save(conn, save_id)?;
    let ts = save.current_ts.clone();
    let positions = open_positions(conn, save_id)?;
    let mut mv = 0.0f64;
    let mut items: Vec<PositionView> = Vec::new();
    for p in &positions {
        let bar = market::bars_5m_at(db_path, &p.code, &ts).map_err(|e| TradeError(e.to_string()))?;
        let last = bar.as_ref().map(|b| b.close).unwrap_or(p.cost);
        let value = last * p.qty as f64;
        mv += value;
        let name = market::symbol_of(db_path, &p.code)
            .ok()
            .flatten()
            .and_then(|s| s.name)
            .unwrap_or_default();
        items.push(PositionView {
            code: p.code.clone(),
            name,
            qty: p.qty,
            avail_qty: p.avail_qty,
            cost: round_at(p.cost, 3),
            last: round_at(last, 3),
            market_value: round2(value),
            pnl: round2((last - p.cost) * p.qty as f64),
            pnl_pct: if p.cost != 0.0 { round2((last / p.cost - 1.0) * 100.0) } else { 0.0 },
        });
    }
    let cash = save.cash;
    let frozen = save.frozen_cash;
    let nav = cash + frozen + mv;
    let init = save.initial_cash;

    let day = ts[..10].to_string();
    let preopen = save.start_ts == save.current_ts;
    let mut today_pnl = 0.0;
    let mut month_pnl = 0.0;
    let mut base = init;
    let mut mbase = init;
    if !preopen {
        let pd = market::prev_trade_day(db_path, &day).map_err(|e| TradeError(e.to_string()))?;
        base = match pd {
            Some(d) => day_close_nav(conn, save_id, &d)?.unwrap_or(init),
            None => init,
        };
        today_pnl = nav - base;
        let month_first = format!("{}01", &day[..8]);
        let min_day: Option<String> = conn
            .query_row(
                "SELECT MIN(date) d FROM calendar WHERE date>=? AND date<=?",
                params![month_first, day],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| TradeError(e.to_string()))?
            .flatten();
        mbase = init;
        if let Some(md) = min_day {
            if let Some(pm) =
                market::prev_trade_day(db_path, &md).map_err(|e| TradeError(e.to_string()))?
            {
                if let Some(v) = day_close_nav(conn, save_id, &pm)? {
                    mbase = v;
                }
            }
        }
        month_pnl = nav - mbase;
    }

    let position_pnl: f64 = items.iter().map(|p| p.pnl).sum();
    Ok(Nav {
        save_id,
        name: save.name.clone(),
        ts: ts.clone(),
        date: day,
        initial_cash: save.initial_cash,
        cash: round2(cash),
        frozen_cash: round2(frozen),
        market_value: round2(mv),
        nav: round2(nav),
        pnl: round2(nav - init),
        pnl_pct: round2((nav / init - 1.0) * 100.0),
        today_pnl: round2(today_pnl),
        today_pnl_pct: if base > 0.0 { round2(today_pnl / base * 100.0) } else { 0.0 },
        month_pnl: round2(month_pnl),
        month_pnl_pct: if mbase > 0.0 { round2(month_pnl / mbase * 100.0) } else { 0.0 },
        position_pnl: round2(position_pnl),
        position_pnl_pct: if mv - position_pnl > 0.0 {
            round2(position_pnl / (mv - position_pnl) * 100.0)
        } else {
            0.0
        },
        positions: items,
        status: save.status.clone(),
    })
}

pub fn order_list(
    conn: &Connection,
    db_path: &str,
    save_id: i64,
    status: Option<&str>,
) -> TRes<Vec<serde_json::Value>> {
    let mut sql = String::from("SELECT * FROM orders WHERE save_id=?");
    if status.is_some() {
        sql.push_str(" AND status=?");
    }
    sql.push_str(" ORDER BY id DESC LIMIT 200");
    let mut stmt = conn.prepare(&sql).map_err(|e| TradeError(e.to_string()))?;
    let rows: Vec<Order> = if let Some(st) = status {
        stmt.query_map(params![save_id, st], read_order)
    } else {
        stmt.query_map(params![save_id], read_order)
    }
    .map_err(|e| TradeError(e.to_string()))?
    .collect::<rusqlite::Result<_>>()
    .map_err(|e| TradeError(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|o| {
            let nm = market::symbol_of(db_path, &o.code)
                .ok()
                .flatten()
                .and_then(|s| s.name)
                .unwrap_or_default();
            serde_json::json!({
                "id": o.id, "save_id": o.save_id, "code": o.code, "side": o.side,
                "name": nm,
                "order_type": o.order_type, "price": o.price,
                "trigger_kind": o.trigger_kind, "trigger_value": o.trigger_value,
                "exec_kind": o.exec_kind, "exec_price": o.exec_price,
                "qty": o.qty, "filled_qty": o.filled_qty, "filled_amount": o.filled_amount,
                "fee": o.fee, "status": o.status, "reject_reason": o.reject_reason,
                "created_ts": o.created_ts, "updated_ts": o.updated_ts,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round2_bankers() {
        // 2.675 的二进制真实值是 2.67499…，正确舍入得 2.67
        assert_eq!(round2(2.675), 2.67);
        assert_eq!(round2(12.345), 12.35);
        assert_eq!(round2(0.125), 0.12);
        assert_eq!(round_at(1.23456, 4), 1.2346);
        assert_eq!(round_at(39.7915, 3), 39.791);
    }

    #[test]
    fn trigger_checks() {
        assert!(trigger_hit("price_ge", 100.0, 100.0, 99.0, None));
        assert!(!trigger_hit("price_ge", 101.0, 100.0, 99.0, None));
        assert!(trigger_hit("price_le", 99.0, 100.0, 99.0, None));
        assert!(trigger_hit("pct_ge", 10.0, 11.0, 10.0, Some(10.0)));
        assert!(!trigger_hit("pct_ge", 10.0, 10.9, 10.0, Some(10.0)));
        assert!(trigger_hit("pct_le", -5.0, 10.0, 9.5, Some(10.0)));
    }

    #[test]
    fn volume_cap_rule() {
        let bar = market::Bar {
            ts: String::new(),
            open: 10.0,
            high: 10.0,
            low: 10.0,
            close: 10.0,
            volume: 0.0,
            amount: 1_000_000.0,
        };
        // 10% = 100k 元 / 10 元 = 10000 股
        assert_eq!(volume_cap(&bar, 50000), 10_000);
        assert_eq!(volume_cap(&bar, 500), 500);
    }
}
