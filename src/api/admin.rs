use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::scanner;
use crate::AppState;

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
    let active_sessions: Vec<Value> = {
        let mut map = state.active_sessions.lock().unwrap();
        map.retain(|_, s| s.updated_at.elapsed().as_secs() < 120);
        map.values()
            .map(|s| {
                json!({
                    "username": s.username,
                    "client": s.client_name,
                    "item": s.item_name,
                    "position_min": s.position_ms / 60_000,
                    "is_paused": s.is_paused
                })
            })
            .collect()
    };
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
        "active_sessions": active_sessions,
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
pub struct QuickConnectAuthorizeReq {
    pub code: String,
    #[serde(default)]
    pub username: String,
}

pub async fn authorize_quick_connect(
    State(state): State<AppState>,
    Json(body): Json<QuickConnectAuthorizeReq>,
) -> (StatusCode, Json<Value>) {
    let target_user = if body.username.trim().is_empty() {
        state
            .db
            .list_users()
            .ok()
            .and_then(|u| u.into_iter().next())
            .map(|(id, name, _)| (id, name))
    } else {
        state
            .db
            .find_user_by_name(body.username.trim())
            .ok()
            .flatten()
            .map(|u| (u.id, u.username))
    };

    let Some((uid, uname)) = target_user else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "User tidak ditemukan." })),
        );
    };

    let code = body.code.trim();
    let mut map = state.quick_connect.lock().unwrap();
    map.retain(|_, v| v.created_at.elapsed().as_secs() < 300);
    if let Some(entry) = map.values_mut().find(|e| e.code == code) {
        entry.authorized_user_id = Some(uid);
        return (
            StatusCode::OK,
            Json(json!({ "status": "authorized", "username": uname })),
        );
    }

    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "Kode Quick Connect tidak ditemukan atau sudah kedaluwarsa." })),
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
        Ok(()) => (
            StatusCode::CREATED,
            Json(json!({ "status": "created", "username": uname })),
        ),
        Err(e) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": format!("Gagal menambah user: {e}") })),
        ),
    }
}

