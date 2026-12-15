//! Retick 后端核心库。
//!
//! - config     全局常量与运行时配置
//! - db         建库 schema 与连接
//! - fees       费用与涨跌停价格规则
//! - baostock   行情下载客户端（TCP 二进制协议）
//! - datafetch  批量下载与交易日历重建
//! - market     行情只读查询
//! - chart      K 线与分时图表数据
//! - matcher    tick 撮合引擎
//! - saves      存档与自选
//! - auth       账号与令牌
//! - account    账号资料与对战战绩
//! - report     结算报告
//! - games      联机对战房间
//! - stats      涨跌统计
//! - pack      行情数据包导入

pub mod account;
pub mod auth;
pub mod baostock;
pub mod chart;
pub mod config;
pub mod datafetch;
pub mod db;
pub mod fees;
pub mod games;
pub mod market;
pub mod matcher;
pub mod pack;
pub mod report;
pub mod saves;
pub mod stats;

pub use config::Config;
