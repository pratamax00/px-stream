use anyhow::Result;
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

use crate::config::AppConfig;
use crate::db::{Database, MediaSegmentRow, MediaStreamInfo};
use crate::metadata::{find_local_images, parse_local_nfo, MetadataFetcher};

const VIDEO_EXTENSIONS: &[&str] = &["mkv", "mp4", "m4v", "webm", "avi", "mov", "ts", "m2ts", "flv"];
const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt"];

#[derive(Debug, Default)]
pub struct ProbeResult {
    pub duration_ms: i64,
    pub streams: Vec<MediaStreamInfo>,
    pub segments: Vec<MediaSegmentRow>,
}

#[derive(Debug, Clone)]
pub struct ScanSummary {
    pub scanned_files: usize,
    pub skipped_unchanged: usize,
    pub metadata_updated: usize,
}

pub async fn run_full_scan(
    db: Database,
    cfg: AppConfig,
    scanning_flag: Arc<AtomicBool>,
) -> Result<ScanSummary> {
    if scanning_flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        tracing::info!("Scan sudah berjalan, melewati trigger duplikat.");
        return Ok(ScanSummary {
            scanned_files: 0,
            skipped_unchanged: 0,
            metadata_updated: 0,
        });
    }

    let result = run_full_scan_inner(db, cfg).await;
    scanning_flag.store(false, Ordering::SeqCst);
    result
}