/// Katalog ringan untuk Mini Web Catalog di dashboard `/` (LAN/Tailscale).
pub async fn web_catalog(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let q = query.get("q").map(String::as_str);
    let types = vec![
        "Series".to_string(),
        "Movie".to_string(),
        "Video".to_string(),
    ];
    let rows = state
        .db
        .query_items("", None, &types, q, true, 200)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|it| {
            let genres: Vec<String> = serde_json::from_str(&it.genres_json).unwrap_or_default();
            json!({
                "id": it.id,
                "name": it.name,
                "type": it.item_type,
                "year": it.production_year,
                "rating": it.community_rating,
                "overview": it.overview,
                "genres": genres,
                "has_poster": !it.primary_image_path.is_empty()
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn web_series_episodes(
    State(state): State<AppState>,
    Path(series_id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let rows = state
        .db
        .get_episodes("", &series_id, None)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|it| {
            json!({
                "id": it.id,
                "name": it.name,
                "season": it.season_number,
                "episode": it.episode_number,
                "container": it.container,
                "duration_min": it.duration_ms / 60_000
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

/// Direct Play HTTP Range stream untuk Mini Web Player / Copy URL ke mpv/VLC (LAN/Tailscale).
pub async fn web_stream_item(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let item = state
        .db
        .get_item_any(&item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let path_str = item.file_path.ok_or(StatusCode::NOT_FOUND)?;
    let file_path = PathBuf::from(&path_str);
    if !file_path.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    let svc = ServeFile::new(file_path);
    let resp = svc
        .oneshot(req)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_response();
    Ok(resp)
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
  body {{ margin:0; font-family:system-ui,-apple-system,sans-serif; background:#000; color:#f4f4f5; padding:20px; max-width:1040px; margin:0 auto; }}
  h1 {{ font-size:1.3rem; margin:0 0 6px; display:flex; align-items:center; gap:8px; flex-wrap:wrap; }}
  h2 {{ font-size:0.98rem; margin:20px 0 10px; color:#d4d4d8; }}
  .muted {{ color:#a1a1aa; font-size:0.85rem; }}
  .tabs {{ display:flex; gap:8px; margin:16px 0; border-bottom:1px solid #262626; padding-bottom:10px; }}
  .tab {{ background:#141414; color:#a1a1aa; border:1px solid #262626; border-radius:8px; padding:8px 14px; font-weight:600; cursor:pointer; font-size:0.88rem; }}
  .tab.active {{ background:#fff; color:#000; border-color:#fff; }}
  .grid {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(125px,1fr)); gap:10px; margin:14px 0; }}
  .card {{ background:#141414; border:1px solid #262626; border-radius:10px; padding:13px; }}
  .num {{ font-size:1.4rem; font-weight:700; }}
  .catalog {{ display:grid; grid-template-columns:repeat(auto-fill,minmax(145px,1fr)); gap:12px; margin-top:12px; }}
  .poster-card {{ background:#141414; border:1px solid #262626; border-radius:10px; overflow:hidden; cursor:pointer; transition:border-color .15s; }}
  .poster-card:hover {{ border-color:#fff; }}
  .poster-img {{ width:100%; aspect-ratio:2/3; object-fit:cover; background:#09090b; display:block; }}
  .poster-meta {{ padding:8px 10px; }}
  .poster-title {{ font-size:0.84rem; font-weight:600; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }}
  .poster-sub {{ font-size:0.74rem; color:#a1a1aa; margin-top:2px; }}
  .actions {{ display:flex; gap:8px; flex-wrap:wrap; margin:14px 0; }}
  table {{ width:100%; border-collapse:collapse; background:#141414; border:1px solid #262626; border-radius:10px; overflow:hidden; }}
  th, td {{ text-align:left; padding:9px 12px; border-bottom:1px solid #262626; font-size:0.86rem; }}
  th {{ color:#a1a1aa; font-weight:600; }}
  button {{ background:#fff; color:#000; border:0; border-radius:8px; padding:8px 14px; font-weight:600; cursor:pointer; font-size:0.85rem; }}
  button.sec {{ background:#141414; color:#f4f4f5; border:1px solid #262626; }}
  button:hover {{ opacity:.9; }}
  input {{ background:#09090b; color:#f4f4f5; border:1px solid #262626; border-radius:8px; padding:8px 10px; font-size:0.86rem; }}
  .pill {{ display:inline-block; padding:2px 8px; border-radius:99px; font-size:0.72rem; font-weight:600; background:#22c55e22; color:#22c55e; border:1px solid #22c55e55; }}
  .pill.off {{ background:#71717a22; color:#a1a1aa; border-color:#3f3f46; }}
  .row {{ display:flex; gap:8px; flex-wrap:wrap; margin-top:10px; align-items:center; }}
  .modal-bg {{ position:fixed; inset:0; background:#000000cc; display:none; align-items:center; justify-content:center; padding:16px; z-index:50; }}
  .modal {{ background:#141414; border:1px solid #262626; border-radius:12px; width:100%; max-width:780px; max-height:88vh; overflow:auto; padding:18px; }}
  .ep-row {{ display:flex; justify-content:space-between; align-items:center; gap:8px; padding:8px 10px; border-bottom:1px solid #262626; }}
  video {{ width:100%; max-height:65vh; background:#000; border-radius:8px; margin-top:10px; }}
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

  <div class="tabs">
    <button class="tab active" id="tabBtnAdmin" onclick="switchTab('admin')">Server &amp; Admin</button>
    <button class="tab" id="tabBtnCatalog" onclick="switchTab('catalog')">Katalog &amp; Putar</button>
  </div>

  <div id="viewAdmin">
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

    <h2>Sesi Aktif</h2>
    <div class="card" id="sessionsBox"><span class="muted">Belum ada pemutaran aktif.</span></div>

    <h2>Quick Connect (Kode 6 Digit)</h2>
    <div class="row">
      <input id="qcCode" placeholder="Contoh: 123456" maxlength="6" style="width:150px">
      <button class="sec" onclick="authQc()">Izinkan Perangkat</button>
      <span id="qcMsg" class="muted"></span>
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
  </div>

  <div id="viewCatalog" style="display:none">
    <div class="row" style="margin-top:0">
      <input id="catSearch" placeholder="Cari anime atau film..." style="flex:1;min-width:220px" oninput="loadCatalog()">
      <span class="muted" id="catCount"></span>
    </div>
    <div class="catalog" id="catGrid"></div>
  </div>

  <div class="modal-bg" id="modalBg" onclick="if(event.target===this)closeModal()">
    <div class="modal">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:10px">
        <b id="modalTitle">Detail</b>
        <button class="sec" onclick="closeModal()">Tutup</button>
      </div>
      <div id="modalBody" style="margin-top:10px"></div>
    </div>
  </div>

  <script>
    function switchTab(t) {{
      document.getElementById('viewAdmin').style.display = t === 'admin' ? '' : 'none';
      document.getElementById('viewCatalog').style.display = t === 'catalog' ? '' : 'none';
      document.getElementById('tabBtnAdmin').className = 'tab' + (t === 'admin' ? ' active' : '');
      document.getElementById('tabBtnCatalog').className = 'tab' + (t === 'catalog' ? ' active' : '');
      if (t === 'catalog') loadCatalog();
    }}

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
        const sb = document.getElementById('sessionsBox');
        if (d.active_sessions && d.active_sessions.length > 0) {{
          sb.innerHTML = d.active_sessions.map(s =>
            `<div style="padding:4px 0"><b>${{s.username}}</b> (${{s.client}}) — ${{s.item}} <span class="muted">(${{s.is_paused ? 'Dijeda' : 'Diputar'}} • ${{s.position_min}}m)</span></div>`
          ).join('');
        }} else {{
          sb.innerHTML = '<span class="muted">Belum ada pemutaran aktif.</span>';
        }}
        if (d.scanning) setTimeout(poll, 2000);
      }} catch (_) {{}}
    }}
    poll();
    setInterval(poll, 10000);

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
    async function authQc() {{
      const code = document.getElementById('qcCode').value.trim();
      const r = await fetch('/px/quickconnect/authorize', {{
        method: 'POST',
        headers: {{ 'Content-Type': 'application/json' }},
        body: JSON.stringify({{ code }})
      }});
      const d = await r.json();
      document.getElementById('qcMsg').textContent = r.ok ? ('Diizinkan untuk ' + d.username) : (d.error || 'Gagal');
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

    let catLoaded = false;
    async function loadCatalog() {{
      const q = document.getElementById('catSearch').value.trim();
      const r = await fetch('/px/catalog?q=' + encodeURIComponent(q));
      const d = await r.json();
      const items = d.items || [];
      document.getElementById('catCount').textContent = items.length + ' item';
      const grid = document.getElementById('catGrid');
      grid.innerHTML = items.map(it => {{
        const img = it.has_poster ? `/Items/${{it.id}}/Images/Primary?maxWidth=240` : '';
        const sub = [it.year || '', it.rating ? ('★ ' + it.rating) : ''].filter(Boolean).join(' • ');
        return `<div class="poster-card" onclick='openItem(${{JSON.stringify(it)}})'>
          ${{img ? `<img class="poster-img" loading="lazy" src="${{img}}">` : `<div class="poster-img"></div>`}}
          <div class="poster-meta">
            <div class="poster-title" title="${{it.name}}">${{it.name}}</div>
            <div class="poster-sub">${{sub || it.type}}</div>
          </div>
        </div>`;
      }}).join('');
      catLoaded = true;
    }}

    async function openItem(it) {{
      document.getElementById('modalTitle').textContent = it.name;
      const body = document.getElementById('modalBody');
      const overview = it.overview ? `<p class="muted" style="margin:0 0 10px;line-height:1.45">${{it.overview}}</p>` : '';
      if (it.type === 'Series') {{
        body.innerHTML = overview + '<div class="muted">Memuat episode...</div>';
        document.getElementById('modalBg').style.display = 'flex';
        const r = await fetch('/px/series/' + it.id + '/episodes');
        const d = await r.json();
        const eps = d.items || [];
        body.innerHTML = overview + eps.map(ep => {{
          const code = ep.season != null && ep.episode != null ? `S${{String(ep.season).padStart(2,'0')}}E${{String(ep.episode).padStart(2,'0')}}` : '';
          const url = location.origin + '/px/stream/' + ep.id;
          return `<div class="ep-row">
            <div><b>${{code}}</b> ${{ep.name}} <span class="muted">(${{ep.duration_min}}m • ${{ep.container}})</span></div>
            <div style="display:flex;gap:6px">
              <button onclick="playDirect('${{ep.id}}', '${{it.name.replace(/'/g,'')}} ${{code}}')">Putar</button>
              <button class="sec" onclick="copyUrl('${{url}}')">Copy URL</button>
            </div>
          </div>`;
        }}).join('');
      }} else {{
        const url = location.origin + '/px/stream/' + it.id;
        body.innerHTML = overview + `<div class="actions">
          <button onclick="playDirect('${{it.id}}', '${{it.name.replace(/'/g,'')}}')">Putar di Browser</button>
          <button class="sec" onclick="copyUrl('${{url}}')">Copy URL (mpv/VLC)</button>
        </div>`;
        document.getElementById('modalBg').style.display = 'flex';
      }}
    }}

    function playDirect(id, title) {{
      const url = location.origin + '/px/stream/' + id;
      document.getElementById('modalTitle').textContent = title;
      document.getElementById('modalBody').innerHTML =
        `<video controls autoplay src="${{url}}"></video>
         <div class="row"><button class="sec" onclick="copyUrl('${{url}}')">Copy Stream URL (mpv/VLC)</button>
         <span class="muted">Jika browser tidak mendukung audio/codec MKV, buka URL di mpv/VLC atau tonton lewat PX-Player.</span></div>`;
    }}

    function copyUrl(url) {{
      navigator.clipboard?.writeText(url);
      alert('URL disalin: ' + url);
    }}

    function closeModal() {{
      document.getElementById('modalBg').style.display = 'none';
      document.getElementById('modalBody').innerHTML = '';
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
