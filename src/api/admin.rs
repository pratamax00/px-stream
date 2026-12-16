use axum::{
    extract::State,
    http::StatusCode,
    response::{Html, Redirect},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

use crate::scanner;
use crate::AppState;

/// Membaca RAM RSS proses sendiri (MB) dari `/proc/self/status` di Linux.
fn read_rss_mb() -> Option<f64> {
    let raw = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some((kb / 1024.0 * 10.0).round() / 10.0);
        }
    }
    None
}

fn format_uptime(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3_600;
    let m = (secs % 3_600) / 60;
    if d > 0 {
        format!("{d}h {h}j {m}m")
    } else if h > 0 {
        format!("{h}j {m}m")
    } else {
        format!("{m}m {}d", secs % 60)
    }
}

pub async fn redirect_admin() -> Redirect {
    Redirect::permanent("/")
}

pub async fn health(State(state): State<AppState>) -> Json<Value> {
    let stats = state.db.stats().ok();
    let scanning = state.scanning.load(Ordering::SeqCst);
    let uptime_secs = state.started_at.elapsed().as_secs();
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "server_name": state.config.server_name,
        "server_id": state.server_id,
        "scanning": scanning,
        "uptime_secs": uptime_secs,
        "rss_mb": read_rss_mb(),
        "lan_discovery_active": state.lan_discovery_active.load(Ordering::SeqCst),
        "auto_watch_active": state.auto_watch_active,
        "stats": stats
    }))
}

pub async fn trigger_scan(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    if state.scanning.load(Ordering::SeqCst) {
        return (
            StatusCode::ACCEPTED,
            Json(json!({ "status": "already_running" })),
        );
    }
    let db = state.db.clone();
    let cfg = state.config.clone();
    let flag = state.scanning.clone();
    tokio::spawn(async move {
        if let Err(e) = scanner::run_full_scan(db, cfg, flag).await {
            tracing::error!("Scan gagal: {e}");
        }
    });
    (StatusCode::ACCEPTED, Json(json!({ "status": "started" })))
}

pub async fn refresh_missing_metadata(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let reset_count = state.db.reset_missing_metadata_flags().unwrap_or(0);
    if !state.scanning.load(Ordering::SeqCst) {
        let db = state.db.clone();
        let cfg = state.config.clone();
        let flag = state.scanning.clone();
        tokio::spawn(async move {
            if let Err(e) = scanner::run_full_scan(db, cfg, flag).await {
                tracing::error!("Refresh metadata gagal: {e}");
            }
        });
    }
    (
        StatusCode::ACCEPTED,
        Json(json!({ "status": "started", "queued": reset_count })),
    )
}

#[derive(Debug, Deserialize)]
pub struct CreateUserReq {
    pub username: String,
    pub password: String,
}

pub async fn create_user(
    State(state): State<AppState>,
    Json(body): Json<CreateUserReq>,
) -> (StatusCode, Json<Value>) {
    let uname = body.username.trim();
    if uname.is_empty() || body.password.len() < 4 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Username wajib diisi dan password minimal 4 karakter." })),
        );
    }
    match state.db.create_user(uname, &body.password, false) {
        Ok(()) => (StatusCode::CREATED, Json(json!({ "status": "created", "username": uname }))),
        Err(e) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": format!("Gagal menambah user: {e}") })),
        ),
    }
}

