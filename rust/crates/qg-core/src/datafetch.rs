//! 数据下载：baostock 5m/日线 → 写库 → 重建交易日历。
//!
//! 设计约束：
//! - baostock 同一时间只允许一个会话，必须串行单进程，不能并发
//! - 完整性校验：至少 3 个交易日、最后一根 <= end 前 3 天，不合格重试 3 次
//! - 下载在后台线程跑，前端轮询 progress()；stop 会在下一只开始前中断

use crate::baostock::{self, KBar};
use crate::config;
use crate::db;
use crate::market;
use rusqlite::params;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// presets.json 直接编译进二进制（40KB），不依赖外部文件
pub const PRESETS_JSON: &str = include_str!("presets.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetItem {
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub board: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetGroup {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub codes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Presets {
    #[serde(default)]
    pub all: Vec<PresetItem>,
    #[serde(default)]
    pub presets: Vec<PresetGroup>,
}

pub fn presets() -> Presets {
    serde_json::from_str(PRESETS_JSON).unwrap_or(Presets { all: vec![], presets: vec![] })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub ok: usize,
    pub failed: usize,
    pub current: String,
    pub current_index: usize,
    pub message: String,
    pub codes_total: usize,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub errors: Vec<String>,
    /// 本次任务里属于「补最新」的只数（其余是全量重拉）
    pub updates: usize,
    /// full | update
    pub mode: String,
    /// 已耗时（秒）
    pub elapsed_sec: i64,
    /// 预计剩余（秒），done=0 时为 None
    pub eta_sec: Option<i64>,
    #[serde(skip_serializing)]
    pub bars: i64,
}

fn state() -> &'static Mutex<Progress> {
    static S: OnceLock<Mutex<Progress>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Progress::default()))
}

pub fn progress() -> Progress {
    let mut p = state().lock().map(|s| s.clone()).unwrap_or_default();
    if let Some(beg) = &p.started_at {
        if let Ok(t0) = chrono::NaiveDateTime::parse_from_str(beg, "%Y-%m-%dT%H:%M:%S") {
            let end = p
                .finished_at
                .as_deref()
                .and_then(|f| chrono::NaiveDateTime::parse_from_str(f, "%Y-%m-%dT%H:%M:%S").ok())
                .unwrap_or_else(|| chrono::Local::now().naive_local());
            let elapsed = (end - t0).num_seconds().max(0);
            p.elapsed_sec = elapsed;
            if p.done > 0 && p.total > p.done {
                let per = elapsed as f64 / p.done as f64;
                p.eta_sec = Some((per * (p.total - p.done) as f64).round() as i64);
            } else if p.done >= p.total {
                p.eta_sec = Some(0);
            }
        }
    }
    p
}

fn set<F: FnOnce(&mut Progress)>(f: F) {
    if let Ok(mut s) = state().lock() {
        f(&mut s);
    }
}

