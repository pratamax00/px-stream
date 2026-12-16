use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

use crate::config::AppConfig;
use crate::db::Database;
use crate::scanner;

/// Memantau seluruh folder library secara real-time dengan debounce 5 detik
/// agar file anime/film baru langsung terindeks otomatis tanpa klik scan manual.
pub fn spawn_library_watcher(
    db: Database,
    cfg: AppConfig,
    scanning_flag: Arc<AtomicBool>,
) -> bool {
    let paths: Vec<_> = cfg
        .libraries
        .iter()
        .filter(|l| l.path.exists())
        .map(|l| l.path.clone())
        .collect();

    if paths.is_empty() {
        return false;
    }

    let (tx, mut rx) = mpsc::channel::<()>(16);

    let mut watcher: RecommendedWatcher = match notify::recommended_watcher(
        move |res: Result<Event, notify::Error>| {
            if let Ok(ev) = res {
                match ev.kind {
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) => {
                        let _ = tx.try_send(());
                    }
                    _ => {}
                }
            }
        },
    ) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("Gagal menginisialisasi filesystem watcher: {e}");
            return false;
        }
    };

    let mut watched_count = 0usize;
    for path in &paths {
        if let Err(e) = watcher.watch(Path::new(path), RecursiveMode::Recursive) {
            tracing::warn!("Gagal memantau folder {}: {e}", path.display());
        } else {
            watched_count += 1;
        }
    }

    if watched_count == 0 {
        return false;
    }

    tracing::info!("Auto-watch aktif pada {watched_count} folder pustaka (debounce 5 dtk).");

    tokio::spawn(async move {
        // Pertahankan watcher tetap hidup selama task berjalan
        let _keep_alive = watcher;
        while rx.recv().await.is_some() {
            // Debounce: tunggu 5 detik setelah event terakhir agar transfer/copy selesai
            loop {
                match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                    Ok(Some(())) => continue,
                    Ok(None) => return,
                    Err(_) => break,
                }
            }

            if scanning_flag.load(Ordering::SeqCst) {
                continue;
            }
            tracing::info!("Perubahan folder terdeteksi — memulai incremental scan otomatis...");
            if let Err(e) = scanner::run_full_scan(db.clone(), cfg.clone(), scanning_flag.clone()).await {
                tracing::error!("Auto-scan gagal: {e}");
            }
        }
    });

    true
}