pub async fn admin_page(State(state): State<AppState>) -> Html<String> {
    let stats = state.db.stats().unwrap_or(crate::db::ServerStats {
        libraries: 0,
        series: 0,
        movies: 0,
        episodes: 0,
        videos: 0,
        users: 0,
    });
    let libs = state.db.list_libraries().unwrap_or_default();
    let users = state.db.list_users().unwrap_or_default();

    let lib_rows: String = if libs.is_empty() {
        "<tr><td colspan=\"3\" style=\"color:#888\">Belum ada library di px-stream.toml</td></tr>"
            .to_string()
    } else {
        libs.into_iter()
            .map(|l| {
                format!(
                    "<tr><td>{}</td><td><code>{}</code></td><td><code>{}</code></td></tr>",
                    l.name, l.collection_type, l.root_path
                )
            })
            .collect()
    };

    let user_rows: String = users
        .into_iter()
        .map(|(_, u, is_adm)| {
            let role = if is_adm { "Admin" } else { "User" };
            format!("<tr><td>{u}</td><td><code>{role}</code></td></tr>")
        })
        .collect();

    let scanning = state.scanning.load(Ordering::SeqCst);
    let lan_ok = state.lan_discovery_active.load(Ordering::SeqCst);
    let ram_label = read_rss_mb()
        .map(|mb| format!("{mb:.1} MB"))
        .unwrap_or_else(|| "—".to_string());
    let uptime = format_uptime(state.started_at.elapsed().as_secs());

    let html = format!(
        r#"<!doctype html>
<html lang="id">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{name}</title>
<style>
  * {{ box-sizing:border-box; }}
  body {{ margin:0; font-family:system-ui,-apple-system,sans-serif; background:#000; color:#f4f4f5; padding:24px; max-width:900px; margin:0 auto; }}
  h1 {{ font-size:1.35rem; margin:0 0 6px; display:flex; align-items:center; gap:8px; flex-wrap:wrap; }}
  h2 {{ font-size:1rem; margin:22px 0 10px; color:#d4d4d8; }}
  .muted {{ color:#a1a1aa; font-size:0.86rem; }}
  .grid {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(125px,1fr)); gap:10px; margin:18px 0; }}
  .card {{ background:#141414; border:1px solid #262626; border-radius:10px; padding:13px; }}
  .num {{ font-size:1.45rem; font-weight:700; }}
  .actions {{ display:flex; gap:10px; flex-wrap:wrap; margin:14px 0; }}
  table {{ width:100%; border-collapse:collapse; background:#141414; border:1px solid #262626; border-radius:10px; overflow:hidden; }}
  th, td {{ text-align:left; padding:10px 12px; border-bottom:1px solid #262626; font-size:0.88rem; }}
  th {{ color:#a1a1aa; font-weight:600; }}
  button {{ background:#fff; color:#000; border:0; border-radius:8px; padding:9px 15px; font-weight:600; cursor:pointer; font-size:0.88rem; }}
  button.sec {{ background:#141414; color:#f4f4f5; border:1px solid #262626; }}
  button:hover {{ opacity:.9; }}
  input {{ background:#09090b; color:#f4f4f5; border:1px solid #262626; border-radius:8px; padding:8px 10px; font-size:0.88rem; }}
  .pill {{ display:inline-block; padding:2px 8px; border-radius:99px; font-size:0.72rem; font-weight:600; background:#22c55e22; color:#22c55e; border:1px solid #22c55e55; }}
  .pill.off {{ background:#71717a22; color:#a1a1aa; border-color:#3f3f46; }}
  .row {{ display:flex; gap:8px; flex-wrap:wrap; margin-top:10px; align-items:center; }}
</style>
</head>
<body>
  <h1>
    {name}
    <span class="pill">v{ver}</span>
    <span class="pill">DIRECT PLAY</span>
    <span class="pill {watch_cls}">AUTO-WATCH {watch_txt}</span>
    <span class="pill {lan_cls}">UDP 7359 {lan_txt}</span>
  </h1>
  <div class="muted">
    RAM: <b id="ramVal">{ram}</b> • Uptime: <b>{uptime}</b> • Scan: <b id="scanState">{scan_txt}</b>
  </div>

  <div class="grid">
    <div class="card"><div class="num" id="stSeries">{series}</div><div class="muted">Series/Anime</div></div>
    <div class="card"><div class="num" id="stEpisodes">{episodes}</div><div class="muted">Episode</div></div>
    <div class="card"><div class="num" id="stMovies">{movies}</div><div class="muted">Film</div></div>
    <div class="card"><div class="num" id="stVideos">{videos}</div><div class="muted">Video</div></div>
    <div class="card"><div class="num" id="stUsers">{users}</div><div class="muted">User</div></div>
  </div>

  <div class="actions">
    <button onclick="triggerScan()">Scan Ulang Pustaka</button>
    <button class="sec" onclick="refreshMeta()">Refresh Metadata Kosong</button>
  </div>

  <h2>Pustaka Media</h2>
  <table>
    <thead><tr><th>Library</th><th>Tipe</th><th>Path</th></tr></thead>
    <tbody>{lib_rows}</tbody>
  </table>

  <h2>Pengguna</h2>
  <table>
    <thead><tr><th>Username</th><th>Peran</th></tr></thead>
    <tbody>{user_rows}</tbody>
  </table>
  <div class="row">
    <input id="newUser" placeholder="Username baru">
    <input id="newPass" type="password" placeholder="Password (min 4)">
    <button class="sec" onclick="addUser()">Tambah User</button>
    <span id="userMsg" class="muted"></span>
  </div>

  <script>
    async function poll() {{
      try {{
        const r = await fetch('/px/health');
        const d = await r.json();
        if (d.stats) {{
          document.getElementById('stSeries').textContent = d.stats.series;
          document.getElementById('stEpisodes').textContent = d.stats.episodes;
          document.getElementById('stMovies').textContent = d.stats.movies;
          document.getElementById('stVideos').textContent = d.stats.videos;
          document.getElementById('stUsers').textContent = d.stats.users;
        }}
        if (d.rss_mb != null) document.getElementById('ramVal').textContent = d.rss_mb.toFixed(1) + ' MB';
        document.getElementById('scanState').textContent = d.scanning ? 'sedang memindai...' : 'idle';
        if (d.scanning) setTimeout(poll, 2000);
      }} catch (_) {{}}
    }}
    if ({scanning_js}) setTimeout(poll, 2000);

    async function triggerScan() {{
      document.getElementById('scanState').textContent = 'sedang memindai...';
      await fetch('/px/scan', {{ method: 'POST' }});
      setTimeout(poll, 1000);
    }}
    async function refreshMeta() {{
      document.getElementById('scanState').textContent = 'menarik metadata...';
      await fetch('/px/refresh-metadata', {{ method: 'POST' }});
      setTimeout(poll, 1000);
    }}
    async function addUser() {{
      const username = document.getElementById('newUser').value.trim();
      const password = document.getElementById('newPass').value;
      const r = await fetch('/px/users', {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{ username, password }})
      }});
      const d = await r.json();
      const msg = document.getElementById('userMsg');
      if (r.ok) {{
        msg.textContent = 'User ' + d.username + ' ditambahkan.';
        setTimeout(() => location.reload(), 800);
      }} else {{
        msg.textContent = d.error || 'Gagal menambah user.';
      }}
    }}
  </script>
</body>
</html>"#,
        name = state.config.server_name,
        ver = env!("CARGO_PKG_VERSION"),
        watch_cls = if state.auto_watch_active { "" } else { "off" },
        watch_txt = if state.auto_watch_active { "ON" } else { "OFF" },
        lan_cls = if lan_ok { "" } else { "off" },
        lan_txt = if lan_ok { "ON" } else { "OFF" },
        ram = ram_label,
        uptime = uptime,
        scan_txt = if scanning { "sedang memindai..." } else { "idle" },
        scanning_js = if scanning { "true" } else { "false" },
        series = stats.series,
        episodes = stats.episodes,
        movies = stats.movies,
        videos = stats.videos,
        users = stats.users,
        lib_rows = lib_rows,
        user_rows = user_rows,
    );

    Html(html)
}
