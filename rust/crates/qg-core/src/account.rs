//! 账号资料与对战战绩。
//!
//! 每台设备各存一份自己的库：本地注册的账号、头像、昵称、打过多少局。
//! 联机时房主只保管「这一局」的对局数据，打完后结果会各自落回本机。

use crate::auth::{AuthError, User};
use crate::{config, db};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

type R<T> = Result<T, AuthError>;

fn aerr<T>(m: impl Into<String>) -> R<T> {
    Err(AuthError(m.into()))
}

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: i64,
    pub username: String,
    pub nickname: String,
    pub avatar: String,
    pub matches: i64,
    pub wins: i64,
    pub avg_pnl_pct: f64,
    pub best_rank: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MatchRecord {
    pub game_id: i64,
    pub code: String,
    pub title: String,
    pub rank: i64,
    pub final_nav: f64,
    pub pnl_pct: f64,
    pub days: i64,
    pub played_at: String,
}

/// 读取账号资料 + 战绩汇总
pub fn profile(cfg: &config::Config, user_id: i64) -> R<Profile> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT id, username, nickname, avatar FROM users WHERE id=?",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    let Some((id, username, nickname, avatar)) = row else { return aerr("账号不存在") };
    let (matches, wins, avg, best): (i64, i64, f64, Option<i64>) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(rank=1),0), COALESCE(AVG(pnl_pct),0), MIN(rank) \
             FROM match_records WHERE user_id=?",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| AuthError(e.to_string()))?;
    Ok(Profile {
        id,
        username,
        nickname: if nickname.is_empty() { String::new() } else { nickname },
        avatar,
        matches,
        wins,
        avg_pnl_pct: crate::matcher::round2(avg),
        best_rank: best,
    })
}

/// 供本机同步用：当前账号的用户名、昵称、头像（密码由前端在登录时暂存）
pub fn self_payload(cfg: &config::Config, user_id: i64) -> R<serde_json::Value> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT username, nickname, avatar FROM users WHERE id=?",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    let Some((username, nickname, avatar)) = row else { return aerr("账号不存在") };
    Ok(serde_json::json!({
        "username": username,
        "nickname": nickname,
        "avatar": avatar,
    }))
}

/// 更新昵称 / 头像（传 None 表示不改）
pub fn update_profile(
    cfg: &config::Config,
    user_id: i64,
    nickname: Option<&str>,
    avatar: Option<&str>,
) -> R<Profile> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    if let Some(n) = nickname {
        let n = n.trim();
        if n.chars().count() > 12 {
            return aerr("昵称最长 12 个字");
        }
        conn.execute("UPDATE users SET nickname=? WHERE id=?", params![n, user_id])
            .map_err(|e| AuthError(e.to_string()))?;
    }
    if let Some(a) = avatar {
        // 头像按 data URL 存，限制 400KB 以内防止库膨胀
        if a.len() > 400 * 1024 {
            return aerr("头像太大了（限 400KB）");
        }
        conn.execute("UPDATE users SET avatar=? WHERE id=?", params![a, user_id])
            .map_err(|e| AuthError(e.to_string()))?;
    }
    drop(conn);
    profile(cfg, user_id)
}

