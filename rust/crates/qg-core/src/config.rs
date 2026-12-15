//! 全局配置与交易规则常量。
//! 路径不再用 BASE_DIR，数据目录由调用方传入（Android 上是 app 私有目录）。

pub const APP_NAME: &str = "retick";

/// 账户与交易规则
pub const INITIAL_CASH: f64 = 100_000.0;
pub const LOT_SIZE: i64 = 100;
pub const COMMISSION_RATE: f64 = 0.00025;
pub const COMMISSION_MIN: f64 = 5.0;
pub const STAMP_RATE: f64 = 0.0005;
pub const TRANSFER_RATE: f64 = 0.00001;
/// 单笔不超过当根 K 线成交额的 10%
pub const MAX_TURNOVER_RATIO: f64 = 0.10;
/// 开局日收盘价超过这个数不能交易
pub const POOL_MAX_PRICE: f64 = 500.0;

/// 存档起始日期范围
/// 行情数据起始日（下载与数据包覆盖的起点）
pub const DATA_START: &str = "2025-04-17";
pub const START_MIN: &str = "2025-04-24";
pub const START_MAX: &str = "2026-11-01";

/// 开局日上限随行情推移：取今天往前 7 天，避免写死常量后越来越不能开局。
pub fn start_max() -> String {
    let d = chrono::Local::now().date_naive() - chrono::Duration::days(7);
    d.format("%Y-%m-%d").to_string()
}

/// 开局日的有效上限（常量与滚动值取较晚者）
pub fn latest_start() -> String {
    let rolling = start_max();
    if rolling.as_str() > START_MAX { rolling } else { START_MAX.to_string() }
}
pub const DATA_END: &str = "2026-12-10";

/// 登录 token 有效期（天）
pub const TOKEN_TTL_DAYS: i64 = 30;

/// 运行时配置：一条游戏库路径 + 起始/结束日期等。
#[derive(Debug, Clone)]
pub struct Config {
    pub db_path: String,
    pub host: String,
    pub port: u16,
}

impl Config {
    pub fn new(db_path: impl Into<String>) -> Self {
        Self { db_path: db_path.into(), host: "127.0.0.1".into(), port: 8013 }
    }
}