fn add_err(msg: String) {
    if let Ok(mut s) = state().lock() {
        s.errors.push(msg);
        let n = s.errors.len();
        if n > 30 {
            s.errors.drain(0..n - 30);
        }
    }
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct DataStatus {
    pub codes: i64,
    pub bars: i64,
    pub days: i64,
    pub calendar: i64,
    pub daily_bars: i64,
    pub symbols: i64,
    pub start: String,
    pub end: String,
    pub ready: bool,
    pub config_end: String,
}

/// 今天（本地时区），下载/更新的默认结束日
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 数据状态缓存：COUNT(DISTINCT code) / COUNT(*) 在 380 万行上要全表扫，
/// 真机实测 /api/data/status 要 8.5s，而数据只在导入/下载完成后才变。
/// 算一次把结果存进 data_stats 表，写数据时清掉，下次重新算。
pub fn invalidate_status_cache(cfg: &config::Config) {
    if let Ok(c) = db::open(&cfg.db_path) {
        let _ = c.execute("DELETE FROM data_stats WHERE key='status'", []);
    }
}

/// 计算串行化：后台预热线程和首页请求同时来了，只算一次
static STATUS_LOCK: Mutex<()> = Mutex::new(());

pub fn status(cfg: &config::Config) -> anyhow::Result<DataStatus> {
    let _guard = STATUS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let c = db::open(&cfg.db_path)?;
    let cached: Option<String> = c
        .query_row("SELECT value FROM data_stats WHERE key='status'", [], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    if let Some(txt) = cached {
        if let Ok(st) = serde_json::from_str::<DataStatus>(&txt) {
            return Ok(st);
        }
    }
    let st = status_compute(&c)?;
    if let Ok(txt) = serde_json::to_string(&st) {
        let _ = c.execute(
            "INSERT OR REPLACE INTO data_stats(key,value) VALUES('status',?)",
            params![txt],
        );
    }
    Ok(st)
}

fn status_compute(c: &rusqlite::Connection) -> anyhow::Result<DataStatus> {
    // 交易日数从 calendar 数：380 万行的 bars_5m 上做
    // COUNT(DISTINCT substr(ts,1,10)) 要全表扫，手机上要好几秒。
    let (codes, bars): (i64, i64) = c.query_row(
        "SELECT COUNT(DISTINCT code), COUNT(*) FROM bars_5m",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let days: i64 = c.query_row("SELECT COUNT(DISTINCT date) FROM calendar", [], |r| r.get(0))?;
    let calendar: i64 = c.query_row("SELECT COUNT(*) FROM calendar", [], |r| r.get(0))?;
    let daily_bars: i64 = c.query_row("SELECT COUNT(*) FROM bars_daily", [], |r| r.get(0))?;
    let symbols: i64 =
        c.query_row("SELECT COUNT(*) FROM symbols WHERE type='stock'", [], |r| r.get(0))?;
    // MIN/MAX 走 idx_bars5_ts 索引，LIMIT 1 毫秒级；原来的 MIN()/MAX() 会全表扫
    let start: Option<String> = c
        .query_row("SELECT ts FROM bars_5m ORDER BY ts LIMIT 1", [], |r| r.get(0))
        .optional()?;
    let end: Option<String> = c
        .query_row("SELECT ts FROM bars_5m ORDER BY ts DESC LIMIT 1", [], |r| r.get(0))
        .optional()?;
    Ok(DataStatus {
        codes,
        bars,
        days,
        calendar,
        daily_bars,
        symbols,
        start: start.unwrap_or_default().chars().take(10).collect(),
        end: end.unwrap_or_default().chars().take(10).collect(),
        ready: codes > 0 && calendar > 0,
        config_end: today(),
    })
}

fn ensure_symbol(cfg: &config::Config, code: &str) {
    let mut name = code.to_string();
    let mut board = "main".to_string();
    if code.starts_with("300") || code.starts_with("301") {
        board = "gem".into();
    } else if code.starts_with("688") || code.starts_with("689") {
        board = "star".into();
    }
    let p = presets();
    if let Some(item) = p.all.iter().find(|s| s.code == code) {
        if !item.name.is_empty() {
            name = item.name.clone();
        }
        if !item.board.is_empty() {
            board = item.board.clone();
        }
    }
    if let Ok(c) = db::open(&cfg.db_path) {
        let _ = c.execute(
            "INSERT OR REPLACE INTO symbols(code,name,board,type) VALUES(?,?,?,'stock')",
            params![code, name, board],
        );
    }
}

fn write_5m(cfg: &config::Config, code: &str, rows: &[KBar]) -> anyhow::Result<i64> {
    let mut c = db::open(&cfg.db_path)?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM bars_5m WHERE code=?", params![code])?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO bars_5m(code,ts,open,high,low,close,volume,amount) \
             VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for b in rows {
            stmt.execute(params![code, b.ts(), b.open, b.high, b.low, b.close, b.volume, b.amount])?;
        }
    }
    tx.commit()?;
    Ok(rows.len() as i64)
}

/// 只写新拉的区间，不动历史（增量更新用）
fn append_5m(cfg: &config::Config, code: &str, rows: &[KBar]) -> anyhow::Result<i64> {
    let mut c = db::open(&cfg.db_path)?;
    let tx = c.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO bars_5m(code,ts,open,high,low,close,volume,amount) \
             VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for b in rows {
            stmt.execute(params![code, b.ts(), b.open, b.high, b.low, b.close, b.volume, b.amount])?;
        }
    }
    tx.commit()?;
    Ok(rows.len() as i64)
}

