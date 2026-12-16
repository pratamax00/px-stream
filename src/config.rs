use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppConfig {
    #[serde(default = "default_server_name")]
    pub server_name: String,
    #[serde(default = "default_bind_addr")]
    pub bind_addr: String,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_true")]
    pub lan_discovery: bool,
    #[serde(default)]
    pub advertise_url: String,
    #[serde(default)]
    pub metadata: MetadataConfig,
    #[serde(default)]
    pub libraries: Vec<LibraryConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MetadataConfig {
    #[serde(default = "default_true")]
    pub anilist_enabled: bool,
    #[serde(default)]
    pub tmdb_api_key: String,
    #[serde(default = "default_tmdb_lang")]
    pub tmdb_language: String,
    #[serde(default = "default_true")]
    pub use_ffprobe: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LibraryConfig {
    pub name: String,
    /// "anime" | "tvshows" | "movies" | "homevideos"
    pub collection_type: String,
    pub path: PathBuf,
}

fn default_server_name() -> String {
    "PX-Stream".to_string()
}

fn default_bind_addr() -> String {
    "0.0.0.0:7805".to_string()
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("./data")
}

fn default_tmdb_lang() -> String {
    "id-ID".to_string()
}

fn default_true() -> bool {
    true
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            anilist_enabled: true,
            tmdb_api_key: String::new(),
            tmdb_language: default_tmdb_lang(),
            use_ffprobe: true,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_name: default_server_name(),
            bind_addr: default_bind_addr(),
            data_dir: default_data_dir(),
            lan_discovery: true,
            advertise_url: String::new(),
            metadata: MetadataConfig::default(),
            libraries: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        let cfg_path = std::env::var("PX_STREAM_CONFIG")
            .unwrap_or_else(|_| "px-stream.toml".to_string());
        let path = Path::new(&cfg_path);

        let mut cfg = if path.exists() {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("Gagal membaca config {}", path.display()))?;
            toml::from_str::<AppConfig>(&raw)
                .with_context(|| format!("Format TOML tidak valid di {}", path.display()))?
        } else {
            tracing::warn!(
                "Berkas {} tidak ditemukan; menggunakan konfigurasi bawaan (0 library). Salin px-stream.example.toml menjadi px-stream.toml.",
                path.display()
            );
            AppConfig::default()
        };

        if let Ok(env_key) = std::env::var("TMDB_API_KEY") {
            if !env_key.trim().is_empty() {
                cfg.metadata.tmdb_api_key = env_key.trim().to_string();
            }
        }
        if let Ok(env_bind) = std::env::var("PX_STREAM_BIND") {
            if !env_bind.trim().is_empty() {
                cfg.bind_addr = env_bind.trim().to_string();
            }
        }

        std::fs::create_dir_all(&cfg.data_dir)?;
        std::fs::create_dir_all(cfg.data_dir.join("cache").join("images"))?;

        Ok(cfg)
    }

    pub fn image_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("images")
    }
}
