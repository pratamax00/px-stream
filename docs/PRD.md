# Product Requirements Document (PRD) — PX-Stream

**Versi:** 0.1.0  
**Repositori:** `https://github.com/pratamax00/px-stream`  
**Target Server:** `pratamax-homeserver` (Ubuntu 24.04.5 LTS, Intel i3-5005U 2c/4t, RAM 5,7 GB, `/mnt/storage`)  
**Target Client Utama:** PX-Player Android (`v0.8.1+`) via LAN & Tailscale  

## 1. Latar Belakang

`pratamax-homeserver` menjalankan 24 service harian pada RAM 5,7 GB dan CPU Intel i3-5005U. Jellyfin (.NET runtime + FFmpeg transcoding) memakan 300–1000+ MB RAM dan berisiko membuat CPU 100% saat software transcoding HEVC 10-bit/AV1 atau burn-in subtitle ASS/PGS.

PX-Player Android sudah dilengkapi Dual Engine (`Media3 + NextLib FFmpeg` & `libmpv`) dan mode `Direct Play Only`, sehingga dekoding video, audio, dan subtitle sepenuhnya dikerjakan di sisi client. `px-stream` hadir sebagai media server Rust single-binary yang hanya fokus pada indeks katalog, metadata opsional, sinkronisasi progress, dan HTTP Range streaming.

## 2. Target Performa

| Metrik | Target |
| :--- | :--- |
| RAM idle | 15 – 35 MB |
| RAM saat scan/stream | < 80 MB |
| CPU saat Direct Play | < 2% per stream |
| Deployment | Single binary Rust + SQLite (`systemd --user`) |
| Port PHS | Rentang infra `7800–7899` (default `7805`, verifikasi `ss -ltn` saat deploy) |
| Akses | LAN & Tailscale (`0.0.0.0:7805`), tanpa domain publik Cloudflare Tunnel |

## 3. Ruang Lingkup MVP (v0.1.0)

1. **Kompatibilitas Jellyfin Subset API**: seluruh 14 endpoint HTTP yang dipakai `JellyfinApiClient.kt` di PX-Player + UDP `7359` Auto-Discover LAN.
2. **Direct Play Only**: HTTP Range streaming (`206 Partial Content`) via `tower-http::services::ServeFile` dan unduh offline (`/Items/{id}/Download`).
3. **Scanner & Parser Anime/Film/Serial**: incremental scan berdasarkan `mtime` + ukuran file, parser pola rilis anime (`[Group] Judul - 01.mkv`, `S01E02`), serta ekstraksi `ffprobe` opsional (durasi, codec, subtitle, chapter OP/ED).
4. **Metadata Opsional & Cached**:
   - File lokal (`poster.jpg`, `folder.jpg`, `backdrop.jpg`, `fanart.jpg`).
   - **AniList GraphQL** (gratis tanpa API key) untuk pustaka `anime`.
   - **TMDB API** (opsional via `tmdb_api_key`) untuk `movies` & `tvshows`.
5. **Sinkronisasi Progress**: *Continue Watching* (`/Users/{id}/Items/Resume`) dan status `Played` per user di SQLite.
6. **Web Admin Ringkas (`/px/admin`)**: lihat statistik pustaka & picu scan ulang.

## 4. Non-Goals

- Tidak ada video/audio transcoding real-time di server.
- Tidak ada Live TV, DVR, Musik, Buku, atau ekosistem plugin eksternal.