/// 只写新拉的日线（增量更新用）
fn append_daily(cfg: &config::Config, code: &str, rows: &[KBar]) -> anyhow::Result<i64> {
    let mut c = db::open(&cfg.db_path)?;
    let tx = c.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO bars_daily(code,date,open,high,low,close,volume,amount) \
             VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for b in rows {
            stmt.execute(params![code, b.date, b.open, b.high, b.low, b.close, b.volume, b.amount])?;
        }
    }
    tx.commit()?;
    Ok(rows.len() as i64)
}

/// 已有数据的最新日期；没有则 None
pub fn last_bar_date(cfg: &config::Config, code: &str) -> Option<String> {
    let c = db::open(&cfg.db_path).ok()?;
    c.query_row(
        "SELECT SUBSTR(MAX(ts),1,10) FROM bars_5m WHERE code=?",
        params![code],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

fn write_daily(cfg: &config::Config, code: &str, rows: &[KBar]) -> anyhow::Result<i64> {
    let mut c = db::open(&cfg.db_path)?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM bars_daily WHERE code=?", params![code])?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO bars_daily(code,date,open,high,low,close,volume,amount) \
             VALUES(?,?,?,?,?,?,?,?)",
        )?;
        for b in rows {
            // 日线 KBar 的 date 就是交易日
            stmt.execute(params![code, b.date, b.open, b.high, b.low, b.close, b.volume, b.amount])?;
        }
    }
    tx.commit()?;
    Ok(rows.len() as i64)
}

/// 按 bars_5m 里出现过的全部 ts 重建交易日历（每天 0..47 的 idx）
pub fn rebuild_calendar(cfg: &config::Config) -> anyhow::Result<i64> {
    let mut c = db::open(&cfg.db_path)?;
    let tss: Vec<String> = c
        .prepare("SELECT DISTINCT ts FROM bars_5m ORDER BY ts")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM calendar", [])?;
    {
        let mut stmt = tx.prepare("INSERT OR REPLACE INTO calendar(ts,date,idx) VALUES(?,?,?)")?;
        let mut cur_day = String::new();
        let mut idx = 0i64;
        for ts in &tss {
            let d = ts.chars().take(10).collect::<String>();
            if d != cur_day {
                cur_day = d.clone();
                idx = 0;
            }
            stmt.execute(params![ts, d, idx])?;
            idx += 1;
        }
    }
    tx.commit()?;
    let _ = c.execute("DELETE FROM data_stats WHERE key='status'", []);
    Ok(tss.len() as i64)
}

fn next_day(d: &str) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|x| (x + chrono::Duration::days(1)).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| d.to_string())
}

/// 分段拉到 end，返回 (rows, ok, msg)
fn fetch_full(sock: &mut baostock::Sock, code: &str, beg: &str, end: &str, strict: bool) -> (Vec<KBar>, bool, String) {
    let mut rows: Vec<KBar> = Vec::new();
    let mut cur = beg.to_string();
    for _ in 0..60 {
        let part = match sock.query_5m(code, &cur, end) {
            Ok(v) => v,
            Err(e) => return (rows, false, e.to_string()),
        };
        if part.is_empty() {
            break;
        }
        let last = part.last().unwrap().date.clone();
        rows.extend(part);
        if last.as_str() >= end {
            break;
        }
        cur = next_day(&last);
    }
    let day_count = {
        let days: HashSet<&str> = rows.iter().map(|r| r.date.as_str()).collect();
        days.len()
    };
    // 全量拉取要求区间够长；增量补最新往往只有一两天，放开这个限制
    if strict && day_count < 3 {
        return (rows, false, format!("数据太少（{day_count} 天）"));
    }
    if day_count == 0 {
        return (rows, true, String::new());
    }
    let gap = rows
        .last()
        .and_then(|r| {
            chrono::NaiveDate::parse_from_str(&r.date, "%Y-%m-%d").ok()
        })
        .and_then(|d| {
            chrono::NaiveDate::parse_from_str(end, "%Y-%m-%d").ok().map(|e| (e - d).num_days())
        })
        .unwrap_or(0);
    if gap > 10 {
        let last = rows.last().map(|r| r.date.clone()).unwrap_or_default();
        return (rows, false, format!("数据被截断（最后一天 {last}，差 {gap} 天）"));
    }
    (rows, true, String::new())
}

