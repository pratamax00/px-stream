use anyhow::Result;
use reqwest::Client;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::MetadataConfig;

#[derive(Debug, Clone, Default)]
pub struct FetchedMetadata {
    pub overview: Option<String>,
    pub year: Option<i32>,
    pub rating: Option<f64>,
    pub primary_image_path: Option<String>,
    pub backdrop_image_path: Option<String>,
    pub genres: Vec<String>,
    pub studios: Vec<String>,
}

pub struct MetadataFetcher {
    client: Client,
    cfg: MetadataConfig,
    image_cache_dir: PathBuf,
}

impl MetadataFetcher {
    pub fn new(cfg: MetadataConfig, image_cache_dir: PathBuf) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("PX-Stream/0.1.0")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            cfg,
            image_cache_dir,
        }
    }

    pub async fn fetch_for_item(
        &self,
        item_id: &str,
        title: &str,
        year: Option<i32>,
        collection_type: &str,
        item_type: &str,
    ) -> Option<FetchedMetadata> {
        let is_anime = collection_type.eq_ignore_ascii_case("anime");

        if is_anime && self.cfg.anilist_enabled {
            if let Ok(Some(meta)) = self.fetch_anilist(item_id, title).await {
                return Some(meta);
            }
        }

        if !self.cfg.tmdb_api_key.trim().is_empty() {
            let is_movie = item_type.eq_ignore_ascii_case("Movie")
                || collection_type.eq_ignore_ascii_case("movies");
            if let Ok(Some(meta)) = self.fetch_tmdb(item_id, title, year, is_movie).await {
                return Some(meta);
            }
        }

        // Fallback: jika bukan anime tetapi anilist aktif dan item_type Series tanpa TMDB key, lewati
        None
    }

    async fn fetch_anilist(&self, item_id: &str, title: &str) -> Result<Option<FetchedMetadata>> {
        let query = r#"
            query ($search: String) {
                Media(search: $search, type: ANIME) {
                    description(asHtml: false)
                    seasonYear
                    averageScore
                    genres
                    studios(isMain: true) { nodes { name } }
                    coverImage { extraLarge large }
                    bannerImage
                }
            }
        "#;

        let resp = self
            .client
            .post("https://graphql.anilist.co")
            .json(&json!({
                "query": query,
                "variables": { "search": title }
            }))
            .send()
            .await?;

        if !resp.status().is_success() {
            return Ok(None);
        }

        let body: Value = resp.json().await?;
        let Some(media) = body.pointer("/data/Media") else {
            return Ok(None);
        };
        if media.is_null() {
            return Ok(None);
        }

        let overview = media
            .get("description")
            .and_then(|v| v.as_str())
            .map(strip_html_tags);
        let year = media
            .get("seasonYear")
            .and_then(|v| v.as_i64())
            .map(|y| y as i32);
        let rating = media
            .get("averageScore")
            .and_then(|v| v.as_f64())
            .map(|s| (s / 10.0 * 10.0).round() / 10.0);

        let cover_url = media
            .pointer("/coverImage/extraLarge")
            .or_else(|| media.pointer("/coverImage/large"))
            .and_then(|v| v.as_str());
        let banner_url = media.get("bannerImage").and_then(|v| v.as_str());

        let primary_image_path = match cover_url {
            Some(url) => self.download_image(url, &format!("{item_id}_primary")).await,
            None => None,
        };
        let backdrop_image_path = match banner_url {
            Some(url) => self.download_image(url, &format!("{item_id}_backdrop")).await,
            None => None,
        };

        let genres: Vec<String> = media
            .get("genres")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let studios: Vec<String> = media
            .pointer("/studios/nodes")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        // Sopan terhadap rate-limit AniList
        tokio::time::sleep(Duration::from_millis(350)).await;

        Ok(Some(FetchedMetadata {
            overview,
            year,
            rating,
            primary_image_path,
            backdrop_image_path,
            genres,
            studios,
        }))
    }

    async fn fetch_tmdb(
        &self,
        item_id: &str,
        title: &str,
        year: Option<i32>,
        is_movie: bool,
    ) -> Result<Option<FetchedMetadata>> {
        let kind = if is_movie { "movie" } else { "tv" };
        let key = self.cfg.tmdb_api_key.trim();
        let lang = if self.cfg.tmdb_language.trim().is_empty() {
            "id-ID"
        } else {
            self.cfg.tmdb_language.trim()
        };

        let mut url = format!(
            "https://api.themoviedb.org/3/search/{kind}?api_key={}&query={}&language={}",
            urlencoding::encode(key),
            urlencoding::encode(title),
            urlencoding::encode(lang),
        );
        if let Some(y) = year {
            let param = if is_movie { "year" } else { "first_air_date_year" };
            url.push_str(&format!("&{param}={y}"));
        }

        let resp = self.client.get(&url).send().await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let body: Value = resp.json().await?;
        let Some(first) = body.pointer("/results/0") else {
            return Ok(None);
        };
        if first.is_null() {
            return Ok(None);
        }

        let mut overview = first
            .get("overview")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // Fallback ke en-US jika sinopsis Bahasa Indonesia kosong
        if overview.is_none() && !lang.eq_ignore_ascii_case("en-US") {
            let en_url = format!(
                "https://api.themoviedb.org/3/search/{kind}?api_key={}&query={}&language=en-US",
                urlencoding::encode(key),
                urlencoding::encode(title),
            );
            if let Ok(r2) = self.client.get(&en_url).send().await {
                if let Ok(b2) = r2.json::<Value>().await {
                    overview = b2
                        .pointer("/results/0/overview")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
            }
        }

        let date_key = if is_movie { "release_date" } else { "first_air_date" };
        let parsed_year = first
            .get(date_key)
            .and_then(|v| v.as_str())
            .and_then(|d| d.get(0..4))
            .and_then(|y| y.parse::<i32>().ok());
        let rating = first
            .get("vote_average")
            .and_then(|v| v.as_f64())
            .filter(|r| *r > 0.0)
            .map(|r| (r * 10.0).round() / 10.0);

        let primary_image_path = match first.get("poster_path").and_then(|v| v.as_str()) {
            Some(p) => {
                let img_url = format!("https://image.tmdb.org/t/p/w500{p}");
                self.download_image(&img_url, &format!("{item_id}_primary")).await
            }
            None => None,
        };
        let backdrop_image_path = match first.get("backdrop_path").and_then(|v| v.as_str()) {
            Some(p) => {
                let img_url = format!("https://image.tmdb.org/t/p/w1280{p}");
                self.download_image(&img_url, &format!("{item_id}_backdrop")).await
            }
            None => None,
        };

        tokio::time::sleep(Duration::from_millis(200)).await;

        Ok(Some(FetchedMetadata {
            overview,
            year: parsed_year,
            rating,
            primary_image_path,
            backdrop_image_path,
            genres: Vec::new(),
            studios: Vec::new(),
        }))
    }

    async fn download_image(&self, url: &str, base_name: &str) -> Option<String> {
        let resp = self.client.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let ext = if url.to_ascii_lowercase().ends_with(".png") {
            "png"
        } else if url.to_ascii_lowercase().ends_with(".webp") {
            "webp"
        } else {
            "jpg"
        };
        let bytes = resp.bytes().await.ok()?;
        if bytes.is_empty() {
            return None;
        }
        let target = self.image_cache_dir.join(format!("{base_name}.{ext}"));
        tokio::fs::write(&target, &bytes).await.ok()?;
        Some(target.to_string_lossy().to_string())
    }
}

