<p align="center">
  <img src="docs/logo.svg" width="96" alt="Retick" />
</p>

<h1 align="center">Retick</h1>

<p align="center">
  <a href="https://github.com/timetetng/retick/releases/latest"><img alt="release" src="https://img.shields.io/github/v/release/timetetng/retick?style=flat-square&color=5a9bff&label=release" /></a>
  <img alt="platform" src="https://img.shields.io/badge/platform-Android%20·%20Web-1c2535?style=flat-square" />
  <img alt="stack" src="https://img.shields.io/badge/Rust%20·%20Tauri%20·%20React-101622?style=flat-square" />
</p>

用真实历史 5 分钟行情玩 A 股。一根 5 分钟 K 线一个 tick，按真实规则撮合：手续费、
T+1、涨跌停、限价/市价/止损单。本金、区间、开局日自选，单机多存档，也能局域网开房
跟朋友对战，最后出净值曲线和胜率报告。

## 装

装包在 [Releases](https://github.com/timetetng/retick/releases)，同一个 release 里还有行情数据包。
装好第一次启动没数据，到「数据准备」导入数据包就行。

## 开发

```
frontend/   React 19 + TS + Vite + Tailwind + ECharts
app/        Tauri 2 外壳
rust/       qg-core 撮合引擎、qg-server axum 服务
```

前端 `pnpm install && pnpm build`，APK 走 `.github/workflows/android.yml`。仓库存了固定
debug keystore，覆盖安装不丢数据。

行情来自 baostock，前复权，仅作学习复盘用。