async fn run_full_scan_inner(db: Database, cfg: AppConfig) -> Result<ScanSummary> {
    let libs = db.sync_libraries_from_config(&cfg.libraries)?;
    let fetcher = MetadataFetcher::new(cfg.metadata.clone(), cfg.image_cache_dir());

    let mut summary = ScanSummary {
        scanned_files: 0,
        skipped_unchanged: 0,
        metadata_updated: 0,
    };

    let mut pending_metadata: Vec<(String, String, Option<i32>, String, String)> = Vec::new();
    let mut ffprobe_available = cfg.metadata.use_ffprobe;

    for lib in libs {
        let root = Path::new(&lib.root_path);
        if !root.exists() {
            tracing::warn!("Folder library '{}' tidak ditemukan: {}", lib.name, root.display());
            continue;
        }

        let col_type = lib.collection_type.to_ascii_lowercase();
        let is_episodic = col_type == "anime" || col_type == "tvshows";

        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext_lower = ext.to_ascii_lowercase();
            if !VIDEO_EXTENSIONS.contains(&ext_lower.as_str()) {
                continue;
            }

            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let file_size = meta.len() as i64;
            let file_mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let file_path_str = path.to_string_lossy().to_string();

            if let Ok(Some(_)) = db.check_file_unchanged(&file_path_str, file_size, file_mtime) {
                summary.skipped_unchanged += 1;
                continue;
            }

            let mut probe = if ffprobe_available {
                match probe_file(path) {
                    Ok(p) => p,
                    Err(ProbeError::NotFound) => {
                        tracing::warn!("ffprobe tidak ditemukan di PATH; scan lanjut tanpa info codec/durasi.");
                        ffprobe_available = false;
                        ProbeResult::default()
                    }
                    Err(ProbeError::Failed) => ProbeResult::default(),
                }
            } else {
                ProbeResult::default()
            };

            // Deteksi subtitle eksternal (.srt/.ass/.ssa/.vtt) di folder yang sama
            let next_idx = probe
                .streams
                .iter()
                .map(|s| s.index)
                .max()
                .map(|m| m + 1)
                .unwrap_or(0);
            let ext_subs = find_external_subtitles(path, next_idx);
            probe.streams.extend(ext_subs);

            let streams_json = serde_json::to_string(&probe.streams).unwrap_or_else(|_| "[]".to_string());
            let parent_dir = path.parent().unwrap_or(root);
            let (local_primary, local_backdrop) = find_local_images(parent_dir);

            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Video");

            if is_episodic {
                let rel = path.strip_prefix(root).unwrap_or(path);
                let components: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().to_string())
                    .collect();

                let (series_raw, folder_season) = if components.len() >= 3 {
                    let s_name = components[0].clone();
                    let season_num = parse_season_folder(&components[1]);
                    (s_name, season_num)
                } else if components.len() == 2 {
                    (components[0].clone(), None)
                } else {
                    (clean_release_title(stem), None)
                };

                let (series_name, series_year) = extract_title_and_year(&series_raw);
                let series_dir = if components.len() >= 2 {
                    root.join(&components[0])
                } else {
                    root.to_path_buf()
                };
                let (series_primary, series_backdrop) = find_local_images(&series_dir);

                let (series_id, already_fetched) = db.find_or_create_series(
                    &lib.id,
                    &series_name,
                    series_year,
                    &series_primary,
                    &series_backdrop,
                )?;
                if !already_fetched {
                    if let Some(nfo) = parse_local_nfo(&series_dir, None) {
                        let g_json = serde_json::to_string(&nfo.genres).unwrap_or_else(|_| "[]".to_string());
                        let s_json = serde_json::to_string(&nfo.studios).unwrap_or_else(|_| "[]".to_string());
                        let _ = db.update_item_metadata(
                            &series_id,
                            nfo.overview.as_deref(),
                            nfo.year,
                            nfo.rating,
                            None,
                            None,
                            Some(&g_json),
                            Some(&s_json),
                        );
                    } else {
                        pending_metadata.push((
                            series_id.clone(),
                            series_name.clone(),
                            series_year,
                            col_type.clone(),
                            "Series".to_string(),
                        ));
                    }
                }

                let (parsed_season, parsed_ep, ep_title) = parse_episode_info(stem);
                let season_num = parsed_season.or(folder_season).unwrap_or(1);
                let season_id = db.find_or_create_season(&lib.id, &series_id, &series_name, season_num)?;

                let display_ep_name = if ep_title.is_empty() {
                    match parsed_ep {
                        Some(ep) => format!("Episode {ep}"),
                        None => clean_release_title(stem),
                    }
                } else {
                    ep_title
                };

                let item_id = db.upsert_media_item(
                    &lib.id,
                    &season_id,
                    Some(&series_id),
                    &series_name,
                    Some(&season_id),
                    "Episode",
                    &display_ep_name,
                    series_year,
                    Some(season_num),
                    parsed_ep,
                    &file_path_str,
                    file_size,
                    file_mtime,
                    &ext_lower,
                    probe.duration_ms,
                    &streams_json,
                    &local_primary,
                    &local_backdrop,
                )?;

                if !probe.segments.is_empty() {
                    let _ = db.replace_media_segments(&item_id, &probe.segments);
                }
            } else {
                let item_type = if col_type == "movies" { "Movie" } else { "Video" };
                let cleaned = clean_release_title(stem);
                let (title, year) = extract_title_and_year(&cleaned);

                let item_id = db.upsert_media_item(
                    &lib.id,
                    &lib.id,
                    None,
                    "",
                    None,
                    item_type,
                    &title,
                    year,
                    None,
                    None,
                    &file_path_str,
                    file_size,
                    file_mtime,
                    &ext_lower,
                    probe.duration_ms,
                    &streams_json,
                    &local_primary,
                    &local_backdrop,
                )?;

                if !probe.segments.is_empty() {
                    let _ = db.replace_media_segments(&item_id, &probe.segments);
                }

                if item_type == "Movie" {
                    if let Some(nfo) = parse_local_nfo(parent_dir, Some(stem)) {
                        let g_json = serde_json::to_string(&nfo.genres).unwrap_or_else(|_| "[]".to_string());
                        let s_json = serde_json::to_string(&nfo.studios).unwrap_or_else(|_| "[]".to_string());
                        let _ = db.update_item_metadata(
                            &item_id,
                            nfo.overview.as_deref(),
                            nfo.year,
                            nfo.rating,
                            None,
                            None,
                            Some(&g_json),
                            Some(&s_json),
                        );
                    } else {
                        pending_metadata.push((
                            item_id,
                            title,
                            year,
                            col_type.clone(),
                            "Movie".to_string(),
                        ));
                    }
                }
            }

            summary.scanned_files += 1;
        }
    }

    // Bersihkan item yang file fisiknya sudah dihapus dari disk
    let pruned = db.prune_missing_files().unwrap_or(0);
    if pruned > 0 {
        tracing::info!("Membersihkan {pruned} item yang berkasnya sudah tidak ada di disk.");
    }

    // Gabungkan juga item Series/Movie yang metadata_fetched = 0 (mis. hasil Refresh Metadata)
    if let Ok(extra) = db.list_unfetched_metadata_items() {
        pending_metadata.extend(extra);
    }

    // Deduplikasi antrean metadata per item_id
    pending_metadata.sort_by(|a, b| a.0.cmp(&b.0));
    pending_metadata.dedup_by(|a, b| a.0 == b.0);

    for (item_id, title, year, col_type, item_type) in pending_metadata {
        if let Some(meta) = fetcher
            .fetch_for_item(&item_id, &title, year, &col_type, &item_type)
            .await
        {
            let g_json = serde_json::to_string(&meta.genres).unwrap_or_else(|_| "[]".to_string());
            let s_json = serde_json::to_string(&meta.studios).unwrap_or_else(|_| "[]".to_string());
            let _ = db.update_item_metadata(
                &item_id,
                meta.overview.as_deref(),
                meta.year,
                meta.rating,
                meta.primary_image_path.as_deref(),
                meta.backdrop_image_path.as_deref(),
                Some(&g_json),
                Some(&s_json),
            );
            summary.metadata_updated += 1;
        } else {
            let _ = db.mark_metadata_fetched(&item_id);
        }
    }

    tracing::info!(
        "Scan selesai: {} file baru/berubah, {} dilewati, {} metadata diperbarui.",
        summary.scanned_files,
        summary.skipped_unchanged,
        summary.metadata_updated
    );

    Ok(summary)
}

