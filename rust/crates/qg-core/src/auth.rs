//! 用户认证。
//! 密码：PBKDF2-HMAC-SHA256，200000 轮，格式 `pbkdf2$200000$<salt_hex>$<digest_hex>`。
//! 用 sha2 手写 HMAC/PBKDF2，不引额外依赖。

use crate::config;
use crate::db;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

pub const ITERATIONS: u32 = 200_000;

#[derive(Debug)]
pub struct AuthError(pub String);
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for AuthError {}

type R<T> = Result<T, AuthError>;
fn aerr<T>(m: impl Into<String>) -> R<T> {
    Err(AuthError(m.into()))
}

/// HMAC-SHA256（RFC 2104）
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let mut h = Sha256::new();
        h.update(key);
        let d = h.finalize();
        k[..32].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

/// PBKDF2-HMAC-SHA256，输出 32 字节（dkLen = hLen，单块）
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = salt.to_vec();
    salt_block.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 从 /dev/urandom 取随机字节（不引入 rand 依赖）
fn random_bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}

pub fn hash_password(password: &str) -> String {
    let salt = random_bytes(16);
    let dk = pbkdf2_sha256(password.as_bytes(), hex(&salt).as_bytes(), ITERATIONS);
    format!("pbkdf2${ITERATIONS}${}${}", hex(&salt), hex(&dk))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2" {
        return false;
    }
    let Ok(iters) = parts[1].parse::<u32>() else { return false };
    let (salt, digest) = (parts[2], parts[3]);
    let dk = pbkdf2_sha256(password.as_bytes(), salt.as_bytes(), iters);
    // 常数时间比较
    let a = hex(&dk);
    if a.len() != digest.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(digest.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

pub fn register(cfg: &config::Config, username: &str, password: &str) -> R<i64> {
    let username = username.trim();
    let ulen = username.chars().count();
    if ulen < 2 || ulen > 20 {
        return aerr("用户名需 2~20 个字符");
    }
    if password.chars().count() < 6 {
        return aerr("密码至少 6 位");
    }
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let exists: Option<i64> = conn
        .query_row("SELECT id FROM users WHERE username=?", params![username], |r| r.get(0))
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    if exists.is_some() {
        return aerr("用户名已存在");
    }
    conn.execute(
        "INSERT INTO users(username, password_hash, created_at) VALUES(?,?,?)",
        params![username, hash_password(password), now_iso()],
    )
    .map_err(|e| AuthError(e.to_string()))?;
    Ok(conn.last_insert_rowid())
}

/// 返回 (token, user_id)
pub fn login(cfg: &config::Config, username: &str, password: &str) -> R<(String, i64)> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, password_hash FROM users WHERE username=?",
            params![username.trim()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    let Some((uid, hash)) = row else { return aerr("用户名或密码错误") };
    if !verify_password(password, &hash) {
        return aerr("用户名或密码错误");
    }
    let token = issue_token(cfg, uid)?;
    Ok((token, uid))
}

/// 为用户签发一个 30 天有效的 token
pub fn issue_token(cfg: &config::Config, uid: i64) -> R<String> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let token = hex(&random_bytes(32)); // 64 hex 字符，等价 token_urlsafe 强度
    let now = chrono::Local::now();
    let exp = now + chrono::Duration::days(config::TOKEN_TTL_DAYS);
    conn.execute(
        "INSERT INTO tokens(token, user_id, created_at, expires_at) VALUES(?,?,?,?)",
        params![
            token,
            uid,
            now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            exp.format("%Y-%m-%dT%H:%M:%S").to_string()
        ],
    )
    .map_err(|e| AuthError(e.to_string()))?;
    Ok(token)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub nickname: String,
    pub avatar: String,
}

pub fn user_by_token(cfg: &config::Config, token: Option<&str>) -> R<Option<User>> {
    let Some(token) = token else { return Ok(None) };
    if token.is_empty() {
        return Ok(None);
    }
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    let row: Option<(i64, String, String, String, String)> = conn
        .query_row(
            "SELECT u.id, u.username, u.nickname, u.avatar, t.expires_at FROM tokens t \
             JOIN users u ON u.id=t.user_id WHERE t.token=?",
            params![token],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| AuthError(e.to_string()))?;
    let Some((id, username, nickname, avatar, expires_at)) = row else { return Ok(None) };
    if expires_at < now_iso() {
        return Ok(None);
    }
    Ok(Some(User { id, username, nickname, avatar }))
}

pub fn logout(cfg: &config::Config, token: &str) -> R<()> {
    let conn = db::open(&cfg.db_path).map_err(|e| AuthError(e.to_string()))?;
    conn.execute("DELETE FROM tokens WHERE token=?", params![token])
        .map_err(|e| AuthError(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_rfc4231_case2() {
        // RFC 4231 Test Case 2: key="Jefe", data="what do ya want for nothing?"
        let d = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(hex(&d), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn pbkdf2_known_vector() {
        // RFC 6070 style (PBKDF2-HMAC-SHA256, salt "salt", iter 1)
        let dk = pbkdf2_sha256(b"password", b"salt", 1);
        assert_eq!(hex(&dk), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
    }

    #[test]
    fn verify_roundtrip() {
        let h = hash_password("secret123");
        assert!(verify_password("secret123", &h));
        assert!(!verify_password("wrong", &h));
    }

    /// 用外部生成的已知向量校验格式兼容性
    #[test]
    fn verify_known_hash() {
        let stored = "pbkdf2$200000$8359e1ba2b1850e2ee04417d1b7794b5$4f617fb86c018caf45238d80e0e0bb0ba730e0b17ecde300e20947ab582688c6";
        assert!(verify_password("test123456", stored));
        assert!(!verify_password("wrongpass", stored));
    }
}
