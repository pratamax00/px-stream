use axum::{
    body::Body,
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

use crate::auth;
use crate::db::{ItemRow, MediaStreamInfo, UserRow};
use crate::media_util;
use crate::{ActiveSession, AppState, QuickConnectEntry};
use rand::Rng;
use std::time::Instant;

fn require_user(
    state: &AppState,
    headers: &HeaderMap,
    query: &HashMap<String, String>,
) -> Result<UserRow, StatusCode> {
    let api_key = query
        .get("api_key")
        .or_else(|| query.get("ApiKey"))
        .map(String::as_str);
    let token = auth::extract_token(headers, api_key).ok_or(StatusCode::UNAUTHORIZED)?;
    state
        .db
        .verify_session_token(&token)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)
}

pub async fn system_info_public(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "Id": state.server_id,
        "ServerName": state.config.server_name,
        "Version": "10.10.0-pxstream",
        "ProductName": "PX-Stream",
        "OperatingSystem": std::env::consts::OS,
        "StartupWizardCompleted": true
    }))
}

#[derive(Debug, Deserialize)]
pub struct AuthRequest {
    #[serde(rename = "Username", alias = "username")]
    pub username: String,
    #[serde(default, rename = "Pw", alias = "pw", alias = "Password")]
    pub pw: String,
}

pub async fn authenticate_by_name(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AuthRequest>,
) -> Result<Json<Value>, StatusCode> {
    let user = state
        .db
        .find_user_by_name(body.username.trim())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !auth::verify_password(&body.pw, &user.password_hash) {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let (device_id, client_name) = auth::extract_client_meta(&headers);
    let token = state
        .db
        .create_session(&user.id, &device_id, &client_name)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(json!({
        "AccessToken": token,
        "ServerId": state.server_id,
        "User": {
            "Id": user.id,
            "Name": user.username,
            "ServerId": state.server_id,
            "HasPassword": true
        }
    })))
}