enum ProbeError {
    NotFound,
    Failed,
}

fn probe_file(path: &Path) -> std::result::Result<ProbeResult, ProbeError> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
        ])
        .arg(path)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ProbeError::NotFound
            } else {
                ProbeError::Failed
            }
        })?;

    if !output.status.success() {
        return Err(ProbeError::Failed);
    }

    let json: Value = serde_json::from_slice(&output.stdout).map_err(|_| ProbeError::Failed)?;
    let duration_ms = json
        .pointer("/format/duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .map(|sec| (sec * 1000.0) as i64)
        .unwrap_or(0);

    let mut streams = Vec::new();
    if let Some(arr) = json.get("streams").and_then(|v| v.as_array()) {
        for s in arr {
            let codec_type = s.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            let stream_type = match codec_type {
                "video" => "Video",
                "audio" => "Audio",
                "subtitle" => "Subtitle",
                _ => continue,
            };
            let index = s.get("index").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let codec = s
                .get("codec_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let lang = s
                .pointer("/tags/language")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let title = s
                .pointer("/tags/title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_default = s
                .pointer("/disposition/default")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                == 1;
            let width = s.get("width").and_then(|v| v.as_i64()).map(|v| v as i32);
            let height = s.get("height").and_then(|v| v.as_i64()).map(|v| v as i32);
            let display_title = if !title.is_empty() {
                title
            } else if !lang.is_empty() {
                format!("{} ({})", lang.to_uppercase(), codec.to_uppercase())
            } else {
                codec.to_uppercase()
            };

            streams.push(MediaStreamInfo {
                index,
                stream_type: stream_type.to_string(),
                codec,
                language: lang,
                display_title,
                is_default,
                width,
                height,
                is_external: false,
                external_path: None,
            });
        }
    }

    let mut segments = Vec::new();
    if let Some(chapters) = json.get("chapters").and_then(|v| v.as_array()) {
        for ch in chapters {
            let title = ch
                .pointer("/tags/title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let seg_type = if title == "op"
                || title.contains("opening")
                || title.contains("intro")
            {
                Some("Intro")
            } else if title == "ed" || title.contains("ending") || title.contains("outro") {
                Some("Outro")
            } else if title.contains("recap") {
                Some("Recap")
            } else {
                None
            };
            if let Some(st) = seg_type {
                let start_ms = ch
                    .get("start_time")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|s| (s * 1000.0) as i64)
                    .unwrap_or(0);
                let end_ms = ch
                    .get("end_time")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|s| (s * 1000.0) as i64)
                    .unwrap_or(0);
                if end_ms > start_ms {
                    segments.push(MediaSegmentRow {
                        segment_type: st.to_string(),
                        start_ms,
                        end_ms,
                    });
                }
            }
        }
    }

    Ok(ProbeResult {
        duration_ms,
        streams,
        segments,
    })
}

fn parse_season_folder(folder_name: &str) -> Option<i32> {
    let lower = folder_name.to_ascii_lowercase();
    if lower.contains("special") || lower.contains("ova") {
        return Some(0);
    }
    let re = Regex::new(r"(?i)(?:season|s)\s*0*(\d{1,2})").ok()?;
    re.captures(folder_name)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i32>().ok())
}

