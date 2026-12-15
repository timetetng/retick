use std::io::Write;
use std::sync::Arc;

mod net;

use axum::body::Body;
use axum::http::Request;
use axum::Router;
use tauri::Manager;
use tower::ServiceExt;

/// 环形诊断日志。出问题时靠它看真机上一路发生了什么，不用猜。
static LOG: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

fn logf(msg: String) {
    let mut l = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if l.len() > 800 {
        l.pop_front();
    }
    let t = chrono_stamp();
    l.push_back(format!("{t} {msg}"));
}

fn chrono_stamp() -> String {
    // 不引依赖，用 SystemTime 的秒数做个可排序的近似时间戳
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

#[derive(Clone)]
struct ApiState {
    router: Arc<Router>,
    cfg: qg_core::Config,
}

/// 前端一次请求的载荷
#[derive(serde::Deserialize)]
struct ApiReq {
    method: String,
    path: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(serde::Serialize)]
struct ApiResp {
    status: u16,
    body: String,
}

/// 桥开销基准：前端连打这个空命令，测单次 invoke 的固定成本。
#[tauri::command]
fn ping() -> &'static str {
    "pong"
}

/// 把前端在真机上量到的数据写进 logcat，避免靠猜。
#[tauri::command]
fn dbg_log(msg: String) {
    println!("[qgperf] {msg}");
    logf(format!("FE {msg}"));
}

/// 前端所有 API 调用都走这个命令。
///
/// 直接把请求喂给内置 axum Router（同一套路由和处理函数），
/// 不经过 TCP，也就不存在端口、明文 http、跨域、混合内容这些问题。
#[tauri::command]
async fn api(state: tauri::State<'_, ApiState>, req: ApiReq) -> Result<ApiResp, String> {
    let t_enter = std::time::Instant::now();
    // 加入方：所有请求转发给房主那台机器，本地库完全不参与。
    // 身份统一用「lan:<用户名>」这一个固定 token：不平移换发，
    // 就不会出现「换 token 期间旧请求 401 把新的清掉」这种竞态。
    if let Some(addr) = net::remote_addr() {
        if req.path.starts_with("/api/") {
            let token = match net::remote_user() {
                Some(u) => Some(format!("lan:{u}")),
                None => None,
            };
            let lan_hdr = net::remote_user().map(|u| hex_of(&u));
            let r = net::http_request_h(
                &addr,
                &req.method,
                &req.path,
                req.body.as_deref(),
                token.as_deref(),
                lan_hdr.as_deref(),
            );
            match r {
                Ok((status, text)) => {
                    logf(format!(
                        "FWD {} {} -> {} user={:?} {:.0}ms",
                        req.method,
                        req.path,
                        status,
                        net::remote_user(),
                        t_enter.elapsed().as_secs_f64() * 1000.0
                    ));
                    return Ok(ApiResp { status, body: text });
                }
                Err(e) => {
                    logf(format!("FWD {} {} ERR {e}", req.method, req.path));
                    return Err(format!("连不上房主: {e}"));
                }
            }
        }
    }

    let mut builder = Request::builder().method(req.method.as_str()).uri(&req.path);

    if let Some(t) = req.token.as_deref().filter(|t| !t.is_empty()) {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }

    let body = match req.body {
        Some(s) => {
            builder = builder.header("content-type", "application/json");
            Body::from(s)
        }
        None => Body::empty(),
    };

    let request = builder.body(body).map_err(|e| e.to_string())?;
    let router = state.router.as_ref().clone();
    let resp = router.oneshot(request).await.map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024 * 1024)
        .await
        .map_err(|e| e.to_string())?;
    logf(format!(
        "LOCAL {} {} -> {} ({}B) {:.0}ms",
        req.method,
        req.path,
        status,
        bytes.len(),
        t_enter.elapsed().as_secs_f64() * 1000.0
    ));
    Ok(ApiResp {
        status,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// 让用户挑一个行情数据包（.zst 或 .db）导入到当前库。
///
/// 选完先把文件流式拷到 app 私有目录，再解压、合并；共享存储上的 content://
/// 只在这一步读一次，之后全部走本地文件。
#[tauri::command]
async fn import_pack(app: tauri::AppHandle, state: tauri::State<'_, ApiState>) -> Result<String, String> {
    use tauri_plugin_dialog::DialogExt;
    use tauri_plugin_fs::FsExt;

    let cfg = state.cfg.clone();
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("拿不到 app 数据目录: {e}"))?;

    let picked = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            app.dialog()
                .file()
                .add_filter("行情数据包", &["zst", "db", "sqlite"])
                .blocking_pick_file()
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "没有选择文件".to_string())?;

    // 1) 从 content:// 或普通路径读出字节流
    let tmp_raw = base.join("import_raw");
    {
        // OpenOptions 的字段私有，只能走 serde 构造；必须显式 read=true
        let opts: tauri_plugin_fs::OpenOptions =
            serde_json::from_value(serde_json::json!({ "read": true }))
                .map_err(|e| format!("构造打开参数失败: {e}"))?;
        let mut src = app
            .fs()
            .open(picked, opts)
            .map_err(|e| format!("打开所选文件失败: {e}"))?;
        let mut out = std::fs::File::create(&tmp_raw).map_err(|e| format!("写临时文件失败: {e}"))?;
        std::io::copy(&mut src, &mut out).map_err(|e| format!("复制文件失败: {e}"))?;
        out.flush().ok();
    }

    // 2) 解压（不是 zstd 就原样用）
    let tmp_db = base.join("import_db");
    if tmp_db.exists() {
        let _ = std::fs::remove_file(&tmp_db);
    }
    qg_core::pack::decompress_zst(&tmp_raw, &tmp_db).map_err(|e| format!("解压失败: {e}"))?;
    let _ = std::fs::remove_file(&tmp_raw);

    // 3) 合并进行情库
    let res = qg_core::pack::import_db(&cfg, tmp_db.to_string_lossy().as_ref())
        .map_err(|e| format!("导入失败: {e}"))?;
    let _ = std::fs::remove_file(&tmp_db);

    // 导入后行数暴涨，按 ts 查会退化成全表扫；后台把索引补上
    qg_server::ensure_indexes_bg(cfg.db_path.clone());

    serde_json::to_string(&res).map_err(|e| e.to_string())
}