/// 联机加入方：只按用户名认人，不校验密码、不建副本。
///
/// 房主库里有这个名字就复用（沿用其战绩），没有就建一个。
pub fn lan_user(cfg: &config::Config, username: &str) -> R<User> {
    let username = username.trim();
    if username.is_empty() || username.chars().count() > 20 {
        return aerr("用户名不合法");
    }
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT id, username, nickname, avatar FROM users WHERE username=?",
            params![username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    if let Some((id, name, nick, av)) = row {
        return Ok(User { id, username: name, nickname: nick, avatar: av });
    }
    conn.execute(
        "INSERT INTO users(username, password_hash, created_at, nickname, avatar) VALUES(?,?,?,?,?)",
        params![username, "lan", crate::matcher::now_iso(), "", ""],
    )
    .map_err(|e| AuthError(e.to_string()))?;
    Ok(User { id: conn.last_insert_rowid(), username: username.into(), nickname: String::new(), avatar: String::new() })
}

/// 联机加入时把本机账号登记到房主的库，返回房主签发的 token。
///
/// 联机是朋友之间自用：不校验密码、不建 xxx-2 副本。
/// 用户名已经存在就直接认人（更新昵称/头像），不存在才新建。
pub fn sync_user(
    cfg: &config::Config,
    username: &str,
    nickname: &str,
    avatar: &str,
) -> R<(String, User)> {
    let username = username.trim();
    if username.is_empty() || username.chars().count() > 20 {
        return aerr("用户名不合法");
    }
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;

    let existing: Option<i64> = conn
        .query_row("SELECT id FROM users WHERE username=?", params![username], |r| r.get(0))
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;

    let uid = match existing {
        Some(id) => id,
        None => {
            // 新来的朋友：随便给个不会被验的密码，只是满足列的非空约束
            conn.execute(
                "INSERT INTO users(username, password_hash, created_at, nickname, avatar) VALUES(?,?,?,?,?)",
                params![username, "lan-sync", crate::matcher::now_iso(), nickname, avatar],
            )
            .map_err(|e| AuthError(e.to_string()))?;
            conn.last_insert_rowid()
        }
    };

    // 资料同步过来就更新，保持和本机一致
    if !nickname.is_empty() || !avatar.is_empty() {
        conn.execute(
            "UPDATE users SET nickname=CASE WHEN ?='' THEN nickname ELSE ? END,              avatar=CASE WHEN ?='' THEN avatar ELSE ? END WHERE id=?",
            params![nickname, nickname, avatar, avatar, uid],
        )
        .map_err(|e| AuthError(e.to_string()))?;
    }

    let token = crate::auth::issue_token(cfg, uid)?;
    let (name, nick, av): (String, String, String) = conn
        .query_row("SELECT username, nickname, avatar FROM users WHERE id=?", params![uid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| AuthError(e.to_string()))?;
    Ok((token, User { id: uid, username: name, nickname: nick, avatar: av }))
}

/// 写一条对战结果
pub fn record_match(
    cfg: &config::Config,
    user_id: i64,
    game_id: i64,
    code: &str,
    title: &str,
    rank: i64,
    final_nav: f64,
    pnl_pct: f64,
    days: i64,
) -> R<()> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let dup: Option<i64> = conn
        .query_row(
            "SELECT id FROM match_records WHERE user_id=? AND game_id=?",
            params![user_id, game_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    if dup.is_some() {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO match_records(user_id,game_id,code,title,rank,final_nav,pnl_pct,days,played_at) \
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![user_id, game_id, code, title, rank, final_nav, pnl_pct, days, crate::matcher::now_iso()],
    )
    .map_err(|e| AuthError(e.to_string()))?;
    Ok(())
}

/// 最近战绩
pub fn recent_matches(cfg: &config::Config, user_id: i64, limit: i64) -> R<Vec<MatchRecord>> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let rows = conn
        .prepare(
            "SELECT game_id, code, title, rank, final_nav, pnl_pct, days, played_at \
             FROM match_records WHERE user_id=? ORDER BY id DESC LIMIT ?",
        )
        .map_err(|e| AuthError(e.to_string()))?
        .query_map(params![user_id, limit], |r| {
            Ok(MatchRecord {
                game_id: r.get(0)?,
                code: r.get(1)?,
                title: r.get(2)?,
                rank: r.get(3)?,
                final_nav: r.get(4)?,
                pnl_pct: r.get(5)?,
                days: r.get(6)?,
                played_at: r.get(7)?,
            })
        })
        .map_err(|e| AuthError(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| AuthError(e.to_string()))?;
    Ok(rows)
}
