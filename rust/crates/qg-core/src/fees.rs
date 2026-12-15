//! 费用与涨跌停价格规则。

use crate::config;

/// 四舍五入到分。金额计算统一走这里，不要直接 round。
pub fn q2(x: f64) -> f64 {
    (x * 100.0 + 0.5).floor() / 100.0
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Fees {
    pub commission: f64,
    pub transfer: f64,
    pub stamp: f64,
    pub total: f64,
}

/// side = "buy" | "sell"
pub fn calc_fees(side: &str, amount: f64) -> Fees {
    let commission = config::COMMISSION_MIN.max(q2(amount * config::COMMISSION_RATE));
    let transfer = q2(amount * config::TRANSFER_RATE);
    let stamp = if side == "sell" { q2(amount * config::STAMP_RATE) } else { 0.0 };
    let total = q2(commission + transfer + stamp);
    Fees { commission, transfer, stamp, total }
}

/// 涨跌停幅度：主板 10%，创业板/科创板/科创 ETF 20%。
pub fn limit_ratio(code: &str, board: Option<&str>) -> f64 {
    if code.starts_with("300") || code.starts_with("301") {
        return 0.20;
    }
    if code.starts_with("688") || code.starts_with("689") {
        return 0.20;
    }
    if code.starts_with("588") || code.starts_with("58") {
        return 0.20;
    }
    if matches!(board, Some("gem") | Some("star")) {
        return 0.20;
    }
    0.10
}

/// 返回 (跌停价, 涨停价)
pub fn limit_prices(prev_close: f64, ratio: f64) -> (f64, f64) {
    (q2(prev_close * (1.0 - ratio)), q2(prev_close * (1.0 + ratio)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q2_rounding() {
        // 1.005 的二进制真实值略小于 1.005，进位到 1.00
        assert_eq!(q2(1.005), 1.0);
        assert_eq!(q2(2.675), 2.68);
        assert_eq!(q2(0.125), 0.13);
        assert_eq!(q2(12.345), 12.35);
        assert_eq!(q2(0.0), 0.0);
    }

    #[test]
    fn buy_fees() {
        let f = calc_fees("buy", 10000.0);
        assert_eq!(f.commission, 5.0); // 2.5 -> min 5
        assert_eq!(f.transfer, 0.1);
        assert_eq!(f.stamp, 0.0);
        assert_eq!(f.total, 5.1);
    }

    #[test]
    fn sell_fees_big() {
        let f = calc_fees("sell", 100_000.0);
        assert_eq!(f.commission, 25.0);
        assert_eq!(f.transfer, 1.0);
        assert_eq!(f.stamp, 50.0);
        assert_eq!(f.total, 76.0);
    }

    #[test]
    fn ratios() {
        assert_eq!(limit_ratio("600036", None), 0.10);
        assert_eq!(limit_ratio("300750", None), 0.20);
        assert_eq!(limit_ratio("688981", None), 0.20);
        assert_eq!(limit_ratio("510300", None), 0.10);
        assert_eq!(limit_ratio("512880", Some("gem")), 0.20);
    }

    #[test]
    fn prices() {
        let (lo, hi) = limit_prices(10.0, 0.10);
        assert_eq!((lo, hi), (9.0, 11.0));
    }
}