/// 后台下载主流程
fn run(cfg: config::Config, codes: Vec<String>, beg: String, end: String) {
    let result: anyhow::Result<()> = (|| {
        let mut sock = baostock::Sock::connect()?;
        sock.login()?;
        // 基准 510300 日线
        match sock.query_daily("510300", &beg, &end) {
            Ok(rows) if !rows.is_empty() => {
                let _ = write_daily(&cfg, "510300", &rows);
            }
            Ok(_) => {}
            Err(e) => add_err(format!("510300 日线: {e}")),
        }
        let total = codes.len();
        for (i, code) in codes.iter().enumerate() {
            if !progress().running {
                break;
            }
            set(|s| {
                s.current = code.clone();
                s.done = i;
                s.current_index = i + 1;
                s.total = total;
            });
            let mut ok_any = false;
            for _attempt in 0..3 {
                if !progress().running {
                    break;
                }
                let (rows, ok, msg) = fetch_full(&mut sock, code, &beg, &end, true);
                if ok {
                    let n = write_5m(&cfg, code, &rows).unwrap_or(0);
                    ensure_symbol(&cfg, code);
                    if let Ok(drows) = sock.query_daily(code, &beg, &end) {
                        if !drows.is_empty() {
                            let _ = write_daily(&cfg, code, &drows);
                        }
                    }
                    set(|s| {
                        s.ok += 1;
                        s.bars += n;
                    });
                    ok_any = true;
                    break;
                }
                add_err(format!("{code}: {msg}"));
                // 断线重登
                if sock.login().is_err() {
                    // 重连一次
                    if let Ok(mut s2) = baostock::Sock::connect() {
                        let _ = s2.login();
                        sock = s2;
                    }
                }
            }
            if !ok_any {
                set(|s| s.failed += 1);
            }
            set(|s| s.done = i + 1);
        }
        set(|s| s.message = "重建交易日历…".into());
        let _ = rebuild_calendar(&cfg);
        set(|s| s.message = "完成".into());
        Ok(())
    })();
    if let Err(e) = result {
        set(|s| s.message = format!("失败：{e}"));
        add_err(e.to_string());
    }
    set(|s| {
        s.running = false;
        s.current = String::new();
        s.finished_at = Some(now_iso());
    });
}