fn parse_episode_info(stem: &str) -> (Option<i32>, Option<i32>, String) {
    // 1. Pola S01E02
    if let Ok(re) = Regex::new(r"(?i)S(\d{1,2})E(\d{1,3})") {
        if let Some(c) = re.captures(stem) {
            let s = c.get(1).and_then(|m| m.as_str().parse::<i32>().ok());
            let e = c.get(2).and_then(|m| m.as_str().parse::<i32>().ok());
            return (s, e, String::new());
        }
    }
    // 2. Pola Anime: " - 01" atau "Episode 01" atau "EP 01"
    if let Ok(re) = Regex::new(r"(?i)(?:-\s*|\bep(?:isode)?\.?\s*)(\d{1,3})(?:v\d)?\b") {
        if let Some(c) = re.captures(stem) {
            let e = c.get(1).and_then(|m| m.as_str().parse::<i32>().ok());
            return (None, e, String::new());
        }
    }
    (None, None, String::new())
}

fn clean_release_title(raw: &str) -> String {
    let mut s = raw.replace(['.', '_'], " ");
    // Hapus tag dalam kurung siku [SubsPlease], [1080p], [CRC]
    if let Ok(re) = Regex::new(r"\[[^\]]*\]") {
        s = re.replace_all(&s, " ").to_string();
    }
    // Hapus tag kualitas umum (1080p, 720p, x264, x265, HEVC, BluRay, WEB-DL)
    if let Ok(re) = Regex::new(r"(?i)\b(2160p|1080p|720p|480p|x264|x265|hevc|av1|10bit|bluray|bdrip|web-dl|webrip|aac|flac|dual audio)\b") {
        s = re.replace_all(&s, " ").to_string();
    }
    // Potong setelah " - 01" jika ada
    if let Ok(re) = Regex::new(r"\s*-\s*\d{1,3}(?:v\d)?\b.*$") {
        s = re.replace(&s, "").to_string();
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_title_and_year(raw: &str) -> (String, Option<i32>) {
    if let Ok(re) = Regex::new(r"\((\d{4})\)") {
        if let Some(c) = re.captures(raw) {
            let year = c.get(1).and_then(|m| m.as_str().parse::<i32>().ok());
            let title = re.replace(raw, "").trim().to_string();
            if !title.is_empty() {
                return (title, year);
            }
        }
    }
    (raw.trim().to_string(), None)
}

/// Memindai file subtitle eksternal (.srt/.ass/.ssa/.vtt) yang memiliki awalan nama sama dengan berkas video.
fn find_external_subtitles(video_path: &Path, start_index: i32) -> Vec<MediaStreamInfo> {
    let mut out = Vec::new();
    let Some(dir) = video_path.parent() else {
        return out;
    };
    let Some(video_stem) = video_path.file_stem().and_then(|s| s.to_str()) else {
        return out;
    };
    let stem_lower = video_stem.to_ascii_lowercase();

    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut idx = start_index;
    for entry in read_dir.filter_map(Result::ok) {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_ascii_lowercase();
        if !SUBTITLE_EXTENSIONS.contains(&ext_lower.as_str()) {
            continue;
        }
        let Some(sub_stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let sub_lower = sub_stem.to_ascii_lowercase();
        if !sub_lower.starts_with(&stem_lower) {
            continue;
        }
        let suffix = sub_stem[video_stem.len()..].trim_start_matches(['.', '_', '-', ' ']);
        let lang = if suffix.is_empty() {
            "und".to_string()
        } else {
            suffix.split(['.', '_', '-', ' ']).next().unwrap_or("und").to_string()
        };
        let display_title = format!(
            "{} ({} External)",
            lang.to_uppercase(),
            ext_lower.to_uppercase()
        );
        out.push(MediaStreamInfo {
            index: idx,
            stream_type: "Subtitle".to_string(),
            codec: ext_lower,
            language: lang,
            display_title,
            is_default: false,
            width: None,
            height: None,
            is_external: true,
            external_path: Some(p.to_string_lossy().to_string()),
        });
        idx += 1;
    }
    out
}