fn hex_of(s: &str) -> String {
    s.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// 导出诊断日志到用户可以拿到的目录，返回文件路径。
#[tauri::command]
fn dump_log(app: tauri::AppHandle) -> Result<String, String> {
    let body = {
        let l = LOG.lock().unwrap_or_else(|e| e.into_inner());
        l.iter().cloned().collect::<Vec<_>>().join("\n")
    };
    let head = format!(
        "qg diag\nremote={:?}\nremote_user={:?}\nlan_port={}\nlocal_ip={}\n---\n",
        net::remote_addr(),
        net::remote_user(),
        net::lan_port(),
        net::local_ip()
    );
    let text = head + &body + "\n";
    let mut cands: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(d) = app.path().app_log_dir() {
        cands.push(d);
    }
    cands.push(std::path::PathBuf::from(
        "/storage/emulated/0/Android/data/com.xingjian.quantgame/files",
    ));
    let mut last_err = String::new();
    for d in cands {
        let _ = std::fs::create_dir_all(&d);
        let f = d.join("qg-log.txt");
        match std::fs::write(&f, &text) {
            Ok(_) => return Ok(f.to_string_lossy().to_string()),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!("写日志失败: {last_err}"))
}

/// 开一个局域网房间：把内置服务挂到 0.0.0.0 随机端口，并应答广播
#[tauri::command]
async fn lan_host(state: tauri::State<'_, ApiState>, title: Option<String>) -> Result<serde_json::Value, String> {
    let router = state.router.as_ref().clone();
    let t = title.unwrap_or_else(|| "对战".into());
    let rt = tokio::task::spawn_blocking(move || net::start_server(router, t))
        .await
        .map_err(|e| e.to_string())?;
    let port = rt.map_err(|e| format!("开服失败: {e}"))?;
    let ip = net::local_ip();
    logf(format!("HOST start ip={ip} port={port}"));
    Ok(serde_json::json!({ "ok": true, "ip": ip, "port": port }))
}

#[tauri::command]
async fn lan_stop() -> Result<serde_json::Value, String> {
    net::stop_server();
    net::set_remote(None);
    Ok(serde_json::json!({ "ok": true }))
}

/// 广播找房主，等一会儿收集应答
#[tauri::command]
async fn lan_discover() -> Result<serde_json::Value, String> {
    let found = tokio::task::spawn_blocking(|| net::discover(1200))
        .await
        .map_err(|e| e.to_string())?;
    let list: Vec<_> = found
        .into_iter()
        .map(|(ip, port, title)| serde_json::json!({ "ip": ip, "port": port, "title": title }))
        .collect();
    Ok(serde_json::json!({ "servers": list }))
}

/// 加入房主；addr 形如 "192.168.1.5" 或 "192.168.1.5:47123"
#[tauri::command]
async fn lan_join(
    addr: String,
    port: Option<u16>,
    username: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut a = addr.trim().to_string();
    if !a.contains(':') {
        let p = port.unwrap_or(net::DISCOVER_PORT);
        a = format!("{a}:{p}");
    }
    let (status, _) = net::http_request(&a, "GET", "/api/health", None, None)
        .map_err(|e| format!("连不上 {a}: {e}"))?;
    if status != 200 {
        return Err(format!("{a} 不是可用的房主（HTTP {status}）"));
    }
    let name = username.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    net::set_remote_user(name.clone());
    net::set_remote(Some(a.clone()));
    logf(format!("JOIN addr={a} user={name:?} ip={}", net::local_ip()));
    Ok(serde_json::json!({ "ok": true, "addr": a, "username": name }))
}

#[tauri::command]
async fn lan_leave() -> Result<serde_json::Value, String> {
    net::set_remote(None);
    net::set_remote_user(None);
    Ok(serde_json::json!({ "ok": true }))
}

#[tauri::command]
async fn lan_status() -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "hosting": net::lan_port(),
        "ip": net::local_ip(),
        "remote": net::remote_addr(),
        "username": net::remote_user(),
    }))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .setup(|app| {
            let base = app
                .path()
                .app_data_dir()
                .map_err(|e| format!("无法获取 app 数据目录: {e}"))?;
            std::fs::create_dir_all(&base)?;
            let db_path = base.join("game.db").to_string_lossy().to_string();

            // 不监听端口：路由只作为进程内服务使用
            let state = qg_server::make_state(db_path, None, 0)?;
            let cfg = qg_core::Config::new(&state.cfg.db_path);
            app.manage(ApiState {
                router: Arc::new(qg_server::build_router(state)),
                cfg,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            api,
            ping,
            dbg_log,
            import_pack,
            lan_host,
            lan_stop,
            lan_discover,
            lan_join,
            lan_leave,
            lan_status, dump_log])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