/// 增量更新主流程：每只从库里最后一根的次日拉到 end
fn run_update(cfg: config::Config, codes: Vec<String>, end: String) {
    let result: anyhow::Result<()> = (|| {
        let mut sock = baostock::Sock::connect()?;
        sock.login()?;
        let total = codes.len();
        for (i, code) in codes.iter().enumerate() {
            if !progress().running {
                break;
            }
            set(|s| {
                s.current = code.clone();
                s.done = i;
                s.current_index = i + 1;
                s.total = total;
            });
            let Some(last) = last_bar_date(&cfg, code) else {
                // 库里没有，当全量拉一次
                let (rows, ok, msg) = fetch_full(&mut sock, code, &config::DATA_START, &end, true);
                if ok {
                    let n = write_5m(&cfg, code, &rows).unwrap_or(0);
                    ensure_symbol(&cfg, code);
                    let _ = sock.query_daily(code, &config::DATA_START, &end).map(|d| {
                        if !d.is_empty() {
                            let _ = write_daily(&cfg, code, &d);
                        }
                    });
                    set(|s| { s.ok += 1; s.bars += n; });
                } else {
                    add_err(format!("{code}: {msg}"));
                    set(|s| s.failed += 1);
                }
                set(|s| s.done = i + 1);
                continue;
            };
            if last.as_str() >= end.as_str() {
                set(|s| s.ok += 1);
                set(|s| s.done = i + 1);
                continue;
            }
            let beg = next_day(&last);
            let mut ok_any = false;
            for _attempt in 0..3 {
                if !progress().running {
                    break;
                }
                let (rows, ok, msg) = fetch_full(&mut sock, code, &beg, &end, false);
                if ok {
                    let n = append_5m(&cfg, code, &rows).unwrap_or(0);
                    if let Ok(drows) = sock.query_daily(code, &beg, &end) {
                        if !drows.is_empty() {
                            let _ = append_daily(&cfg, code, &drows);
                        }
                    }
                    set(|s| { s.ok += 1; s.bars += n; s.updates += 1; });
                    ok_any = true;
                    break;
                }
                add_err(format!("{code}: {msg}"));
                if sock.login().is_err() {
                    if let Ok(mut s2) = baostock::Sock::connect() {
                        let _ = s2.login();
                        sock = s2;
                    }
                }
            }
            if !ok_any {
                set(|s| s.failed += 1);
            }
            set(|s| s.done = i + 1);
        }
        set(|s| s.message = "重建交易日历…".into());
        let _ = rebuild_calendar(&cfg);
        set(|s| s.message = "完成".into());
        Ok(())
    })();
    if let Err(e) = result {
        set(|s| s.message = format!("失败：{e}"));
        add_err(e.to_string());
    }
    set(|s| {
        s.running = false;
        s.current = String::new();
        s.finished_at = Some(now_iso());
    });
}

/// 增量更新到数据结束日（立刻返回当前进度快照）
pub fn start_update(cfg: &config::Config, codes: Vec<String>, end: &str) -> Result<Progress, String> {
    if progress().running {
        return Err("已有下载任务在进行".into());
    }
    let codes: Vec<String> = codes.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
    if codes.is_empty() {
        return Err("没有要更新的股票".into());
    }
    set(|s| {
        *s = Progress {
            running: true,
            total: codes.len(),
            codes_total: codes.len(),
            message: "登录 baostock…".into(),
            started_at: Some(now_iso()),
            mode: "update".into(),
            ..Default::default()
        };
    });
    let cfg2 = cfg.clone();
    let end2 = end.to_string();
    std::thread::spawn(move || run_update(cfg2, codes, end2));
    Ok(progress())
}

/// 开始下载（立刻返回当前进度快照）
pub fn start(
    cfg: &config::Config,
    codes: Vec<String>,
    beg: &str,
    end: &str,
) -> Result<Progress, String> {
    if progress().running {
        return Err("已有下载任务在进行".into());
    }
    let codes: Vec<String> = codes.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
    if codes.is_empty() {
        return Err("没有可下载的代码".into());
    }
    set(|s| {
        *s = Progress {
            running: true,
            total: codes.len(),
            codes_total: codes.len(),
            message: "登录 baostock…".into(),
            started_at: Some(now_iso()),
            mode: "full".into(),
            ..Default::default()
        };
    });
    let cfg2 = cfg.clone();
    let beg2 = beg.to_string();
    let end2 = end.to_string();
    let codes2 = codes.clone();
    std::thread::spawn(move || run(cfg2, codes2, beg2, end2));
    Ok(progress())
}

pub fn stop() {
    set(|s| s.running = false);
}

/// 池子补报价用：所有符号 id -> 名称（供路由层组装 pool / search）
pub fn symbol_name_map(cfg: &config::Config) -> std::collections::HashMap<String, String> {
    market::symbols(&cfg.db_path)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.code, s.name.unwrap_or_default()))
        .collect()
}
