//! Retick HTTP 服务：axum 路由 + 前端 dist 托管。
//!
//! 前端用 HTTP(axum) 方案：React 前端 fetch `/api/...`，Android 端把 base URL 指向本机端口即可。

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use qg_core::{account, auth, chart, config, datafetch, db, games, market, matcher, report, saves, stats};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub cfg: config::Config,
    pub dist: Option<PathBuf>,
}

/// 行情索引后台补建中。启动时不在主线程建，免得卡住首屏。
static INDEX_BUILDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn index_building() -> bool {
    INDEX_BUILDING.load(std::sync::atomic::Ordering::Relaxed)
}

/// 首次启动（或导入大数据包后）在后台补建行情索引。
/// 380 万行建索引要十几秒，绝对不能挡在首屏前面。
pub fn ensure_indexes_bg(db_path: String) {
    if db::perf_indexes_ready(&db_path) {
        return;
    }
    INDEX_BUILDING.store(true, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        let r = db::ensure_perf_indexes(&db_path);
        println!(
            "[qgperf] index build done ok={} {:.1}s",
            r.is_ok(),
            t.elapsed().as_secs_f64()
        );
        INDEX_BUILDING.store(false, std::sync::atomic::Ordering::Relaxed);
    });
}

// ---------------- 错误 ----------------

#[derive(Debug)]
struct ApiErr(StatusCode, String);

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "detail": self.1 }))).into_response()
    }
}

fn bad<T: std::fmt::Display>(e: T) -> ApiErr {
    ApiErr(StatusCode::BAD_REQUEST, e.to_string())
}
fn not_found<T: std::fmt::Display>(e: T) -> ApiErr {
    ApiErr(StatusCode::NOT_FOUND, e.to_string())
}
fn internal<T: std::fmt::Display>(e: T) -> ApiErr {
    ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn qp(q: &HashMap<String, String>, k: &str) -> Option<String> {
    q.get(k).cloned().filter(|x| !x.is_empty())
}
fn qi(q: &HashMap<String, String>, k: &str, d: i64) -> i64 {
    q.get(k).and_then(|x| x.parse().ok()).unwrap_or(d)
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let l = v.to_lowercase();
            if l.starts_with("bearer ") {
                Some(v[7..].trim().to_string())
            } else {
                None
            }
        })
}

/// 局域网房间 token。
///
/// 房主本人走正常登录 token；朋友加入时用「lan:<用户名>」这种无密码 token，
/// 这里按用户名在房主库里认人（不存在就建一个）。
/// 房主把库借给朋友用，朋友不需要知道房主库里的任何密码。
fn lan_token_user(state: &AppState, tok: Option<&str>) -> Option<auth::User> {
    let t = tok?;
    let name = t.strip_prefix("lan:")?;
    account::lan_user(&state.cfg, name).ok()
}

/// 局域网身份头：加入方把自己的用户名（UTF-8 字节的 hex）放在这里。
/// 用 hex 是为了 Header 只允许可见 ASCII，直接塞中文会被拒。
fn lan_header_user(state: &AppState, headers: &HeaderMap) -> Option<auth::User> {
    let raw = headers.get("x-qg-lan")?.to_str().ok()?;
    let bytes: Vec<u8> = (0..raw.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(raw.get(i..i + 2)?, 16).ok())
        .collect();
    let name = String::from_utf8(bytes).ok()?;
    account::lan_user(&state.cfg, &name).ok()
}

fn current_user(state: &AppState, headers: &HeaderMap) -> Result<auth::User, ApiErr> {
    auth::user_by_token(&state.cfg, bearer(headers).as_deref())
        .ok()
        .flatten()
        .or_else(|| lan_header_user(state, headers))
        .or_else(|| lan_token_user(state, bearer(headers).as_deref()))
        .ok_or_else(|| ApiErr(StatusCode::UNAUTHORIZED, "未登录或登录已过期".into()))
}

/// 校验存档归属并取存档
fn owned_save(state: &AppState, headers: &HeaderMap, save_id: i64) -> Result<matcher::Save, ApiErr> {
    let user = current_user(state, headers)?;
    let conn = db::open(&state.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))
}

// ---------------- 认证 ----------------

async fn register(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let username = body.get("username").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let password = body.get("password").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let uid = auth::register(&st.cfg, &username, &password).map_err(|e| bad(e.to_string()))?;
    let (token, _) = auth::login(&st.cfg, &username, &password).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "token": token, "user": { "id": uid, "username": username } })))
}

async fn login(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let username = body.get("username").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let password = body.get("password").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let (token, uid) = auth::login(&st.cfg, &username, &password).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "token": token, "user": { "id": uid, "username": username } })))
}

/// 本机账号资料：昵称、头像、战绩
async fn me(State(st): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let p = account::profile(&st.cfg, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(p).unwrap_or_default()))
}

async fn update_me(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let nickname = body.get("nickname").and_then(|x| x.as_str());
    let avatar = body.get("avatar").and_then(|x| x.as_str());
    let p = account::update_profile(&st.cfg, user.id, nickname, avatar)
        .map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(p).unwrap_or_default()))
}

async fn my_matches(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let limit = qi(&q, "limit", 20).clamp(1, 100);
    let v = account::recent_matches(&st.cfg, user.id, limit).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "matches": v })))
}

/// 本机同步载荷（只在本机有效，联机前取出来发给房主）
async fn self_payload(State(st): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = account::self_payload(&st.cfg, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

/// 联机加入：把本机账号同步给房主，换回一个房主库里的 token
async fn sync_account(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let username = body.get("username").and_then(|x| x.as_str()).unwrap_or("");
    let nickname = body.get("nickname").and_then(|x| x.as_str()).unwrap_or("");
    let avatar = body.get("avatar").and_then(|x| x.as_str()).unwrap_or("");
    // 朋友之间联机：不校验密码，用户名在房主库里存在就认人，不存在就建一个
    let (token, user) = account::sync_user(&st.cfg, username, nickname, avatar)
        .map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "token": token, "user": user })))
}

