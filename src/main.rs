mod api;
mod auth;
mod config;
mod db;
mod discovery;
mod media_util;
mod metadata;
mod scanner;
mod watcher;

use anyhow::Result;
use axum::{
    routing::{get, post},
    Router,
};
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tower_http::cors::CorsLayer;
use tracing_subscriber::EnvFilter;

use crate::config::AppConfig;
use crate::db::Database;

#[derive(Debug, Clone)]
pub struct QuickConnectEntry {
    pub secret: String,
    pub code: String,
    pub authorized_user_id: Option<String>,
    pub created_at: Instant,
}

#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub username: String,
    pub client_name: String,
    pub item_name: String,
    pub position_ms: i64,
    pub is_paused: bool,
    pub updated_at: Instant,
}

#[derive(Clone)]
pub struct AppState {
    pub config: AppConfig,
    pub db: Database,
    pub server_id: String,
    pub scanning: Arc<AtomicBool>,
    pub lan_discovery_active: Arc<AtomicBool>,
    pub auto_watch_active: bool,
    pub started_at: Instant,
    pub quick_connect: Arc<Mutex<HashMap<String, QuickConnectEntry>>>,
    pub active_sessions: Arc<Mutex<HashMap<String, ActiveSession>>>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("px_stream=info")),
        )
        .init();

    let config = AppConfig::load()?;
    let db_path = config.data_dir.join("px-stream.db");
    let db = Database::open(&db_path)?;
    let server_id = db.get_or_create_server_id()?;
    db.ensure_default_admin()?;

    let scanning = Arc::new(AtomicBool::new(false));
    let lan_discovery_active = Arc::new(AtomicBool::new(false));
    let auto_watch_active =
        watcher::spawn_library_watcher(db.clone(), config.clone(), scanning.clone());

    let state = AppState {
        config: config.clone(),
        db: db.clone(),
        server_id: server_id.clone(),
        scanning: scanning.clone(),
        lan_discovery_active: lan_discovery_active.clone(),
        auto_watch_active,
        started_at: Instant::now(),
        quick_connect: Arc::new(Mutex::new(HashMap::new())),
        active_sessions: Arc::new(Mutex::new(HashMap::new())),
    };

    // Jalankan initial scan di background agar server langsung siap menerima koneksi
    {
        let db_bg = db.clone();
        let cfg_bg = config.clone();
        let flag_bg = scanning.clone();
        tokio::spawn(async move {
            if let Err(e) = scanner::run_full_scan(db_bg, cfg_bg, flag_bg).await {
                tracing::error!("Initial scan gagal: {e}");
            }
        });
    }

    if config.lan_discovery {
        let advertise = if config.advertise_url.trim().is_empty() {
            discovery::detect_advertise_url(&config.bind_addr)
        } else {
            config.advertise_url.trim().to_string()
        };
        discovery::spawn_lan_discovery(
            server_id,
            config.server_name.clone(),
            advertise,
            lan_discovery_active,
        );
    }

    let app = Router::new()
        // Subset API kompatibel Jellyfin (dipakai PX-Player & client Jellyfin)
        .route("/System/Info/Public", get(api::jellyfin::system_info_public))
        .route(
            "/Users/AuthenticateByName",
            post(api::jellyfin::authenticate_by_name),
        )
        .route(
            "/Users/AuthenticateWithQuickConnect",
            post(api::jellyfin::authenticate_with_quick_connect),
        )
        .route(
            "/QuickConnect/Enabled",
            get(api::jellyfin::quick_connect_enabled),
        )
        .route(
            "/QuickConnect/Initiate",
            post(api::jellyfin::quick_connect_initiate),
        )
        .route(
            "/QuickConnect/Connect",
            get(api::jellyfin::quick_connect_status),
        )
        .route("/Users/{user_id}/Views", get(api::jellyfin::get_user_views))
        .route(
            "/Users/{user_id}/Items/Resume",
            get(api::jellyfin::get_resume_items),
        )
        .route("/Users/{user_id}/Items", get(api::jellyfin::get_user_items))
        .route(
            "/Users/{user_id}/Items/{item_id}",
            get(api::jellyfin::get_item_detail),
        )
        .route(
            "/Users/{user_id}/PlayedItems/{item_id}",
            post(api::jellyfin::mark_played).delete(api::jellyfin::mark_unplayed),
        )
        .route(
            "/Users/{user_id}/FavoriteItems/{item_id}",
            post(api::jellyfin::mark_favorite).delete(api::jellyfin::unmark_favorite),
        )
        .route("/Shows/NextUp", get(api::jellyfin::get_next_up))
        .route("/Shows/{series_id}/Seasons", get(api::jellyfin::get_seasons))
        .route(
            "/Shows/{series_id}/Episodes",
            get(api::jellyfin::get_episodes),
        )
        .route(
            "/Items/{item_id}/PlaybackInfo",
            post(api::jellyfin::playback_info),
        )
        .route(
            "/Videos/{item_id}/{stream_file}",
            get(api::jellyfin::stream_video_segment),
        )
        .route(
            "/Videos/{item_id}/{source_id}/Subtitles/{sub_index}/{stream_ext}",
            get(api::jellyfin::serve_external_subtitle),
        )
        .route(
            "/Items/{item_id}/Download",
            get(api::jellyfin::download_item),
        )
        .route(
            "/Items/{item_id}/Images/Primary",
            get(api::jellyfin::get_primary_image),
        )
        .route(
            "/Items/{item_id}/Images/Backdrop/0",
            get(api::jellyfin::get_backdrop_image),
        )
        .route(
            "/Items/{item_id}/Images/Backdrop",
            get(api::jellyfin::get_backdrop_image),
        )
        .route(
            "/MediaSegments/{item_id}",
            get(api::jellyfin::get_media_segments),
        )
        .route(
            "/Sessions/Playing",
            post(api::jellyfin::report_playback_progress),
        )
        .route(
            "/Sessions/Playing/Progress",
            post(api::jellyfin::report_playback_progress),
        )
        .route(
            "/Sessions/Playing/Stopped",
            post(api::jellyfin::report_playback_stopped),
        )
        // Dashboard tunggal (/) + endpoint JSON admin & Mini Web Catalog (/px/*)
        .route("/", get(api::admin::admin_page))
        .route("/px/admin", get(api::admin::redirect_admin))
        .route("/px/health", get(api::admin::health))
        .route("/px/scan", post(api::admin::trigger_scan))
        .route(
            "/px/refresh-metadata",
            post(api::admin::refresh_missing_metadata),
        )
        .route(
            "/px/quickconnect/authorize",
            post(api::admin::authorize_quick_connect),
        )
        .route("/px/users", post(api::admin::create_user))
        .route("/px/catalog", get(api::admin::web_catalog))
        .route(
            "/px/series/{series_id}/episodes",
            get(api::admin::web_series_episodes),
        )
        .route("/px/stream/{item_id}", get(api::admin::web_stream_item))
        .layer(CorsLayer::permissive())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(
        "{} v{} aktif di http://{}",
        config.server_name,
        env!("CARGO_PKG_VERSION"),
        config.bind_addr
    );
    axum::serve(listener, app).await?;
    Ok(())
}
