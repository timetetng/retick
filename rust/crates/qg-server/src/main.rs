//! 命令行入口：独立起 HTTP 服务，方便浏览器调试。
//! Android 里走 lib.rs 的 serve()，不用这个。

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    qg_server::run_from_env().await
}