pub async fn get_user_views(
    State(state): State<AppState>,
    Path(_user_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let _user = require_user(&state, &headers, &query)?;
    let libs = state
        .db
        .list_libraries()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let items: Vec<Value> = libs
        .into_iter()
        .map(|lib| {
            // PX-Player memetakan "tvshows" -> Series, "movies" -> Movie, lainnya -> Movie/Series/Video
            let jf_collection_type = match lib.collection_type.to_ascii_lowercase().as_str() {
                "anime" | "tvshows" => "tvshows",
                "movies" => "movies",
                _ => "homevideos",
            };
            json!({
                "Id": lib.id,
                "Name": lib.name,
                "Type": "CollectionFolder",
                "CollectionType": jf_collection_type
            })
        })
        .collect();

    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn get_resume_items(
    State(state): State<AppState>,
    Path(_user_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let limit = query
        .get("Limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(16)
        .clamp(1, 100);
    let rows = state
        .db
        .get_resume_items(&user.id, limit)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows.iter().map(serialize_item).collect();
    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn get_user_items(
    State(state): State<AppState>,
    Path(_user_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let parent_id = query.get("ParentId").map(String::as_str);
    let search_term = query.get("SearchTerm").map(String::as_str);
    let sort_by_name = query
        .get("SortBy")
        .map(|s| s.to_ascii_lowercase().starts_with("sortname"))
        .unwrap_or(false);
    let limit = query
        .get("Limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(120)
        .clamp(1, 500);
    let include_types: Vec<String> = query
        .get("IncludeItemTypes")
        .map(|s| {
            s.split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let rows = state
        .db
        .query_items(&user.id, parent_id, &include_types, search_term, sort_by_name, limit)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows.iter().map(serialize_item).collect();
    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn get_item_detail(
    State(state): State<AppState>,
    Path((_user_id, item_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let item = state
        .db
        .get_item(&user.id, &item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(serialize_item(&item)))
}

pub async fn get_seasons(
    State(state): State<AppState>,
    Path(series_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let rows = state
        .db
        .get_seasons(&user.id, &series_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows.iter().map(serialize_item).collect();
    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn get_episodes(
    State(state): State<AppState>,
    Path(series_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let season_id = query.get("SeasonId").map(String::as_str);
    let rows = state
        .db
        .get_episodes(&user.id, &series_id, season_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows.iter().map(serialize_item).collect();
    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn get_next_up(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let limit = query
        .get("Limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(16)
        .clamp(1, 100);
    let rows = state
        .db
        .get_next_up_items(&user.id, limit)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = rows.iter().map(serialize_item).collect();
    Ok(Json(json!({
        "Items": items,
        "TotalRecordCount": items.len()
    })))
}

pub async fn mark_played(
    State(state): State<AppState>,
    Path((_user_id, item_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    state
        .db
        .set_played(&user.id, &item_id, true)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "Played": true, "PlaybackPositionTicks": 0 })))
}

pub async fn mark_unplayed(
    State(state): State<AppState>,
    Path((_user_id, item_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    state
        .db
        .set_played(&user.id, &item_id, false)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "Played": false })))
}

pub async fn mark_favorite(
    State(state): State<AppState>,
    Path((_user_id, item_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    state
        .db
        .set_favorite(&user.id, &item_id, true)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "IsFavorite": true })))
}

pub async fn unmark_favorite(
    State(state): State<AppState>,
    Path((_user_id, item_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    state
        .db
        .set_favorite(&user.id, &item_id, false)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "IsFavorite": false })))
}

pub async fn serve_external_subtitle(
    State(state): State<AppState>,
    Path((item_id, _source_id, sub_index, _stream_ext)): Path<(String, String, i32, String)>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let item = state
        .db
        .get_item_any(&item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let streams: Vec<MediaStreamInfo> =
        serde_json::from_str(&item.media_streams_json).unwrap_or_default();
    let sub_path = streams
        .into_iter()
        .find(|s| s.is_external && s.index == sub_index)
        .and_then(|s| s.external_path)
        .ok_or(StatusCode::NOT_FOUND)?;
    let path = PathBuf::from(&sub_path);
    if !path.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    let svc = ServeFile::new(path);
    let resp = svc
        .oneshot(req)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_response();
    Ok(resp)
}

pub async fn quick_connect_enabled() -> Json<Value> {
    Json(json!(true))
}

pub async fn quick_connect_initiate(State(state): State<AppState>) -> Json<Value> {
    let secret = Uuid::new_v4().simple().to_string();
    let code: u32 = rand::thread_rng().gen_range(100_000..999_999);
    let code_str = format!("{code:06}");
    let entry = QuickConnectEntry {
        secret: secret.clone(),
        code: code_str.clone(),
        authorized_user_id: None,
        created_at: Instant::now(),
    };
    {
        let mut map = state.quick_connect.lock().unwrap();
        map.retain(|_, v| v.created_at.elapsed().as_secs() < 300);
        map.insert(secret.clone(), entry);
    }
    Json(json!({
        "Authenticated": false,
        "Secret": secret,
        "Code": code_str
    }))
}

pub async fn quick_connect_status(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let secret = query
        .get("secret")
        .or_else(|| query.get("Secret"))
        .ok_or(StatusCode::BAD_REQUEST)?;
    let map = state.quick_connect.lock().unwrap();
    let entry = map.get(secret).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({
        "Authenticated": entry.authorized_user_id.is_some(),
        "Secret": entry.secret,
        "Code": entry.code
    })))
}

#[derive(Debug, Deserialize)]
pub struct QuickConnectAuthReq {
    #[serde(rename = "Secret", alias = "secret")]
    pub secret: String,
}

pub async fn authenticate_with_quick_connect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<QuickConnectAuthReq>,
) -> Result<Json<Value>, StatusCode> {
    let user_id = {
        let mut map = state.quick_connect.lock().unwrap();
        let entry = map.get(&body.secret).ok_or(StatusCode::NOT_FOUND)?;
        let uid = entry.authorized_user_id.clone().ok_or(StatusCode::UNAUTHORIZED)?;
        map.remove(&body.secret);
        uid
    };
    let user = state
        .db
        .find_user_by_id(&user_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let (device_id, client_name) = auth::extract_client_meta(&headers);
    let token = state
        .db
        .create_session(&user.id, &device_id, &client_name)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({
        "AccessToken": token,
        "ServerId": state.server_id,
        "User": {
            "Id": user.id,
            "Name": user.username,
            "ServerId": state.server_id,
            "HasPassword": true
        }
    })))
}

pub async fn playback_info(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let item = state
        .db
        .get_item(&user.id, &item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let play_session_id = Uuid::new_v4().simple().to_string();
    Ok(Json(json!({
        "PlaySessionId": play_session_id,
        "MediaSources": [serialize_media_source(&item)]
    })))
}

pub async fn stream_video_segment(
    State(state): State<AppState>,
    Path((item_id, stream_file)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    if !stream_file.starts_with("stream") {
        return Err(StatusCode::NOT_FOUND);
    }
    let _user = require_user(&state, req.headers(), &query)?;
    serve_item_file(&state, &item_id, req, false).await
}

pub async fn download_item(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let _user = require_user(&state, req.headers(), &query)?;
    serve_item_file(&state, &item_id, req, true).await
}

async fn serve_item_file(
    state: &AppState,
    item_id: &str,
    req: Request<Body>,
    as_attachment: bool,
) -> Result<Response, StatusCode> {
    let item = state
        .db
        .get_item_any(item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let path_str = item.file_path.ok_or(StatusCode::NOT_FOUND)?;
    let file_path = PathBuf::from(&path_str);
    if !file_path.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }

    let svc = ServeFile::new(&file_path);
    let mut resp = svc
        .oneshot(req)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_response();

    if as_attachment {
        if let Some(fname) = file_path.file_name().and_then(|n| n.to_str()) {
            let safe = fname.replace('"', "_");
            if let Ok(val) = HeaderValue::from_str(&format!("attachment; filename=\"{safe}\"")) {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, val);
            }
        }
    }

    Ok(resp)
}

pub async fn get_primary_image(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let max_width = query
        .get("maxWidth")
        .or_else(|| query.get("MaxWidth"))
        .and_then(|s| s.parse::<u32>().ok());
    serve_image(&state, &item_id, false, max_width, req).await
}

pub async fn get_backdrop_image(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let max_width = query
        .get("maxWidth")
        .or_else(|| query.get("MaxWidth"))
        .and_then(|s| s.parse::<u32>().ok());
    serve_image(&state, &item_id, true, max_width, req).await
}

async fn serve_image(
    state: &AppState,
    item_id: &str,
    backdrop: bool,
    max_width: Option<u32>,
    req: Request<Body>,
) -> Result<Response, StatusCode> {
    let item = state
        .db
        .get_item_any(item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;

    let cache_root = state.config.image_cache_dir();

    let mut chosen = if backdrop {
        if !item.backdrop_image_path.is_empty() {
            item.backdrop_image_path.clone()
        } else {
            item.primary_image_path.clone()
        }
    } else if !item.primary_image_path.is_empty() {
        item.primary_image_path.clone()
    } else {
        String::new()
    };

    // Thumbnail Episode / Video on-demand via ffmpeg (1 frame, dicache di disk)
    if !backdrop && chosen.is_empty() && (item.item_type == "Episode" || item.item_type == "Video") {
        if let Some(ref video_str) = item.file_path {
            let vpath = PathBuf::from(video_str);
            let croot = cache_root.clone();
            let iid = item.id.clone();
            let dur = item.duration_ms;
            let generated = tokio::task::spawn_blocking(move || {
                media_util::get_or_create_episode_thumb(&vpath, dur, &croot, &iid)
            })
            .await
            .ok()
            .flatten();
            if let Some(gen_path) = generated {
                let s = gen_path.to_string_lossy().to_string();
                let _ = state.db.set_primary_image_path(&item.id, &s);
                chosen = s;
            }
        }
    }

    // Fallback ke poster Series jika masih kosong
    if chosen.is_empty() {
        if let Some(sid) = &item.series_id {
            chosen = state
                .db
                .get_item_any(sid)
                .ok()
                .flatten()
                .map(|s| {
                    if backdrop && !s.backdrop_image_path.is_empty() {
                        s.backdrop_image_path
                    } else {
                        s.primary_image_path
                    }
                })
                .unwrap_or_default();
        }
    }

    if chosen.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    let orig_path = PathBuf::from(&chosen);
    if !orig_path.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }

    let final_path = if let Some(mw) = max_width {
        if mw > 0 && mw < 1600 {
            let src = orig_path.clone();
            let croot = cache_root.clone();
            let iid = item_id.to_string();
            let kind = if backdrop { "backdrop" } else { "primary" };
            tokio::task::spawn_blocking(move || {
                media_util::get_or_create_resized_image(&src, &croot, &iid, kind, mw)
            })
            .await
            .unwrap_or(orig_path)
        } else {
            orig_path
        }
    } else {
        orig_path
    };

    let svc = ServeFile::new(final_path);
    let resp = svc
        .oneshot(req)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_response();
    Ok(resp)
}

pub async fn get_media_segments(
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let _user = require_user(&state, &headers, &query)?;
    let segs = state
        .db
        .get_media_segments(&item_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: Vec<Value> = segs
        .into_iter()
        .map(|s| {
            json!({
                "Type": s.segment_type,
                "StartTicks": s.start_ms * 10_000,
                "EndTicks": s.end_ms * 10_000
            })
        })
        .collect();
    Ok(Json(json!({ "Items": items })))
}

#[derive(Debug, Deserialize)]
pub struct PlaybackProgressPayload {
    #[serde(rename = "ItemId", alias = "itemId")]
    pub item_id: String,
    #[serde(default, rename = "PositionTicks", alias = "positionTicks")]
    pub position_ticks: i64,
    #[serde(default, rename = "IsPaused", alias = "isPaused")]
    pub is_paused: bool,
}

pub async fn report_playback_progress(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<PlaybackProgressPayload>,
) -> Result<StatusCode, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let pos_ms = (body.position_ticks / 10_000).max(0);
    state
        .db
        .upsert_progress(&user.id, &body.item_id, pos_ms)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let (device_id, client_name) = auth::extract_client_meta(&headers);
    let item_label = state
        .db
        .get_item_any(&body.item_id)
        .ok()
        .flatten()
        .map(|it| {
            if !it.series_name.is_empty() {
                format!("{} — {}", it.series_name, it.name)
            } else {
                it.name
            }
        })
        .unwrap_or_else(|| body.item_id.clone());

    let mut sessions = state.active_sessions.lock().unwrap();
    sessions.retain(|_, s| s.updated_at.elapsed().as_secs() < 120);
    sessions.insert(
        format!("{}:{device_id}", user.id),
        ActiveSession {
            username: user.username,
            client_name,
            item_name: item_label,
            position_ms: pos_ms,
            is_paused: body.is_paused,
            updated_at: Instant::now(),
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

pub async fn report_playback_stopped(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<PlaybackProgressPayload>,
) -> Result<StatusCode, StatusCode> {
    let user = require_user(&state, &headers, &query)?;
    let pos_ms = (body.position_ticks / 10_000).max(0);
    state
        .db
        .upsert_progress(&user.id, &body.item_id, pos_ms)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let (device_id, _) = auth::extract_client_meta(&headers);
    let mut sessions = state.active_sessions.lock().unwrap();
    sessions.remove(&format!("{}:{device_id}", user.id));
    Ok(StatusCode::NO_CONTENT)
}

fn serialize_media_source(item: &ItemRow) -> Value {
    let parsed_streams: Vec<MediaStreamInfo> =
        serde_json::from_str(&item.media_streams_json).unwrap_or_default();
    let jf_streams: Vec<Value> = parsed_streams
        .into_iter()
        .map(|s| {
            let mut obj = json!({
                "Index": s.index,
                "Type": s.stream_type,
                "Codec": s.codec,
                "Language": s.language,
                "DisplayTitle": s.display_title,
                "IsDefault": s.is_default,
                "IsExternal": s.is_external
            });
            if s.is_external {
                obj["DeliveryMethod"] = json!("External");
                obj["DeliveryUrl"] = json!(format!(
                    "/Videos/{}/{}/Subtitles/{}/Stream.{}",
                    item.id, item.id, s.index, s.codec
                ));
            }
            if let Some(w) = s.width {
                obj["Width"] = json!(w);
            }
            if let Some(h) = s.height {
                obj["Height"] = json!(h);
            }
            obj
        })
        .collect();

    json!({
        "Id": item.id,
        "Container": item.container,
        "Size": item.file_size,
        "RunTimeTicks": item.duration_ms * 10_000,
        "SupportsDirectPlay": true,
        "SupportsDirectStream": true,
        "SupportsTranscoding": false,
        "MediaStreams": jf_streams
    })
}

fn serialize_item(item: &ItemRow) -> Value {
    let mut image_tags = serde_json::Map::new();
    if !item.primary_image_path.is_empty() {
        image_tags.insert("Primary".to_string(), json!("1"));
    }
    let backdrop_tags: Vec<&str> = if !item.backdrop_image_path.is_empty() {
        vec!["1"]
    } else {
        vec![]
    };

    let media_sources = if item.file_path.is_some() {
        vec![serialize_media_source(item)]
    } else {
        vec![]
    };

    let genres: Vec<String> = serde_json::from_str(&item.genres_json).unwrap_or_default();
    let studios: Vec<Value> = serde_json::from_str::<Vec<String>>(&item.studios_json)
        .unwrap_or_default()
        .into_iter()
        .map(|s| json!({ "Name": s }))
        .collect();

    let mut obj = json!({
        "Id": item.id,
        "Name": item.name,
        "Type": item.item_type,
        "Overview": item.overview,
        "Genres": genres,
        "Studios": studios,
        "RunTimeTicks": item.duration_ms * 10_000,
        "ImageTags": Value::Object(image_tags),
        "BackdropImageTags": backdrop_tags,
        "UserData": {
            "PlaybackPositionTicks": item.position_ms * 10_000,
            "Played": item.is_played,
            "IsFavorite": item.is_favorite
        },
        "MediaSources": media_sources
    });

    if let Some(y) = item.production_year {
        obj["ProductionYear"] = json!(y);
    }
    if let Some(r) = item.community_rating {
        obj["CommunityRating"] = json!(r);
    }
    if let Some(sid) = &item.series_id {
        obj["SeriesId"] = json!(sid);
    }
    if !item.series_name.is_empty() {
        obj["SeriesName"] = json!(item.series_name);
    }
    if let Some(sn_id) = &item.season_id {
        obj["SeasonId"] = json!(sn_id);
    }
    if let Some(sn) = item.season_number {
        obj["ParentIndexNumber"] = json!(sn);
    }
    if let Some(ep) = item.episode_number {
        obj["IndexNumber"] = json!(ep);
    }

    obj
}
