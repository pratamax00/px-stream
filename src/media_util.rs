use std::path::{Path, PathBuf};
use std::process::Command;

/// Membulatkan lebar gambar ke bucket standar agar cache disk tetap ringkas.
pub fn normalize_width_bucket(requested: u32) -> u32 {
    if requested <= 280 {
        240
    } else if requested <= 520 {
        420
    } else if requested <= 900 {
        780
    } else {
        1280
    }
}

/// Menghasilkan versi gambar yang sudah di-resize dan menyimpannya ke cache disk sekali saja.
pub fn get_or_create_resized_image(
    source_path: &Path,
    cache_root: &Path,
    item_id: &str,
    kind: &str,
    max_width: u32,
) -> PathBuf {
    let bucket = normalize_width_bucket(max_width);
    let resized_dir = cache_root.join("resized");
    let _ = std::fs::create_dir_all(&resized_dir);
    let target = resized_dir.join(format!("{item_id}_{kind}_w{bucket}.jpg"));
    if target.is_file() {
        return target;
    }

    let ok = (|| -> Option<()> {
        let img = image::open(source_path).ok()?;
        if img.width() <= bucket {
            return None;
        }
        let thumb = img.thumbnail(bucket, bucket * 2);
        let mut out_file = std::fs::File::create(&target).ok()?;
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out_file, 82);
        encoder.encode_image(&thumb).ok()?;
        Some(())
    })();

    if ok.is_some() && target.is_file() {
        target
    } else {
        source_path.to_path_buf()
    }
}

/// Mengekstrak 1 frame thumbnail dari video Episode/HomeVideo menggunakan `ffmpeg` (cached di disk).
pub fn get_or_create_episode_thumb(
    video_path: &Path,
    duration_ms: i64,
    cache_root: &Path,
    item_id: &str,
) -> Option<PathBuf> {
    let thumbs_dir = cache_root.join("thumbs");
    let _ = std::fs::create_dir_all(&thumbs_dir);
    let target = thumbs_dir.join(format!("{item_id}.jpg"));
    if target.is_file() {
        return Some(target);
    }

    let seek_secs = if duration_ms > 20_000 {
        ((duration_ms / 1000) as f64 * 0.15).clamp(10.0, 300.0) as u64
    } else {
        5
    };

    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-ss",
            &seek_secs.to_string(),
            "-i",
        ])
        .arg(video_path)
        .args(["-vframes", "1", "-vf", "scale=640:-1", "-q:v", "4"])
        .arg(&target)
        .status()
        .ok()?;

    if status.success() && target.is_file() {
        Some(target)
    } else {
        None
    }
}