async fn logout(State(st): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiErr> {
    if let Some(tok) = bearer(&headers) {
        let _ = auth::logout(&st.cfg, &tok);
    }
    Ok(Json(json!({ "ok": true })))
}

// ---------------- 存档 ----------------

fn tick_index(db_path: &str, ts: &str) -> i64 {
    match market::calendar_row(db_path, ts) {
        Ok(Some((_, idx))) => idx + 1,
        _ => 0,
    }
}

async fn list_saves(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let list = saves::list_saves(&st.cfg, user.id).map_err(|e| internal(e.to_string()))?;
    Ok(Json(json!({ "saves": list })))
}

async fn create_save(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let name = body.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let start_date = body.get("start_date").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let days = body.get("days").and_then(|x| x.as_i64());
    let end_date = body.get("end_date").and_then(|x| x.as_str());
    let initial_cash = body.get("initial_cash").and_then(|x| x.as_f64());
    let res = saves::create_save(&st.cfg, user.id, &name, &start_date, days, end_date, initial_cash)
        .map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn delete_save(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    saves::delete_save(&st.cfg, user.id, save_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn save_detail(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let save = owned_save(&st, &headers, save_id)?;
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    let mut account = serde_json::to_value(
        matcher::nav_of(&conn, &st.cfg.db_path, save.id).map_err(|e| internal(e.to_string()))?,
    )
    .unwrap_or_default();
    let preopen = save.start_ts == save.current_ts;
    if preopen {
        if let Ok(Some(d)) = matcher::first_date(&conn, &save) {
            account["date"] = json!(d);
        }
    }
    let orders = matcher::order_list(&conn, &st.cfg.db_path, save.id, Some("open")).unwrap_or_default();
    Ok(Json(json!({
        "save": save,
        "account": account,
        "orders": orders,
        "ticks": if preopen { 0 } else { tick_index(&st.cfg.db_path, &save.current_ts) },
        "preopen": preopen,
        "range": { "min": config::START_MIN, "max": config::latest_start() },
    })))
}

async fn advance(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let res = matcher::advance(&st.cfg, save_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn settle(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    conn.execute(
        "UPDATE saves SET status='settled', settled_at=datetime('now') WHERE id=?",
        [save_id],
    )
    .map_err(internal)?;
    let rep = report::build_report(&st.cfg, save_id).map_err(|e| internal(e.to_string()))?;
    Ok(Json(serde_json::to_value(rep).unwrap_or_default()))
}

async fn get_report(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let rep = report::build_report(&st.cfg, save_id).map_err(|e| internal(e.to_string()))?;
    Ok(Json(serde_json::to_value(rep).unwrap_or_default()))
}

// ---------------- 行情 ----------------

async fn symbols(State(st): State<Arc<AppState>>) -> Result<Json<Value>, ApiErr> {
    let list = market::symbols(&st.cfg.db_path).map_err(internal)?;
    Ok(Json(json!({ "symbols": list })))
}

async fn klines(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let code = qp(&q, "code").ok_or_else(|| bad("缺少 code"))?;
    let save_id = qi(&q, "save_id", 0);
    let count = qi(&q, "count", 240);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let cutoff = save.current_ts.clone();
    drop(conn);

    let mut bars = market::bars_5m_upto(&st.cfg.db_path, &code, &cutoff, count).map_err(internal)?;
    if bars.is_empty() && cutoff.ends_with("09:30:00") {
        let pre = format!("{} 00:00:00", cutoff.chars().take(10).collect::<String>());
        let c = db::open(&st.cfg.db_path).map_err(internal)?;
        let mut stmt = c
            .prepare(
                "SELECT ts,open,high,low,close,volume,amount FROM bars_5m \
                 WHERE code=? AND ts<? ORDER BY ts DESC LIMIT ?",
            )
            .map_err(internal)?;
        let rows: Vec<market::Bar> = stmt
            .query_map(rusqlite::params![code, pre, count], |r| {
                Ok(market::Bar {
                    ts: r.get(0)?,
                    open: r.get(1)?,
                    high: r.get(2)?,
                    low: r.get(3)?,
                    close: r.get(4)?,
                    volume: r.get(5)?,
                    amount: r.get(6)?,
                })
            })
            .map_err(internal)?
            .collect::<rusqlite::Result<_>>()
            .map_err(internal)?;
        bars = rows.into_iter().rev().collect();
    }
    Ok(Json(json!({ "code": code, "bars": bars })))
}

async fn pool(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let save_id = qi(&q, "save_id", 0);
    let needle = qp(&q, "q").unwrap_or_default();
    let limit = qi(&q, "limit", 300);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let first = matcher::first_date(&conn, &save).map_err(|e| internal(e.to_string()))?;
    let codes = match &first {
        Some(f) => market::tradeable_on(&st.cfg.db_path, f, config::POOL_MAX_PRICE).map_err(internal)?,
        None => vec![],
    };
    let cutoff = save.current_ts.clone();
    drop(conn);

    let quotes = match market::tick_ts_at(&st.cfg.db_path, &cutoff).map_err(internal)? {
        Some(t) => market::snapshot_all(&st.cfg.db_path, &t).map_err(internal)?,
        None => HashMap::new(),
    };
    let prevs = market::prev_close_all(&st.cfg.db_path, &cutoff).map_err(internal)?;
    let names: HashMap<String, String> = market::symbols(&st.cfg.db_path)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.code, s.name.unwrap_or_default()))
        .collect();

    let mut out: Vec<Value> = Vec::new();
    for code in &codes {
        let nm = names.get(code).cloned().unwrap_or_default();
        if !needle.is_empty() && !code.contains(&needle) && !nm.contains(&needle) {
            continue;
        }
        let (last, chg) = match quotes.get(code) {
            Some((c, _o)) => {
                let pc = prevs.get(code);
                let chg = pc.map(|p| ((c / p - 1.0) * 10000.0).round() / 100.0);
                (Some((c * 100.0).round() / 100.0), chg)
            }
            None => (None, None),
        };
        out.push(json!({ "code": code, "name": nm, "last": last, "chg": chg }));
    }
    out.sort_by(|a, b| {
        let la = a["last"].is_null();
        let lb = b["last"].is_null();
        if la != lb {
            return if la { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less };
        }
        let ca = a["chg"].as_f64().map(|x| x.abs()).unwrap_or(0.0);
        let cb = b["chg"].as_f64().map(|x| x.abs()).unwrap_or(0.0);
        cb.partial_cmp(&ca)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a["code"].as_str().cmp(&b["code"].as_str()))
    });
    let total = out.len();
    let limited: Vec<Value> = out.into_iter().take(limit.max(0) as usize).collect();
    Ok(Json(json!({
        "pool": limited, "total": total,
        "pool_size": if codes.is_empty() { Value::Null } else { json!(codes.len()) },
    })))
}

async fn search(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let needle = qp(&q, "q").unwrap_or_default().trim().to_string();
    if needle.is_empty() {
        return Ok(Json(json!({ "results": [] })));
    }
    let save_id = q.get("save_id").and_then(|x| x.parse::<i64>().ok());
    let limit = qi(&q, "limit", 20);
    let mut pool_set: Option<Vec<String>> = None;
    if let (Some(sid), Ok(user)) = (save_id, current_user(&st, &headers)) {
        let conn = db::open(&st.cfg.db_path).map_err(internal)?;
        if saves::ensure_owner(&conn, user.id, sid).is_ok() {
            if let Ok(save) = matcher::get_save(&conn, sid) {
                if let Ok(Some(first)) = matcher::first_date(&conn, &save) {
                    pool_set = market::tradeable_on(&st.cfg.db_path, &first, config::POOL_MAX_PRICE).ok();
                }
            }
        }
    }
    let syms = market::symbols(&st.cfg.db_path).unwrap_or_default();
    let mut hits: Vec<Value> = Vec::new();
    for s in syms {
        if s.r#type.as_deref() != Some("stock") {
            continue;
        }
        if let Some(pool_ref) = &pool_set {
            if !pool_ref.contains(&s.code) {
                continue;
            }
        }
        let nm = s.name.clone().unwrap_or_default();
        if s.code.contains(&needle) || nm.contains(&needle) {
            hits.push(serde_json::to_value(s).unwrap_or_default());
            if hits.len() >= limit as usize {
                break;
            }
        }
    }
    Ok(Json(json!({ "results": hits })))
}

async fn chart_data(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let code = qp(&q, "code").ok_or_else(|| bad("缺少 code"))?;
    let save_id = qi(&q, "save_id", 0);
    let period = qp(&q, "period").unwrap_or_else(|| "day".into());
    let count = qi(&q, "count", 120);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let cutoff = save.current_ts.clone();
    let date0 = cutoff.chars().take(10).collect::<String>();
    let preopen = cutoff.ends_with("09:30:00");
    let mut date = date0.clone();
    if preopen {
        let first = matcher::first_date(&conn, &save)
            .ok()
            .flatten()
            .unwrap_or(date0.clone());
        if let Some(pd) = chart::prev_date(&conn, &first) {
            date = pd;
        }
    }
    let cut: Option<&str> = if preopen { None } else { Some(cutoff.as_str()) };

    let bars: Value = match period.as_str() {
        "day" => json!(chart::day_bars(&st.cfg, &code, &date, count).map_err(internal)?),
        "week" => json!(chart::week_bars(&st.cfg, &code, &date, count).map_err(internal)?),
        "5m" => {
            // 多日 5m：取 cutoff 所在的那一根；取不到就回退日 K
            let single = market::bars_5m_multi(&st.cfg.db_path, &[code.clone()], &cutoff)
                .map_err(internal)?
                .remove(&code);
            match single {
                Some(v) => json!(v),
                None => json!(chart::day_bars(&st.cfg, &code, &date, count).map_err(internal)?),
            }
        }
        // 当日 5 分钟 K：固定 48 槽，cutoff 之后的槽留空，横轴不随 tick 伸缩
        "m5" => json!(chart::intraday_padded(&st.cfg, &conn, &code, &date, cut).map_err(internal)?),
        "intraday" => json!(chart::intraday_padded(&st.cfg, &conn, &code, &date, cut).map_err(internal)?),
        "m5d" => json!(chart::day_ticks_multi(&st.cfg, &conn, &code, &date, count.clamp(1, 10), cut).map_err(internal)?),
        "intraday5" => json!(chart::intraday_5day(&st.cfg, &conn, &code, &date, 5, cut).map_err(internal)?),
        _ => return Err(bad("period 只能是 day/week/m5/m5d/intraday/intraday5")),
    };
    let synthetic = chart::is_index(&st.cfg, &code) && period.starts_with("intraday");
    Ok(Json(json!({
        "code": code, "period": period, "date": date,
        "synthetic": synthetic, "bars": bars,
    })))
}

async fn quote(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let save_id = qi(&q, "save_id", 0);
    let code = qp(&q, "code").ok_or_else(|| bad("缺少 code"))?;
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let mut cutoff = save.current_ts.clone();
    if cutoff.ends_with("09:30:00") {
        let first = matcher::first_date(&conn, &save)
            .ok()
            .flatten()
            .unwrap_or_else(|| cutoff.chars().take(10).collect());
        let d = chart::prev_date(&conn, &first).unwrap_or_else(|| first.clone());
        cutoff = format!("{d} 15:00:00");
    }
    let q2 = chart::quote_snapshot(&st.cfg, &conn, &code, &cutoff).map_err(internal)?;
    Ok(Json(serde_json::to_value(q2).unwrap_or(Value::Null)))
}

async fn indices(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let save_id = qi(&q, "save_id", 0);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let cutoff = save.current_ts.clone();
    let mut date = cutoff.chars().take(10).collect::<String>();
    if cutoff.ends_with("09:30:00") {
        let first = matcher::first_date(&conn, &save).ok().flatten().unwrap_or(date.clone());
        date = chart::prev_date(&conn, &first).unwrap_or(date);
    }
    let list = chart::index_quotes(&conn, &date).map_err(internal)?;
    Ok(Json(json!({ "date": date, "indices": list })))
}

async fn market_stats(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let save_id = qi(&q, "save_id", 0);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    saves::ensure_owner(&conn, user.id, save_id).map_err(|e| not_found(e.to_string()))?;
    let save = matcher::get_save(&conn, save_id).map_err(|e| not_found(e.to_string()))?;
    let cutoff = save.current_ts.clone();
    let mut date = cutoff.chars().take(10).collect::<String>();
    let preopen = cutoff.ends_with("09:30:00");
    if preopen {
        let first = matcher::first_date(&conn, &save).ok().flatten().unwrap_or(date.clone());
        date = chart::prev_date(&conn, &first).unwrap_or(date);
    }
    let bs = stats::board_stats(&st.cfg, &date).map_err(internal)?;
    let mut v = serde_json::to_value(bs).unwrap_or_default();
    v["preopen"] = json!(preopen);
    Ok(Json(v))
}

// ---------------- 交易 ----------------

async fn place_order(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let req = matcher::OrderReq {
        code: body.get("code").and_then(|x| x.as_str()).unwrap_or("").into(),
        side: body.get("side").and_then(|x| x.as_str()).unwrap_or("").into(),
        order_type: body
            .get("order_type")
            .and_then(|x| x.as_str())
            .unwrap_or("limit")
            .into(),
        price: body.get("price").and_then(|x| x.as_f64()),
        qty: body.get("qty").and_then(|x| x.as_i64()).unwrap_or(0),
        trigger_kind: body.get("trigger_kind").and_then(|x| x.as_str()).map(|s| s.to_string()),
        trigger_value: body.get("trigger_value").and_then(|x| x.as_f64()),
        exec_kind: body.get("exec_kind").and_then(|x| x.as_str()).map(|s| s.to_string()),
        exec_price: body.get("exec_price").and_then(|x| x.as_f64()),
    };
    let res = matcher::place_order(&st.cfg, save_id, req).map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn cancel_order(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((save_id, order_id)): Path<(i64, i64)>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    matcher::cancel_order(&st.cfg, save_id, order_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn list_orders(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    let status = qp(&q, "status");
    let list = matcher::order_list(&conn, &st.cfg.db_path, save_id, status.as_deref())
        .map_err(|e| internal(e.to_string()))?;
    Ok(Json(json!({ "orders": list })))
}

async fn list_trades(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let limit = qi(&q, "limit", 200);
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    let mut stmt = conn
        .prepare("SELECT * FROM trades WHERE save_id=? ORDER BY ts DESC, id DESC LIMIT ?")
        .map_err(internal)?;
    let names: HashMap<String, String> = market::symbols(&st.cfg.db_path)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.code, s.name.unwrap_or_default()))
        .collect();
    let rows: Vec<Value> = stmt
        .query_map(rusqlite::params![save_id, limit], |r| {
            let code: String = r.get("code")?;
            Ok(json!({
                "id": r.get::<_, i64>("id")?,
                "save_id": r.get::<_, i64>("save_id")?,
                "order_id": r.get::<_, i64>("order_id")?,
                "code": code,
                "side": r.get::<_, String>("side")?,
                "price": r.get::<_, f64>("price")?,
                "qty": r.get::<_, i64>("qty")?,
                "amount": r.get::<_, f64>("amount")?,
                "fee": r.get::<_, f64>("fee")?,
                "ts": r.get::<_, String>("ts")?,
            }))
        })
        .map_err(internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(internal)?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|mut v| {
            let c = v["code"].as_str().unwrap_or("").to_string();
            v["name"] = json!(names.get(&c).cloned().unwrap_or_default());
            v
        })
        .collect();
    Ok(Json(json!({ "trades": out })))
}

async fn trade_marks(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    let code = qp(&q, "code");
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    let names: HashMap<String, String> = market::symbols(&st.cfg.db_path)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.code, s.name.unwrap_or_default()))
        .collect();
    let sql = match &code {
        Some(_) => "SELECT * FROM trades WHERE save_id=? AND code=? ORDER BY ts, id",
        None => "SELECT * FROM trades WHERE save_id=? ORDER BY ts, id",
    };
    let mut stmt = conn.prepare(sql).map_err(internal)?;
    let mapper = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
        let code: String = r.get("code")?;
        let side: String = r.get("side")?;
        let qty: i64 = r.get("qty")?;
        let amount: f64 = r.get("amount")?;
        let fee: f64 = r.get("fee")?;
        let eff = if side == "buy" {
            (amount + fee) / qty as f64
        } else {
            (amount - fee) / qty as f64
        };
        Ok(json!({
            "ts": r.get::<_, String>("ts")?,
            "code": code,
            "side": side,
            "price": round3(r.get::<_, f64>("price")?),
            "qty": qty,
            "fee": round2(fee),
            "eff_price": round3(eff),
        }))
    };
    let mut marks: Vec<Value> = if let Some(c) = &code {
        stmt.query_map(rusqlite::params![save_id, c], mapper)
            .map_err(internal)?
            .collect::<rusqlite::Result<_>>()
            .map_err(internal)?
    } else {
        stmt.query_map(rusqlite::params![save_id], mapper)
            .map_err(internal)?
            .collect::<rusqlite::Result<_>>()
            .map_err(internal)?
    };
    for m in marks.iter_mut() {
        let c = m["code"].as_str().unwrap_or("").to_string();
        m["name"] = json!(names.get(&c).cloned().unwrap_or_default());
    }
    let pos = matcher::open_positions(&conn, save_id).unwrap_or_default();
    let holdings: Vec<Value> = pos
        .iter()
        .map(|p| {
            json!({
                "code": p.code, "name": names.get(&p.code).cloned().unwrap_or_default(),
                "qty": p.qty, "avail_qty": p.avail_qty,
                "cost": round3(p.cost), "updated_ts": p.updated_ts,
            })
        })
        .collect();
    Ok(Json(json!({ "marks": marks, "holdings": holdings })))
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

// ---------------- 自选 ----------------

async fn get_watch(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(save_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let save = owned_save(&st, &headers, save_id)?;
    let list = saves::watchlist(&st.cfg, save_id).map_err(|e| internal(e.to_string()))?;
    let conn = db::open(&st.cfg.db_path).map_err(internal)?;
    let mut cutoff = save.current_ts.clone();
    if cutoff.ends_with("09:30:00") {
        let first = matcher::first_date(&conn, &save)
            .ok()
            .flatten()
            .unwrap_or_else(|| cutoff.chars().take(10).collect());
        let d = chart::prev_date(&conn, &first).unwrap_or(first);
        cutoff = format!("{d} 15:00:00");
    }
    let date = cutoff.chars().take(10).collect::<String>();
    let mut out: Vec<Value> = Vec::new();
    for w in list {
        let quote = chart::quote_snapshot(&st.cfg, &conn, &w.code, &cutoff)
            .ok()
            .flatten()
            .and_then(|q| serde_json::to_value(q).ok())
            .unwrap_or(Value::Null);
        let bars = chart::intraday_padded(&st.cfg, &conn, &w.code, &date, Some(cutoff.as_str()))
            .unwrap_or_default();
        out.push(json!({
            "code": w.code, "name": w.name, "added_at": w.added_at,
            "quote": quote, "bars": bars,
        }));
    }
    Ok(Json(json!({ "watch": out, "date": date })))
}

async fn add_watch(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((save_id, code)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    saves::add_watch(&st.cfg, save_id, &code).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn remove_watch(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((save_id, code)): Path<(i64, String)>,
) -> Result<Json<Value>, ApiErr> {
    owned_save(&st, &headers, save_id)?;
    saves::remove_watch(&st.cfg, save_id, &code).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------- 联机对战 ----------------

async fn g_list(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let list = games::list_open_games(&st.cfg, Some(user.id)).map_err(|e| internal(e.to_string()))?;
    Ok(Json(json!({ "games": list })))
}

async fn g_create(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let req = games::CreateGameReq {
        title: body.get("title").and_then(|x| x.as_str()).unwrap_or("对战").into(),
        code: body.get("code").and_then(|x| x.as_str()).map(|s| s.to_string()),
        start_date: body.get("start_date").and_then(|x| x.as_str()).unwrap_or("").into(),
        end_date: body.get("end_date").and_then(|x| x.as_str()).map(|s| s.to_string()),
        days: body.get("days").and_then(|x| x.as_i64()),
        time_limit_sec: body.get("time_limit_sec").and_then(|x| x.as_i64()).unwrap_or(600),
        initial_cash: body.get("initial_cash").and_then(|x| x.as_f64()),
    };
    let v = games::create_game(&st.cfg, user.id, req).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_detail(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_detail(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_join(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::join_game(&st.cfg, user.id, game_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_join_code(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let code = body.get("invite_code").and_then(|x| x.as_str()).unwrap_or("");
    let v = games::join_by_code(&st.cfg, user.id, code).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_start(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::start_game(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_advance(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    if games::check_settle(&st.cfg, game_id).unwrap_or(false) {
        return Err(bad("本局已结算"));
    }
    let v = games::advance_member(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_state(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    // 轮询接口：结算异常不能打成 500，否则前端整页卡死
    let _ = games::check_settle(&st.cfg, game_id);
    let v = games::game_state(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_marks(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_marks(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_result(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_result(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_bars(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_bars(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "bars": v })))
}

async fn g_price5m(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_price5m(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_watch(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let target = qi(&q, "user_id", 0);
    let period = qp(&q, "period").unwrap_or_else(|| "m5".into());
    let count = qi(&q, "count", 48);
    let v = games::game_watch(&st.cfg, game_id, user.id, target, &period, count)
        .map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_replay(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::game_replay(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

/// 房主解散房间（只允许还没开始的）
async fn g_delete(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let v = games::delete_game(&st.cfg, user.id, game_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

async fn g_settle(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let d = games::game_detail(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    if d["is_host"].as_bool() != Some(true) {
        return Err(ApiErr(StatusCode::FORBIDDEN, "只有房主能提前结束".into()));
    }
    let v = games::settle_game(&st.cfg, game_id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(v))
}

// ---------------- 数据管理 ----------------

async fn d_status(State(st): State<Arc<AppState>>) -> Result<Json<Value>, ApiErr> {
    let s = datafetch::status(&st.cfg).map_err(internal)?;
    let mut v = serde_json::to_value(s).unwrap_or_default();
    // 行情索引还在后台建，这期间推进一根会很慢，前端得提示用户等一下
    v["index_building"] = json!(index_building());
    Ok(Json(v))
}

async fn d_presets() -> Result<Json<Value>, ApiErr> {
    let p = datafetch::presets();
    Ok(Json(json!({ "all": p.all, "presets": p.presets })))
}

async fn d_progress() -> Result<Json<Value>, ApiErr> {
    Ok(Json(serde_json::to_value(datafetch::progress()).unwrap_or_default()))
}

async fn d_fetch(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    current_user(&st, &headers)?;
    let mut codes: Vec<String> = body
        .get("codes")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if let Some(preset) = body.get("preset").and_then(|x| x.as_str()) {
        let p = datafetch::presets();
        if let Some(grp) = p.presets.iter().find(|g| g.key == preset) {
            codes.extend(grp.codes.iter().cloned());
        }
    }
    // 去重保序
    let mut seen = std::collections::HashSet::new();
    let codes: Vec<String> = codes.into_iter().filter(|c| !c.is_empty() && seen.insert(c.clone())).collect();
    if codes.is_empty() {
        return Err(bad("没有选中任何股票"));
    }
    let start = body
        .get("start")
        .and_then(|x| x.as_str())
        .unwrap_or("2025-04-17")
        .to_string();
    let end = body
        .get("end")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(datafetch::today);
    let p = datafetch::start(&st.cfg, codes, &start, &end).map_err(bad)?;
    Ok(Json(serde_json::to_value(p).unwrap_or_default()))
}

async fn d_update(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    current_user(&st, &headers)?;
    let mut codes: Vec<String> = body
        .get("codes")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if let Some(preset) = body.get("preset").and_then(|x| x.as_str()) {
        let p = datafetch::presets();
        if let Some(grp) = p.presets.iter().find(|g| g.key == preset) {
            codes.extend(grp.codes.iter().cloned());
        }
    }
    // 没指定就更新库里现有的全部股票
    if codes.is_empty() {
        if let Ok(conn) = rusqlite::Connection::open(&st.cfg.db_path) {
            if let Ok(mut stmt) = conn.prepare("SELECT DISTINCT code FROM bars_5m") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    codes = rows.filter_map(|r| r.ok()).collect();
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let codes: Vec<String> = codes.into_iter().filter(|c| !c.is_empty() && seen.insert(c.clone())).collect();
    if codes.is_empty() {
        return Err(bad("库里还没有任何股票，先下载或导入数据包"));
    }
    let end = body
        .get("end")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(datafetch::today);
    let p = datafetch::start_update(&st.cfg, codes, &end).map_err(bad)?;
    Ok(Json(serde_json::to_value(p).unwrap_or_default()))
}

async fn d_stop(State(_st): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiErr> {
    let _ = &headers;
    datafetch::stop();
    Ok(Json(json!({ "ok": true })))
}

async fn d_calendar(State(st): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<Value>, ApiErr> {
    current_user(&st, &headers)?;
    let n = datafetch::rebuild_calendar(&st.cfg).map_err(bad)?;
    Ok(Json(json!({ "ok": true, "ticks": n })))
}

// ---------------- 静态资源（前端 dist） ----------------

fn mime_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "map" => "application/json",
        _ => "application/octet-stream",
    }
}

async fn spa(State(st): State<Arc<AppState>>, uri: Uri) -> Response {
    let Some(dist) = &st.dist else {
        return (StatusCode::NOT_FOUND, "frontend not bundled").into_response();
    };
    let rel = uri.path().trim_start_matches('/');
    // /assets/* 长缓存；其余走 no-cache；找不到就回退 index.html
    if !rel.is_empty() {
        let f = dist.join(rel);
        if f.is_file() && f.starts_with(dist) {
            if let Ok(bytes) = std::fs::read(&f) {
                let cache = if rel.starts_with("assets/") {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                };
                return (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, mime_of(rel)),
                        (header::CACHE_CONTROL, cache),
                    ],
                    bytes,
                )
                    .into_response();
            }
        }
    }
    let index = dist.join("index.html");
    match std::fs::read(&index) {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store, must-revalidate"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "index.html not found").into_response(),
    }
}

// ---------------- 合并推进 ----------------

/// 一次调用拿到推进后需要的全部数据。
///
/// Android 上每次 invoke 都是一次跨进程桥调用，一根 tick 拆成
/// advance / saves / chart / quote / pool / indices 六次来回，
/// 固定开销叠五六遍，手感就被桥的开销锁死在 1 秒以上。
/// 这里把它们压成一次。
#[derive(serde::Deserialize)]
struct TickReq {
    save_id: i64,
    code: String,
    #[serde(default)]
    period: Option<String>,
    #[serde(default)]
    count: Option<i64>,
    /// true = 顺带推进一根
    #[serde(default)]
    advance: bool,
    /// 是否带股票池（手机竖屏可以不要）
    #[serde(default = "yes")]
    pool: bool,
    /// 是否带买卖点与持仓
    #[serde(default)]
    marks: bool,
    /// 是否带成交明细
    #[serde(default)]
    trades: bool,
}

fn yes() -> bool { true }

async fn tick(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TickReq>,
) -> Result<Json<Value>, ApiErr> {
    let save_id = body.save_id;
    owned_save(&st, &headers, save_id)?;

    let adv = if body.advance {
        Some(
            serde_json::to_value(matcher::advance(&st.cfg, save_id).map_err(|e| bad(e.to_string()))?)
                .unwrap_or_default(),
        )
    } else {
        None
    };

    let mut base: HashMap<String, String> = HashMap::new();
    base.insert("save_id".into(), save_id.to_string());

    let mut cq = base.clone();
    cq.insert("code".into(), body.code.clone());
    cq.insert("period".into(), body.period.clone().unwrap_or_else(|| "m5".into()));
    cq.insert("count".into(), body.count.unwrap_or(48).to_string());

    let mut qq = base.clone();
    qq.insert("code".into(), body.code.clone());

    let mut mq = base.clone();
    mq.insert("code".into(), body.code.clone());

    let mut tq = base.clone();
    tq.insert("limit".into(), "200".into());

    // 分项计时：真机上一根 tick 慢，先看清是哪一段慢，别再靠猜。
    let t_all = std::time::Instant::now();
    let t = std::time::Instant::now();
    let detail = save_detail(State(st.clone()), headers.clone(), Path(save_id)).await?;
    let detail_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let chartv = chart_data(State(st.clone()), headers.clone(), Query(cq)).await?;
    let chart_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let quotep = quote(State(st.clone()), headers.clone(), Query(qq)).await?;
    let quote_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let indv = indices(State(st.clone()), headers.clone(), Query(base.clone())).await?;
    let indices_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let poolv = if body.pool {
        Some(pool(State(st.clone()), headers.clone(), Query(base)).await?)
    } else {
        None
    };
    let pool_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let marksv = if body.marks {
        Some(trade_marks(State(st.clone()), headers.clone(), Path(save_id), Query(mq)).await?)
    } else {
        None
    };
    let marks_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let tradesv = if body.trades {
        Some(list_trades(State(st.clone()), headers.clone(), Path(save_id), Query(tq)).await?)
    } else {
        None
    };
    let trades_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[qgperf] tick detail={detail_ms:.1} chart={chart_ms:.1} quote={quote_ms:.1} indices={indices_ms:.1} pool={pool_ms:.1} marks={marks_ms:.1} trades={trades_ms:.1} total={:.1}ms",
        t_all.elapsed().as_secs_f64() * 1000.0
    );

    Ok(Json(json!({
        "advance": adv,
        "detail": detail.0,
        "chart": chartv.0,
        "quote": quotep.0,
        "indices": indv.0,
        "pool": poolv.map(|p| p.0),
        "marks": marksv.map(|p| p.0),
        "trades": tradesv.map(|p| p.0),
    })))
}

/// 联机对战的合并推进：推进走 games::advance_member（要处理时限与结算），
/// 其余同单机 tick，另加一份所有人的买卖点。
#[derive(serde::Deserialize)]
struct GTickReq {
    save_id: i64,
    code: String,
    #[serde(default)]
    period: Option<String>,
    #[serde(default)]
    count: Option<i64>,
    #[serde(default)]
    advance: bool,
    #[serde(default = "yes")]
    pool: bool,
    #[serde(default)]
    marks: bool,
    #[serde(default)]
    trades: bool,
}

async fn g_tick(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(game_id): Path<i64>,
    Json(body): Json<GTickReq>,
) -> Result<Json<Value>, ApiErr> {
    let user = current_user(&st, &headers)?;
    let adv = if body.advance {
        // 轮询/推进接口不能把结算异常打成 500
        if games::check_settle(&st.cfg, game_id).unwrap_or(false) {
            return Err(bad("本局已结算"));
        }
        Some(
            serde_json::to_value(
                games::advance_member(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?,
            )
            .unwrap_or_default(),
        )
    } else {
        None
    };

    let save_id = body.save_id;
    let mut base: HashMap<String, String> = HashMap::new();
    base.insert("save_id".into(), save_id.to_string());

    let mut cq = base.clone();
    cq.insert("code".into(), body.code.clone());
    cq.insert("period".into(), body.period.clone().unwrap_or_else(|| "m5".into()));
    cq.insert("count".into(), body.count.unwrap_or(48).to_string());

    let mut qq = base.clone();
    qq.insert("code".into(), body.code.clone());

    let mut mq = base.clone();
    mq.insert("code".into(), body.code.clone());

    let mut tq = base.clone();
    tq.insert("limit".into(), "200".into());

    let detail = save_detail(State(st.clone()), headers.clone(), Path(save_id)).await?;
    let chartv = chart_data(State(st.clone()), headers.clone(), Query(cq)).await?;
    let quotep = quote(State(st.clone()), headers.clone(), Query(qq)).await?;
    let indv = indices(State(st.clone()), headers.clone(), Query(base.clone())).await?;
    let poolv = if body.pool {
        Some(pool(State(st.clone()), headers.clone(), Query(base)).await?)
    } else {
        None
    };
    let marksv = if body.marks {
        Some(trade_marks(State(st.clone()), headers.clone(), Path(save_id), Query(mq)).await?)
    } else {
        None
    };
    let tradesv = if body.trades {
        Some(list_trades(State(st.clone()), headers.clone(), Path(save_id), Query(tq)).await?)
    } else {
        None
    };
    let gmarks = games::game_marks(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;
    let statev = games::game_state(&st.cfg, game_id, user.id).map_err(|e| bad(e.to_string()))?;

    Ok(Json(json!({
        "advance": adv,
        "detail": detail.0,
        "chart": chartv.0,
        "quote": quotep.0,
        "indices": indv.0,
        "pool": poolv.map(|p| p.0),
        "marks": marksv.map(|p| p.0),
        "trades": tradesv.map(|p| p.0),
        "game_marks": gmarks,
        "state": statev,
    })))
}

// ---------------- 组装 ----------------

/// 允许跨域：Android WebView 的页面源是 http://tauri.localhost，
/// 访问 http://127.0.0.1:{port} 的 API 属于跨域，必须放行。
fn cors_layer() -> tower_http::cors::CorsLayer {
    use axum::http::{header, Method};
    tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::Any)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT])
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(|| async { Json(json!({ "ok": true })) }))
        .route("/api/register", post(register))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/saves", get(list_saves).post(create_save))
        .route("/api/saves/{save_id}", get(save_detail).delete(delete_save))
        .route("/api/saves/{save_id}/advance", post(advance))
        // 推进 + 账户 + 图 + 报价 + 指数 + 股票池，一次桥调用拿全
        .route("/api/tick", post(tick))
        .route("/api/saves/{save_id}/settle", post(settle))
        .route("/api/saves/{save_id}/report", get(get_report))
        .route("/api/saves/{save_id}/orders", get(list_orders).post(place_order))
        .route("/api/saves/{save_id}/orders/{order_id}", delete(cancel_order))
        .route("/api/saves/{save_id}/trades", get(list_trades))
        .route("/api/saves/{save_id}/marks", get(trade_marks))
        .route("/api/saves/{save_id}/watch", get(get_watch))
        .route("/api/saves/{save_id}/watch/{code}", post(add_watch).delete(remove_watch))
        .route("/api/market/symbols", get(symbols))
        .route("/api/market/klines", get(klines))
        .route("/api/market/pool", get(pool))
        .route("/api/market/search", get(search))
        .route("/api/market/chart", get(chart_data))
        .route("/api/market/quote", get(quote))
        .route("/api/market/indices", get(indices))
        .route("/api/market/stats", get(market_stats))
        .route("/api/me", get(me).post(update_me))
        .route("/api/me/matches", get(my_matches))
        .route("/api/me/self", get(self_payload))
        .route("/api/account/sync", post(sync_account))
        .route("/api/games", get(g_list).post(g_create))
        .route("/api/games/join", post(g_join_code))
        .route("/api/games/{game_id}", get(g_detail))
        .route("/api/games/{game_id}/join", post(g_join))
        .route("/api/games/{game_id}/start", post(g_start))
        .route("/api/games/{game_id}/advance", post(g_advance))
        // 联机：推进 + 状态 + 图 + 买卖点，一次桥调用拿全
        .route("/api/games/{game_id}/tick", post(g_tick))
        .route("/api/games/{game_id}/state", get(g_state))
        .route("/api/games/{game_id}/marks", get(g_marks))
        .route("/api/games/{game_id}/result", get(g_result))
        .route("/api/games/{game_id}/bars", get(g_bars))
        .route("/api/games/{game_id}/price5m", get(g_price5m))
        .route("/api/games/{game_id}/watch", get(g_watch))
        .route("/api/games/{game_id}/replay", get(g_replay))
        .route("/api/games/{game_id}/settle", post(g_settle))
        .route("/api/games/{game_id}", delete(g_delete))
        .route("/api/data/status", get(d_status))
        .route("/api/data/presets", get(d_presets))
        .route("/api/data/progress", get(d_progress))
        .route("/api/data/fetch", post(d_fetch))
        .route("/api/data/update", post(d_update))
        .route("/api/data/stop", post(d_stop))
        .route("/api/data/calendar", post(d_calendar))
        .fallback(spa)
        .layer(cors_layer())
        .with_state(state)
}


/// 绑定 127.0.0.1:0 拿一个空闲端口，返回 (listener, port)
pub async fn bind_ephemeral() -> std::io::Result<(tokio::net::TcpListener, u16)> {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = l.local_addr()?.port();
    Ok((l, port))
}

/// 用给定的 AppState 起服务（调用方负责已经 bind 好 listener）
pub async fn serve(listener: tokio::net::TcpListener, state: std::sync::Arc<AppState>) -> anyhow::Result<()> {
    let app = build_router(state);
    axum::serve(listener, app).await?;
    Ok(())
}

/// 构造一个 AppState（db 已 init）
pub fn make_state(db_path: String, dist: Option<std::path::PathBuf>, port: u16) -> anyhow::Result<std::sync::Arc<AppState>> {
    db::init_db(&db_path)?;
    ensure_indexes_bg(db_path.clone());
    // 数据状态（COUNT(DISTINCT code) 等）在 745MB 库上冷启动要好几秒，
    // 启动后后台先算好写进缓存表，等首页来问时直接命中
    {
        let p = db_path.clone();
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            let cfg = config::Config::new(&p);
            let _ = datafetch::status(&cfg);
            println!("[qgperf] status warm {:.1}s", t.elapsed().as_secs_f64());
        });
    }
    let mut cfg = config::Config::new(db_path);
    cfg.port = port;
    Ok(std::sync::Arc::new(AppState { cfg, dist }))
}

/// 命令行入口：读环境变量 / 参数后启动
pub async fn run_from_env() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let db_path = std::env::var("QGAME_DB").ok().or_else(|| args.next());
    let db_path = db_path.unwrap_or_else(|| "data/game.db".to_string());
    let dist = std::env::var("QGAME_DIST").ok().map(PathBuf::from);
    let host = std::env::var("QGAME_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = std::env::var("QGAME_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8013);

    db::init_db(&db_path)?;

    let mut cfg = config::Config::new(db_path);
    cfg.host = host.clone();
    cfg.port = port;
    let state = Arc::new(AppState { cfg, dist });
    let app = build_router(state);

    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("retick listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
