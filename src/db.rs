use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::auth;
use crate::config::LibraryConfig;

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub is_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRow {
    pub id: String,
    pub name: String,
    pub collection_type: String,
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaStreamInfo {
    pub index: i32,
    pub stream_type: String, // "Video" | "Audio" | "Subtitle"
    pub codec: String,
    pub language: String,
    pub display_title: String,
    pub is_default: bool,
    pub width: Option<i32>,
    pub height: Option<i32>,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub external_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemRow {
    pub id: String,
    pub library_id: String,
    pub parent_id: Option<String>,
    pub series_id: Option<String>,
    pub series_name: String,
    pub season_id: Option<String>,
    pub item_type: String, // "Movie" | "Series" | "Season" | "Episode" | "Video"
    pub name: String,
    pub sort_name: String,
    pub overview: String,
    pub production_year: Option<i32>,
    pub community_rating: Option<f64>,
    pub season_number: Option<i32>,
    pub episode_number: Option<i32>,
    pub file_path: Option<String>,
    pub file_size: i64,
    pub file_mtime: i64,
    pub container: String,
    pub duration_ms: i64,
    pub media_streams_json: String,
    pub primary_image_path: String,
    pub backdrop_image_path: String,
    pub metadata_fetched: bool,
    pub created_at: String,
    pub position_ms: i64,
    pub is_played: bool,
    pub is_favorite: bool,
    pub genres_json: String,
    pub studios_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaSegmentRow {
    pub segment_type: String, // "Intro" | "Outro" | "Recap"
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerStats {
    pub libraries: i64,
    pub series: i64,
    pub movies: i64,
    pub episodes: i64,
    pub videos: i64,
    pub users: i64,
}

impl Database {
    pub fn open(db_path: &Path) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS server_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                is_admin INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                token TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                device_id TEXT NOT NULL,
                client_name TEXT NOT NULL,
                last_seen_at TEXT NOT NULL,
                FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS libraries (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                collection_type TEXT NOT NULL,
                root_path TEXT UNIQUE NOT NULL
            );

            CREATE TABLE IF NOT EXISTS items (
                id TEXT PRIMARY KEY,
                library_id TEXT NOT NULL,
                parent_id TEXT,
                series_id TEXT,
                series_name TEXT NOT NULL DEFAULT '',
                season_id TEXT,
                item_type TEXT NOT NULL,
                name TEXT NOT NULL,
                sort_name TEXT NOT NULL,
                overview TEXT NOT NULL DEFAULT '',
                production_year INTEGER,
                community_rating REAL,
                season_number INTEGER,
                episode_number INTEGER,
                file_path TEXT UNIQUE,
                file_size INTEGER NOT NULL DEFAULT 0,
                file_mtime INTEGER NOT NULL DEFAULT 0,
                container TEXT NOT NULL DEFAULT '',
                duration_ms INTEGER NOT NULL DEFAULT 0,
                media_streams_json TEXT NOT NULL DEFAULT '[]',
                primary_image_path TEXT NOT NULL DEFAULT '',
                backdrop_image_path TEXT NOT NULL DEFAULT '',
                metadata_fetched INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY(library_id) REFERENCES libraries(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_items_library ON items(library_id);
            CREATE INDEX IF NOT EXISTS idx_items_series ON items(series_id);
            CREATE INDEX IF NOT EXISTS idx_items_season ON items(season_id);
            CREATE INDEX IF NOT EXISTS idx_items_type ON items(item_type);

            CREATE TABLE IF NOT EXISTS media_segments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                item_id TEXT NOT NULL,
                segment_type TEXT NOT NULL,
                start_ms INTEGER NOT NULL,
                end_ms INTEGER NOT NULL,
                FOREIGN KEY(item_id) REFERENCES items(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_segments_item ON media_segments(item_id);

            CREATE TABLE IF NOT EXISTS user_progress (
                user_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                position_ms INTEGER NOT NULL DEFAULT 0,
                is_played INTEGER NOT NULL DEFAULT 0,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                last_played_at TEXT NOT NULL,
                PRIMARY KEY (user_id, item_id),
                FOREIGN KEY(user_id) REFERENCES users(id) ON DELETE CASCADE,
                FOREIGN KEY(item_id) REFERENCES items(id) ON DELETE CASCADE
            );
            ",
        )?;

        // Migrasi idempoten untuk DB dari v0.1/v0.2
        let _ = conn.execute("ALTER TABLE user_progress ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0", []);
        let _ = conn.execute("ALTER TABLE items ADD COLUMN genres_json TEXT NOT NULL DEFAULT '[]'", []);
        let _ = conn.execute("ALTER TABLE items ADD COLUMN studios_json TEXT NOT NULL DEFAULT '[]'", []);

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn get_or_create_server_id(&self) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let existing: Option<String> = conn
            .query_row(
                "SELECT value FROM server_meta WHERE key = 'server_id'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = Uuid::new_v4().simple().to_string();
        conn.execute(
            "INSERT INTO server_meta (key, value) VALUES ('server_id', ?1)",
            params![id],
        )?;
        Ok(id)
    }

    pub fn ensure_default_admin(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        if count > 0 {
            return Ok(());
        }
        let username = std::env::var("PX_ADMIN_USER").unwrap_or_else(|_| "adit".to_string());
        let password =
            std::env::var("PX_ADMIN_PASSWORD").unwrap_or_else(|_| "pxstream".to_string());
        let id = Uuid::new_v4().simple().to_string();
        let hash = auth::hash_password(&password)?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO users (id, username, password_hash, is_admin, created_at) VALUES (?1, ?2, ?3, 1, ?4)",
            params![id, username, hash, now],
        )?;
        tracing::info!(
            "Akun admin awal dibuat: username='{}' (atur PX_ADMIN_PASSWORD atau ganti lewat config/DB).",
            username
        );
        Ok(())
    }

    pub fn find_user_by_id(&self, user_id: &str) -> Result<Option<UserRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, username, password_hash, is_admin FROM users WHERE id = ?1",
            params![user_id],
            |r| {
                Ok(UserRow {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    password_hash: r.get(2)?,
                    is_admin: r.get::<_, i64>(3)? != 0,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn find_user_by_name(&self, username: &str) -> Result<Option<UserRow>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, username, password_hash, is_admin FROM users WHERE lower(username) = lower(?1)",
            params![username],
            |r| {
                Ok(UserRow {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    password_hash: r.get(2)?,
                    is_admin: r.get::<_, i64>(3)? != 0,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn create_session(&self, user_id: &str, device_id: &str, client_name: &str) -> Result<String> {
        let token = auth::generate_token();
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (token, user_id, device_id, client_name, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![token, user_id, device_id, client_name, now],
        )?;
        Ok(token)
    }

    pub fn verify_session_token(&self, token: &str) -> Result<Option<UserRow>> {
        let conn = self.conn.lock().unwrap();
        let user: Option<UserRow> = conn
            .query_row(
                "SELECT u.id, u.username, u.password_hash, u.is_admin
                 FROM sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token = ?1",
                params![token],
                |r| {
                    Ok(UserRow {
                        id: r.get(0)?,
                        username: r.get(1)?,
                        password_hash: r.get(2)?,
                        is_admin: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?;
        if user.is_some() {
            let now = Utc::now().to_rfc3339();
            let _ = conn.execute(
                "UPDATE sessions SET last_seen_at = ?1 WHERE token = ?2",
                params![now, token],
            );
        }
        Ok(user)
    }

    pub fn sync_libraries_from_config(&self, libs: &[LibraryConfig]) -> Result<Vec<LibraryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut out = Vec::new();
        for lib in libs {
            let root_str = lib.path.to_string_lossy().to_string();
            let existing: Option<String> = conn
                .query_row(
                    "SELECT id FROM libraries WHERE root_path = ?1",
                    params![root_str],
                    |r| r.get(0),
                )
                .optional()?;
            let id = if let Some(eid) = existing {
                conn.execute(
                    "UPDATE libraries SET name = ?1, collection_type = ?2 WHERE id = ?3",
                    params![lib.name, lib.collection_type, eid],
                )?;
                eid
            } else {
                let new_id = Uuid::new_v4().simple().to_string();
                conn.execute(
                    "INSERT INTO libraries (id, name, collection_type, root_path) VALUES (?1, ?2, ?3, ?4)",
                    params![new_id, lib.name, lib.collection_type, root_str],
                )?;
                new_id
            };
            out.push(LibraryRow {
                id,
                name: lib.name.clone(),
                collection_type: lib.collection_type.clone(),
                root_path: root_str,
            });
        }
        Ok(out)
    }

    pub fn list_libraries(&self) -> Result<Vec<LibraryRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, name, collection_type, root_path FROM libraries ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(LibraryRow {
                id: r.get(0)?,
                name: r.get(1)?,
                collection_type: r.get(2)?,
                root_path: r.get(3)?,
            })
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn find_or_create_series(
        &self,
        library_id: &str,
        name: &str,
        year: Option<i32>,
        primary_img: &str,
        backdrop_img: &str,
    ) -> Result<(String, bool)> {
        let conn = self.conn.lock().unwrap();
        let sort_name = name.to_ascii_lowercase();
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT id, metadata_fetched FROM items WHERE library_id = ?1 AND item_type = 'Series' AND sort_name = ?2",
                params![library_id, sort_name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, fetched)) = existing {
            if !primary_img.is_empty() {
                let _ = conn.execute(
                    "UPDATE items SET primary_image_path = CASE WHEN primary_image_path = '' THEN ?1 ELSE primary_image_path END,
                     backdrop_image_path = CASE WHEN backdrop_image_path = '' THEN ?2 ELSE backdrop_image_path END
                     WHERE id = ?3",
                    params![primary_img, backdrop_img, id],
                );
            }
            return Ok((id, fetched != 0));
        }
        let id = Uuid::new_v4().simple().to_string();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO items (id, library_id, parent_id, item_type, name, sort_name, production_year, primary_image_path, backdrop_image_path, created_at, updated_at)
             VALUES (?1, ?2, ?2, 'Series', ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![id, library_id, name, sort_name, year, primary_img, backdrop_img, now],
        )?;
        Ok((id, false))
    }

    pub fn find_or_create_season(
        &self,
        library_id: &str,
        series_id: &str,
        series_name: &str,
        season_number: i32,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM items WHERE series_id = ?1 AND item_type = 'Season' AND season_number = ?2",
                params![series_id, season_number],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = Uuid::new_v4().simple().to_string();
        let name = if season_number == 0 {
            "Specials".to_string()
        } else {
            format!("Season {season_number}")
        };
        let sort_name = format!("season {:03}", season_number);
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO items (id, library_id, parent_id, series_id, series_name, item_type, name, sort_name, season_number, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, ?4, 'Season', ?5, ?6, ?7, ?8, ?8)",
            params![id, library_id, series_id, series_name, name, sort_name, season_number, now],
        )?;
        Ok(id)
    }

    pub fn check_file_unchanged(&self, file_path: &str, size: i64, mtime: i64) -> Result<Option<(String, bool)>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, metadata_fetched FROM items WHERE file_path = ?1 AND file_size = ?2 AND file_mtime = ?3",
            params![file_path, size, mtime],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()
        .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_media_item(
        &self,
        library_id: &str,
        parent_id: &str,
        series_id: Option<&str>,
        series_name: &str,
        season_id: Option<&str>,
        item_type: &str,
        name: &str,
        year: Option<i32>,
        season_number: Option<i32>,
        episode_number: Option<i32>,
        file_path: &str,
        file_size: i64,
        file_mtime: i64,
        container: &str,
        duration_ms: i64,
        media_streams_json: &str,
        primary_img: &str,
        backdrop_img: &str,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let sort_name = name.to_ascii_lowercase();
        let now = Utc::now().to_rfc3339();
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM items WHERE file_path = ?1",
                params![file_path],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(id) = existing {
            conn.execute(
                "UPDATE items SET
                    library_id = ?1, parent_id = ?2, series_id = ?3, series_name = ?4, season_id = ?5,
                    item_type = ?6, name = ?7, sort_name = ?8, production_year = COALESCE(?9, production_year),
                    season_number = ?10, episode_number = ?11, file_size = ?12, file_mtime = ?13,
                    container = ?14, duration_ms = ?15, media_streams_json = ?16,
                    primary_image_path = CASE WHEN primary_image_path = '' THEN ?17 ELSE primary_image_path END,
                    backdrop_image_path = CASE WHEN backdrop_image_path = '' THEN ?18 ELSE backdrop_image_path END,
                    updated_at = ?19
                 WHERE id = ?20",
                params![
                    library_id, parent_id, series_id, series_name, season_id,
                    item_type, name, sort_name, year,
                    season_number, episode_number, file_size, file_mtime,
                    container, duration_ms, media_streams_json,
                    primary_img, backdrop_img, now, id
                ],
            )?;
            Ok(id)
        } else {
            let id = Uuid::new_v4().simple().to_string();
            conn.execute(
                "INSERT INTO items (
                    id, library_id, parent_id, series_id, series_name, season_id,
                    item_type, name, sort_name, production_year, season_number, episode_number,
                    file_path, file_size, file_mtime, container, duration_ms, media_streams_json,
                    primary_image_path, backdrop_image_path, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?21)",
                params![
                    id, library_id, parent_id, series_id, series_name, season_id,
                    item_type, name, sort_name, year, season_number, episode_number,
                    file_path, file_size, file_mtime, container, duration_ms, media_streams_json,
                    primary_img, backdrop_img, now
                ],
            )?;
            Ok(id)
        }
    }

    pub fn replace_media_segments(&self, item_id: &str, segments: &[MediaSegmentRow]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM media_segments WHERE item_id = ?1", params![item_id])?;
        for seg in segments {
            conn.execute(
                "INSERT INTO media_segments (item_id, segment_type, start_ms, end_ms) VALUES (?1, ?2, ?3, ?4)",
                params![item_id, seg.segment_type, seg.start_ms, seg.end_ms],
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_item_metadata(
        &self,
        item_id: &str,
        overview: Option<&str>,
        year: Option<i32>,
        rating: Option<f64>,
        primary_img: Option<&str>,
        backdrop_img: Option<&str>,
        genres_json: Option<&str>,
        studios_json: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE items SET
                overview = COALESCE(?1, overview),
                production_year = COALESCE(?2, production_year),
                community_rating = COALESCE(?3, community_rating),
                primary_image_path = CASE WHEN ?4 IS NOT NULL AND ?4 != '' THEN ?4 ELSE primary_image_path END,
                backdrop_image_path = CASE WHEN ?5 IS NOT NULL AND ?5 != '' THEN ?5 ELSE backdrop_image_path END,
                genres_json = CASE WHEN ?6 IS NOT NULL AND ?6 != '[]' THEN ?6 ELSE genres_json END,
                studios_json = CASE WHEN ?7 IS NOT NULL AND ?7 != '[]' THEN ?7 ELSE studios_json END,
                metadata_fetched = 1,
                updated_at = ?8
             WHERE id = ?9",
            params![overview, year, rating, primary_img, backdrop_img, genres_json, studios_json, now, item_id],
        )?;
        Ok(())
    }

    pub fn set_primary_image_path(&self, item_id: &str, path: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE items SET primary_image_path = ?1 WHERE id = ?2",
            params![path, item_id],
        )?;
        Ok(())
    }

    pub fn mark_metadata_fetched(&self, item_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE items SET metadata_fetched = 1 WHERE id = ?1", params![item_id])?;
        Ok(())
    }

    fn map_item_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ItemRow> {
        Ok(ItemRow {
            id: r.get(0)?,
            library_id: r.get(1)?,
            parent_id: r.get(2)?,
            series_id: r.get(3)?,
            series_name: r.get(4)?,
            season_id: r.get(5)?,
            item_type: r.get(6)?,
            name: r.get(7)?,
            sort_name: r.get(8)?,
            overview: r.get(9)?,
            production_year: r.get(10)?,
            community_rating: r.get(11)?,
            season_number: r.get(12)?,
            episode_number: r.get(13)?,
            file_path: r.get(14)?,
            file_size: r.get(15)?,
            file_mtime: r.get(16)?,
            container: r.get(17)?,
            duration_ms: r.get(18)?,
            media_streams_json: r.get(19)?,
            primary_image_path: r.get(20)?,
            backdrop_image_path: r.get(21)?,
            metadata_fetched: r.get::<_, i64>(22)? != 0,
            created_at: r.get(23)?,
            position_ms: r.get(24)?,
            is_played: r.get::<_, i64>(25)? != 0,
            is_favorite: r.get::<_, i64>(26)? != 0,
            genres_json: r.get(27)?,
            studios_json: r.get(28)?,
        })
    }

    const ITEM_SELECT: &'static str = "
        SELECT i.id, i.library_id, i.parent_id, i.series_id, i.series_name, i.season_id,
               i.item_type, i.name, i.sort_name, i.overview, i.production_year, i.community_rating,
               i.season_number, i.episode_number, i.file_path, i.file_size, i.file_mtime,
               i.container, i.duration_ms, i.media_streams_json, i.primary_image_path,
               i.backdrop_image_path, i.metadata_fetched, i.created_at,
               COALESCE(p.position_ms, 0), COALESCE(p.is_played, 0), COALESCE(p.is_favorite, 0),
               i.genres_json, i.studios_json
        FROM items i
        LEFT JOIN user_progress p ON p.item_id = i.id AND p.user_id = ?1
    ";

    pub fn get_item(&self, user_id: &str, item_id: &str) -> Result<Option<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("{} WHERE i.id = ?2", Self::ITEM_SELECT);
        conn.query_row(&sql, params![user_id, item_id], Self::map_item_row)
            .optional()
            .map_err(Into::into)
    }

    pub fn get_item_any(&self, item_id: &str) -> Result<Option<ItemRow>> {
        self.get_item("", item_id)
    }

    pub fn get_resume_items(&self, user_id: &str, limit: i64) -> Result<Vec<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "{} WHERE p.user_id = ?1 AND p.position_ms > 5000 AND p.is_played = 0 AND i.file_path IS NOT NULL
             ORDER BY p.last_played_at DESC LIMIT ?2",
            Self::ITEM_SELECT
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![user_id, limit], Self::map_item_row)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn query_items(
        &self,
        user_id: &str,
        parent_id: Option<&str>,
        include_types: &[String],
        search_term: Option<&str>,
        sort_by_name: bool,
        limit: i64,
    ) -> Result<Vec<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        let mut sql = format!("{} WHERE 1=1", Self::ITEM_SELECT);
        let mut bind_vals: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(user_id.to_string())];

        if let Some(pid) = parent_id {
            if !pid.is_empty() {
                sql.push_str(&format!(" AND (i.library_id = ?{} OR i.parent_id = ?{})", bind_vals.len() + 1, bind_vals.len() + 1));
                bind_vals.push(Box::new(pid.to_string()));
            }
        }

        if !include_types.is_empty() {
            let placeholders: Vec<String> = include_types
                .iter()
                .map(|t| {
                    bind_vals.push(Box::new(t.clone()));
                    format!("?{}", bind_vals.len())
                })
                .collect();
            sql.push_str(&format!(" AND i.item_type IN ({})", placeholders.join(",")));
        }

        if let Some(q) = search_term {
            let q = q.trim();
            if !q.is_empty() {
                let pattern = format!("%{}%", q.to_ascii_lowercase());
                let idx = bind_vals.len() + 1;
                sql.push_str(&format!(" AND (i.sort_name LIKE ?{idx} OR lower(i.series_name) LIKE ?{idx})"));
                bind_vals.push(Box::new(pattern));
            }
        }

        if sort_by_name {
            sql.push_str(" ORDER BY i.sort_name ASC");
        } else {
            sql.push_str(" ORDER BY i.created_at DESC, i.sort_name ASC");
        }

        bind_vals.push(Box::new(limit));
        sql.push_str(&format!(" LIMIT ?{}", bind_vals.len()));

        let refs: Vec<&dyn rusqlite::ToSql> = bind_vals.iter().map(|b| b.as_ref()).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), Self::map_item_row)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn get_seasons(&self, user_id: &str, series_id: &str) -> Result<Vec<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "{} WHERE i.series_id = ?2 AND i.item_type = 'Season' ORDER BY COALESCE(i.season_number, 0) ASC",
            Self::ITEM_SELECT
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![user_id, series_id], Self::map_item_row)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn get_episodes(
        &self,
        user_id: &str,
        series_id: &str,
        season_id: Option<&str>,
    ) -> Result<Vec<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        if let Some(sid) = season_id {
            if !sid.is_empty() {
                let sql = format!(
                    "{} WHERE i.series_id = ?2 AND i.season_id = ?3 AND i.item_type = 'Episode'
                     ORDER BY COALESCE(i.season_number, 0) ASC, COALESCE(i.episode_number, 0) ASC, i.sort_name ASC",
                    Self::ITEM_SELECT
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![user_id, series_id, sid], Self::map_item_row)?;
                return Ok(rows.filter_map(Result::ok).collect());
            }
        }
        let sql = format!(
            "{} WHERE i.series_id = ?2 AND i.item_type = 'Episode'
             ORDER BY COALESCE(i.season_number, 0) ASC, COALESCE(i.episode_number, 0) ASC, i.sort_name ASC",
            Self::ITEM_SELECT
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![user_id, series_id], Self::map_item_row)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn get_media_segments(&self, item_id: &str) -> Result<Vec<MediaSegmentRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT segment_type, start_ms, end_ms FROM media_segments WHERE item_id = ?1 ORDER BY start_ms ASC",
        )?;
        let rows = stmt.query_map(params![item_id], |r| {
            Ok(MediaSegmentRow {
                segment_type: r.get(0)?,
                start_ms: r.get(1)?,
                end_ms: r.get(2)?,
            })
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn upsert_progress(&self, user_id: &str, item_id: &str, position_ms: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let duration_ms: i64 = conn
            .query_row("SELECT duration_ms FROM items WHERE id = ?1", params![item_id], |r| r.get(0))
            .optional()?
            .unwrap_or(0);
        let is_played = duration_ms > 0 && (position_ms as f64 / duration_ms as f64) >= 0.90;
        let saved_pos = if is_played { 0 } else { position_ms.max(0) };
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO user_progress (user_id, item_id, position_ms, is_played, last_played_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(user_id, item_id) DO UPDATE SET
                position_ms = excluded.position_ms,
                is_played = CASE WHEN excluded.is_played = 1 THEN 1 ELSE user_progress.is_played END,
                last_played_at = excluded.last_played_at",
            params![user_id, item_id, saved_pos, is_played as i64, now],
        )?;
        Ok(())
    }

    pub fn set_played(&self, user_id: &str, item_id: &str, played: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO user_progress (user_id, item_id, position_ms, is_played, last_played_at)
             VALUES (?1, ?2, 0, ?3, ?4)
             ON CONFLICT(user_id, item_id) DO UPDATE SET
                is_played = excluded.is_played,
                position_ms = CASE WHEN excluded.is_played = 1 THEN 0 ELSE user_progress.position_ms END,
                last_played_at = excluded.last_played_at",
            params![user_id, item_id, played as i64, now],
        )?;
        Ok(())
    }

    pub fn set_favorite(&self, user_id: &str, item_id: &str, favorite: bool) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO user_progress (user_id, item_id, position_ms, is_played, is_favorite, last_played_at)
             VALUES (?1, ?2, 0, 0, ?3, ?4)
             ON CONFLICT(user_id, item_id) DO UPDATE SET
                is_favorite = excluded.is_favorite",
            params![user_id, item_id, favorite as i64, now],
        )?;
        Ok(())
    }

    /// Mengembalikan daftar episode berikutnya (Next Up) untuk tiap Series yang pernah ditonton user.
    pub fn get_next_up_items(&self, user_id: &str, limit: i64) -> Result<Vec<ItemRow>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT i.series_id, MAX(p.last_played_at) AS latest
             FROM user_progress p
             JOIN items i ON i.id = p.item_id
             WHERE p.user_id = ?1 AND i.item_type = 'Episode' AND i.series_id IS NOT NULL
             GROUP BY i.series_id
             ORDER BY latest DESC
             LIMIT ?2",
        )?;
        let series_ids: Vec<String> = stmt
            .query_map(params![user_id, limit], |r| r.get(0))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        let mut out = Vec::new();
        let sql = format!(
            "{} WHERE i.series_id = ?2 AND i.item_type = 'Episode' AND COALESCE(p.is_played, 0) = 0
             ORDER BY COALESCE(i.season_number, 0) ASC, COALESCE(i.episode_number, 0) ASC, i.sort_name ASC
             LIMIT 1",
            Self::ITEM_SELECT
        );
        for sid in series_ids {
            if let Ok(Some(ep)) = conn.query_row(&sql, params![user_id, sid], Self::map_item_row).optional() {
                out.push(ep);
            }
        }
        Ok(out)
    }

    pub fn stats(&self) -> Result<ServerStats> {
        let conn = self.conn.lock().unwrap();
        let count_type = |t: &str| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM items WHERE item_type = ?1", params![t], |r| r.get(0))
                .unwrap_or(0)
        };
        Ok(ServerStats {
            libraries: conn.query_row("SELECT COUNT(*) FROM libraries", [], |r| r.get(0)).unwrap_or(0),
            series: count_type("Series"),
            movies: count_type("Movie"),
            episodes: count_type("Episode"),
            videos: count_type("Video"),
            users: conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0),
        })
    }

    pub fn list_users(&self) -> Result<Vec<(String, String, bool)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id, username, is_admin FROM users ORDER BY created_at ASC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn create_user(&self, username: &str, password: &str, is_admin: bool) -> Result<()> {
        let id = Uuid::new_v4().simple().to_string();
        let hash = auth::hash_password(password)?;
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO users (id, username, password_hash, is_admin, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, username.trim(), hash, is_admin as i64, now],
        )?;
        Ok(())
    }

    /// Menghapus item dari DB yang berkas fisiknya sudah dihapus dari disk,
    /// lalu membersihkan Season/Series yang menjadi kosong.
    pub fn prune_missing_files(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id, file_path FROM items WHERE file_path IS NOT NULL")?;
        let candidates: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        let mut removed = 0usize;
        for (id, fp) in candidates {
            if !Path::new(&fp).is_file() {
                conn.execute("DELETE FROM items WHERE id = ?1", params![id])?;
                removed += 1;
            }
        }

        if removed > 0 {
            let _ = conn.execute(
                "DELETE FROM items WHERE item_type = 'Season'
                 AND id NOT IN (SELECT DISTINCT season_id FROM items WHERE season_id IS NOT NULL)",
                [],
            );
            let _ = conn.execute(
                "DELETE FROM items WHERE item_type = 'Series'
                 AND id NOT IN (SELECT DISTINCT series_id FROM items WHERE series_id IS NOT NULL)",
                [],
            );
        }

        Ok(removed)
    }

    /// Menandai ulang Series/Movie yang belum punya poster atau sinopsis agar ditarik ulang dari AniList/TMDB.
    pub fn reset_missing_metadata_flags(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "UPDATE items SET metadata_fetched = 0
             WHERE item_type IN ('Series', 'Movie')
               AND (overview = '' OR primary_image_path = '')",
            [],
        )?;
        Ok(changed)
    }

    pub fn list_unfetched_metadata_items(&self) -> Result<Vec<(String, String, Option<i32>, String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT i.id, i.name, i.production_year, l.collection_type, i.item_type
             FROM items i
             JOIN libraries l ON l.id = i.library_id
             WHERE i.metadata_fetched = 0 AND i.item_type IN ('Series', 'Movie')",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}
