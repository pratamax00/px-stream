# Changelog — PX-Stream

Semua perubahan penting pada proyek ini dicatat dalam berkas ini.

## [v0.2.0] — 2026-12-16

- **Auto-Watch Folder Pustaka (`notify` + Debounce 5 dtk):** Perubahan file baru, rename, atau hapus di folder media otomatis memicu incremental scan tanpa perlu klik manual.
- **Pembersihan Item Orphan Otomatis:** Berkas video yang dihapus dari disk otomatis dibersihkan dari SQLite beserta Season/Series yang menjadi kosong.
- **Dashboard Tunggal `/` & Telemetry Live:** `/px/admin` kini redirect permanen ke `/`; dashboard menampilkan RAM RSS, Uptime, status Auto-Watch, status UDP `7359` LAN Discovery, polling progres scan real-time, tombol **Refresh Metadata Kosong**, serta form **Tambah User**.

## [v0.1.0] — 2026-12-16

- **Inisialisasi Server Rust (`axum` + `SQLite`):** Implementasi media server single-binary ultra-ringan dengan mode Direct Play Only untuk PX-Player Android.
- **Subset API Kompatibel Jellyfin:** Mendukung login, Views, Items/Search, Seasons/Episodes, PlaybackInfo, HTTP Range streaming (`206 Partial Content`), Offline Download, Resume/Progress sync, Images, dan MediaSegments (Intro/Outro).
- **Scanner Media & Parser Anime:** Incremental scan berbasis `mtime` + ukuran file, parser pola rilis anime (`[Group] Title - 01.mkv`, `S01E02`), serta ekstraksi `ffprobe` opsional (durasi, codec, subtitle, chapter OP/ED).
- **Metadata Opsional AniList & TMDB:** Integrasi AniList GraphQL (tanpa API key) untuk anime dan TMDB (opsional) untuk film/serial dengan cache gambar & metadata lokal.
- **Auto-Discover LAN & Web Admin Ringkas:** Responder UDP `7359` dan halaman `/px/admin` untuk status server serta trigger scan manual.
