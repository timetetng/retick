//! 游戏库 schema 与连接。
//! 用 rusqlite（bundled，自带 sqlite，不依赖系统）。

use rusqlite::Connection;

/// 建表语句（全部 IF NOT EXISTS，可重复执行）。
pub const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
PRAGMA foreign_keys=ON;

CREATE TABLE IF NOT EXISTS users(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  username TEXT NOT NULL UNIQUE,
  password_hash TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tokens(
  token TEXT PRIMARY KEY,
  user_id INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS saves(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL,
  name TEXT NOT NULL,
  start_ts TEXT NOT NULL,
  current_ts TEXT NOT NULL,
  initial_cash REAL NOT NULL,
  cash REAL NOT NULL,
  frozen_cash REAL NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'active',
  settled_at TEXT,
  created_at TEXT NOT NULL,
  game_id INTEGER,
  end_date TEXT
);
CREATE INDEX IF NOT EXISTS idx_saves_user ON saves(user_id);

CREATE TABLE IF NOT EXISTS positions(
  save_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  qty INTEGER NOT NULL DEFAULT 0,
  avail_qty INTEGER NOT NULL DEFAULT 0,
  cost REAL NOT NULL DEFAULT 0,
  updated_ts TEXT NOT NULL,
  PRIMARY KEY(save_id, code)
);

CREATE TABLE IF NOT EXISTS orders(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  save_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  side TEXT NOT NULL,
  order_type TEXT NOT NULL,
  price REAL,
  trigger_kind TEXT,
  trigger_value REAL,
  exec_kind TEXT,
  exec_price REAL,
  qty INTEGER NOT NULL,
  filled_qty INTEGER NOT NULL DEFAULT 0,
  filled_amount REAL NOT NULL DEFAULT 0,
  fee REAL NOT NULL DEFAULT 0,
  status TEXT NOT NULL,
  reject_reason TEXT,
  created_ts TEXT NOT NULL,
  updated_ts TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_orders_save ON orders(save_id, status);

CREATE TABLE IF NOT EXISTS trades(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  save_id INTEGER NOT NULL,
  order_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  side TEXT NOT NULL,
  price REAL NOT NULL,
  qty INTEGER NOT NULL,
  amount REAL NOT NULL,
  fee REAL NOT NULL,
  ts TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_trades_save ON trades(save_id, ts);

CREATE TABLE IF NOT EXISTS nav_history(
  save_id INTEGER NOT NULL,
  ts TEXT NOT NULL,
  nav REAL NOT NULL,
  cash REAL NOT NULL,
  market_value REAL NOT NULL,
  PRIMARY KEY(save_id, ts)
);

CREATE TABLE IF NOT EXISTS watchlist(
  save_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  added_at TEXT NOT NULL,
  PRIMARY KEY(save_id, code)
);

CREATE TABLE IF NOT EXISTS bars_5m(
  code TEXT NOT NULL,
  ts TEXT NOT NULL,
  open REAL, high REAL, low REAL, close REAL,
  volume REAL, amount REAL,
  PRIMARY KEY(code, ts)
);
CREATE INDEX IF NOT EXISTS idx_bars5_code ON bars_5m(code, ts);

CREATE TABLE IF NOT EXISTS calendar(
  ts TEXT PRIMARY KEY,
  date TEXT NOT NULL,
  idx INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_calendar_date ON calendar(date, idx);

CREATE TABLE IF NOT EXISTS bars_daily(
  code TEXT NOT NULL,
  date TEXT NOT NULL,
  open REAL, high REAL, low REAL, close REAL,
  volume REAL, amount REAL,
  PRIMARY KEY(code, date)
);

CREATE TABLE IF NOT EXISTS data_stats(
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS symbols(
  code TEXT PRIMARY KEY,
  name TEXT,
  board TEXT,
  type TEXT
);

CREATE TABLE IF NOT EXISTS games(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  host_user_id INTEGER NOT NULL,
  invite_code TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL DEFAULT '对战',
  code TEXT NOT NULL,
  start_date TEXT NOT NULL,
  end_date TEXT NOT NULL,
  initial_cash REAL NOT NULL DEFAULT 100000,
  time_limit_sec INTEGER NOT NULL DEFAULT 600,
  masked INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL DEFAULT 'waiting',
  started_at TEXT,
  settled_at TEXT,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS game_members(
  game_id INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  save_id INTEGER NOT NULL,
  joined_at TEXT NOT NULL,
  PRIMARY KEY(game_id, user_id)
);

-- 对战战绩：一局一行，只存结果，不存过程
CREATE TABLE IF NOT EXISTS match_records(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  user_id INTEGER NOT NULL,
  game_id INTEGER NOT NULL,
  code TEXT NOT NULL,
  title TEXT NOT NULL,
  rank INTEGER NOT NULL,
  final_nav REAL NOT NULL,
  pnl_pct REAL NOT NULL,
  days INTEGER NOT NULL,
  played_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_match_user ON match_records(user_id);
"#;

/// 打开连接：WAL 由库本身保存，这里补忙等超时与外键约束。
pub fn open(db_path: &str) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(db_path)?;
    conn.busy_timeout(std::time::Duration::from_secs(15))?;
    // 所有事务一律 BEGIN IMMEDIATE。
    // 默认的 DEFERRED 事务先读后写：WAL 下两个连接同时「先读再升级成写」时，
    // 后到的那个不会等 busy_timeout，直接报 database is locked（联机两边同时 tick 时
    // 就是这里把自动播放打断的）。IMMEDIATE 一开始就拿写锁，后到的会排队等。
    conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(conn)
}

/// 建表（幂等）。老库缺的列在这里补，避免另写迁移脚本。
/// 行情表的性能索引。
///
/// bars_5m 主键是 (code, ts)，而「全市场某一根」「前收」「快照」都是按 ts 查，
/// 走不了主键会退化成全表扫：380 万行在手机上一根 tick 要 2.5 秒。
/// 建这条索引要几秒到几十秒，所以不放在启动路径里，改为后台补建。
pub fn ensure_perf_indexes(db_path: &str) -> rusqlite::Result<()> {
    let conn = open(db_path)?;
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_bars5_ts ON bars_5m(ts);")?;
    Ok(())
}

/// 性能索引是否就绪
pub fn perf_indexes_ready(db_path: &str) -> bool {
    let Ok(conn) = open(db_path) else { return false };
    conn.query_row("SELECT 1 FROM sqlite_master WHERE type='index' AND name='idx_bars5_ts'", [], |_| Ok(true)).unwrap_or(false)
}

pub fn init_db(db_path: &str) -> rusqlite::Result<()> {
    let conn = open(db_path)?;
    conn.execute_batch(SCHEMA)?;
    // users 表后加的列
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(users)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if !cols.iter().any(|c| c == "nickname") {
        conn.execute_batch("ALTER TABLE users ADD COLUMN nickname TEXT NOT NULL DEFAULT ''")?;
    }
    if !cols.iter().any(|c| c == "avatar") {
        conn.execute_batch("ALTER TABLE users ADD COLUMN avatar TEXT NOT NULL DEFAULT ''")?;
    }
    // games 表后加的列：随机抽股自动打码（默认不遮，老房间保持原样）
    let gcols: Vec<String> = conn
        .prepare("PRAGMA table_info(games)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if !gcols.iter().any(|c| c == "masked") {
        conn.execute_batch("ALTER TABLE games ADD COLUMN masked INTEGER NOT NULL DEFAULT 0")?;
    }
    // saves 表后加的列：单机存档的结束日（NULL = 不限制，走完数据为止）
    let scols: Vec<String> = conn
        .prepare("PRAGMA table_info(saves)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    if !scols.iter().any(|c| c == "end_date") {
        conn.execute_batch("ALTER TABLE saves ADD COLUMN end_date TEXT")?;
    }
    Ok(())
}
