# PX-Stream

Media server ringan berbasis **Rust (`axum` + `SQLite`)** yang dirancang khusus untuk **PX-Player Android** dan server resource-ketat (`pratamax-homeserver`). Mengimplementasikan **subset API kompatibel Jellyfin (Direct Play Only)** sehingga langsung bekerja di PX-Player tanpa mengubah APK.

## Dokumentasi

| Dokumen | Isi |
| :--- | :--- |
| [docs/PRD.md](./docs/PRD.md) | Latar belakang, target performa, ruang lingkup, dan keputusan produk |
| [docs/Architecture.md](./docs/Architecture.md) | Arsitektur modul, alur request, peta endpoint kompatibel Jellyfin |
| [docs/Tasks.md](./docs/Tasks.md) | Riwayat fase pengerjaan dan rencana berikutnya |
| [CHANGELOG.md](./CHANGELOG.md) | Riwayat perubahan per rilis |
| [AGENTS.md](./AGENTS.md) | Aturan kerja dan invarian proyek |

## Fitur Utama (v0.1.0)

- **Ultra-Ringan**: single binary Rust, SQLite (WAL mode), target RAM idle < 35 MB, 0% CPU transcoding.
- **Kompatibel Langsung dengan PX-Player**:
  - Auto-Discover LAN (UDP `7359`), login multi-user (`POST /Users/AuthenticateByName`).
  - Library Views, Search, Series → Seasons → Episodes, Resume (*Continue Watching*), dan status `Played`.
  - Direct Play HTTP Range streaming (`206 Partial Content`) dan Unduh Offline (`/Items/{id}/Download`).
  - Auto Skip Intro/Outro (`/MediaSegments/{id}`) dari chapter MKV (`OP`/`Opening`/`ED`/`Ending`).
- **Metadata Opsional (Sekali Tarik, Cache Lokal)**:
  - Prioritas file lokal (`poster.jpg`, `folder.jpg`, `backdrop.jpg`, `.nfo`).
  - **AniList GraphQL** (gratis tanpa API key) untuk pustaka `anime`.
  - **TMDB API** (opsional via `tmdb_api_key`) untuk `movies` dan `tvshows`.
- **Web Admin Ringkas (`/px/admin`)**: cek status server dan picu scan ulang pustaka dari browser.

## Cara Menjalankan (Windows / Linux)

1. Salin konfigurasi contoh:
   ```bash
   cp px-stream.example.toml px-stream.toml
   ```
2. Edit `px-stream.toml` dan arahkan `[[libraries]]` ke folder Anime/Film.
3. Jalankan server:
   ```bash
   cargo run --release
   ```
4. Buat akun admin awal (jika belum ada user, server otomatis membuat user `adit` dengan password dari env `PX_ADMIN_PASSWORD` atau default `pxstream` — segera ganti setelah login).
5. Buka **PX-Player → Jellyfin → Tambah Server**, masukkan `http://<IP-LAN-atau-Tailscale>:7805` dan login.