/// Cari poster & backdrop lokal di dalam folder media (poster.jpg, folder.jpg, backdrop.jpg, fanart.jpg).
pub fn find_local_images(dir: &Path) -> (String, String) {
    let primary_candidates = [
        "poster.jpg", "poster.jpeg", "poster.png", "poster.webp",
        "folder.jpg", "folder.png", "cover.jpg", "cover.png",
    ];
    let backdrop_candidates = [
        "backdrop.jpg", "backdrop.jpeg", "backdrop.png", "backdrop.webp",
        "fanart.jpg", "fanart.png", "banner.jpg", "banner.png",
    ];

    let primary = primary_candidates
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let backdrop = backdrop_candidates
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    (primary, backdrop)
}

/// Membaca metadata lokal dari berkas `.nfo` (format Kodi/Jellyfin: tvshow.nfo / movie.nfo / <stem>.nfo).
pub fn parse_local_nfo(dir: &Path, stem_opt: Option<&str>) -> Option<FetchedMetadata> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(stem) = stem_opt {
        candidates.push(dir.join(format!("{stem}.nfo")));
    }
    candidates.push(dir.join("tvshow.nfo"));
    candidates.push(dir.join("movie.nfo"));

    let path = candidates.into_iter().find(|p| p.is_file())?;
    let raw = std::fs::read_to_string(path).ok()?;

    let overview = extract_xml_tag(&raw, "plot")
        .or_else(|| extract_xml_tag(&raw, "outline"))
        .map(|s| strip_html_tags(&s))
        .filter(|s| !s.is_empty());
    let year = extract_xml_tag(&raw, "year").and_then(|y| y.trim().parse::<i32>().ok());
    let rating = extract_xml_tag(&raw, "rating").and_then(|r| r.trim().parse::<f64>().ok());
    let genres = extract_all_xml_tags(&raw, "genre");
    let studios = extract_all_xml_tags(&raw, "studio");

    if overview.is_none() && year.is_none() && genres.is_empty() && studios.is_empty() {
        return None;
    }

    Some(FetchedMetadata {
        overview,
        year,
        rating,
        primary_image_path: None,
        backdrop_image_path: None,
        genres,
        studios,
    })
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

fn extract_all_xml_tags(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find(&open) {
        let after_open = &rest[s + open.len()..];
        if let Some(e) = after_open.find(&close) {
            let val = after_open[..e].trim();
            if !val.is_empty() {
                out.push(val.to_string());
            }
            rest = &after_open[e + close.len()..];
        } else {
            break;
        }
    }
    out
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut inside_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            _ if !inside_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_string()
}
