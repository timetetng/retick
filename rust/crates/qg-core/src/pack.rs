//! 行情数据包导入。
//!
//! 数据包是一个只含行情表（bars_5m / bars_daily / symbols / calendar）的
//! SQLite 文件，通常再套一层 zstd 压缩发给别人。导入时按主键覆盖合并：
//! 已有股票的数据直接被包里的新版本替换，没有的补上，存档与账号完全不动。

use std::io::Read;
use std::path::Path;

use rusqlite::params;

use crate::{config, db, datafetch};

#[derive(Debug, Default, serde::Serialize)]
pub struct ImportResult {
    pub bars_5m: i64,
    pub bars_daily: i64,
    pub symbols: i64,
    pub codes: i64,
    pub days: i64,
}

/// 合并一个行情库到当前库，返回写入行数。
/// `src` 必须是本地已解压的 SQLite 文件路径。
pub fn import_db(cfg: &config::Config, src: &str) -> anyhow::Result<ImportResult> {
    let mut conn = db::open(&cfg.db_path)?;
    conn.execute("ATTACH DATABASE ?1 AS pack", params![src])?;

    let mut res = ImportResult::default();
    let tx = conn.transaction()?;
    // 只覆盖行情表；包里有而本库没有的表一律忽略
    let tables = [
        ("bars_5m", "INSERT OR REPLACE INTO bars_5m SELECT code,ts,open,high,low,close,volume,amount FROM pack.bars_5m"),
        ("bars_daily", "INSERT OR REPLACE INTO bars_daily SELECT code,date,open,high,low,close,volume,amount FROM pack.bars_daily"),
        ("symbols", "INSERT OR REPLACE INTO symbols SELECT code,name,board,type FROM pack.symbols"),
    ];
    for (name, sql) in tables {
        let n = match tx.execute(sql, []) {
            Ok(n) => n as i64,
            Err(e) => {
                // 包缺某张表不算失败，跳过就好
                if e.to_string().contains("no such table") {
                    continue;
                }
                return Err(anyhow::anyhow!("合并 {name} 失败: {e}"));
            }
        };
        match name {
            "bars_5m" => res.bars_5m = n,
            "bars_daily" => res.bars_daily = n,
            _ => res.symbols = n,
        }
    }
    tx.commit()?;
    conn.execute("DETACH DATABASE pack", [])?;

    // 最后统一按 bars_5m 重建一次交易日历，避免导入的索引和本库错位
    let _ticks = datafetch::rebuild_calendar(cfg).unwrap_or(0);
    datafetch::invalidate_status_cache(cfg);

    let (codes, days): (i64, i64) = conn.query_row(
        "SELECT (SELECT COUNT(DISTINCT code) FROM bars_5m), (SELECT COUNT(DISTINCT date) FROM calendar)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    res.codes = codes;
    res.days = days;
    Ok(res)
}

/// 把 zstd 压缩包解到 dst。不是 zstd 文件时直接复制。
pub fn decompress_zst(src: &Path, dst: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::open(src)?;
    let mut br = std::io::BufReader::new(f);
    let mut out = std::fs::File::create(dst)?;
    match ruzstd::decoding::StreamingDecoder::new(&mut br) {
        Ok(mut dec) => {
            // 大文件分块拷贝，顺带算进度可以以后再补
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = dec.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(&mut out, &buf[..n])?;
            }
            Ok(())
        }
        Err(_) => {
            // 不是 zstd，按原样拷过去
            std::fs::copy(src, dst)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 包里已有的股票被覆盖，没有的补上，存档不受影响
    #[test]
    fn import_overrides_and_adds() {
        let dir = std::env::temp_dir().join(format!("qgpack{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.db");
        let b = dir.join("b.db");
        for p in [&a, &b] {
            let _ = std::fs::remove_file(p);
        }
        let cfg = config::Config::new(a.to_string_lossy());
        db::init_db(&cfg.db_path).unwrap();
        let c = db::open(&cfg.db_path).unwrap();
        c.execute("INSERT INTO bars_5m VALUES('600036','2025-04-17 09:35:00',1,1,1,1,1,1)", []).unwrap();
        c.execute("INSERT INTO symbols VALUES('600036','招商银行','main','stock')", []).unwrap();
        c.execute("INSERT INTO saves(user_id,name,start_ts,current_ts,initial_cash,cash,created_at)                    VALUES(1,'我的存档','x','x',1,1,'x')", []).unwrap();
        drop(c);

        // 伪造一个数据包：600036 换成新价格，另加 000002
        let pc = db::open(b.to_string_lossy().as_ref()).unwrap();
        pc.execute_batch(
            "CREATE TABLE bars_5m(code TEXT,ts TEXT,open REAL,high REAL,low REAL,close REAL,volume REAL,amount REAL);
             CREATE TABLE symbols(code TEXT,name TEXT,board TEXT,type TEXT);",
        )
        .unwrap();
        pc.execute("INSERT INTO bars_5m VALUES('600036','2025-04-17 09:35:00',9,9,9,9,9,9)", []).unwrap();
        pc.execute("INSERT INTO bars_5m VALUES('000002','2025-04-17 09:35:00',2,2,2,2,2,2)", []).unwrap();
        pc.execute("INSERT INTO symbols VALUES('000002','万科A','main','stock')", []).unwrap();
        drop(pc);

        let r = import_db(&cfg, b.to_string_lossy().as_ref()).unwrap();
        assert_eq!(r.bars_5m, 2);
        assert_eq!(r.codes, 2);

        let c = db::open(&cfg.db_path).unwrap();
        let px: f64 = c
            .query_row("SELECT close FROM bars_5m WHERE code='600036'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(px, 9.0);
        let n: i64 = c.query_row("SELECT COUNT(*) FROM saves", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(datafetch::last_bar_date(&cfg, "000002").as_deref(), Some("2025-04-17"));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
