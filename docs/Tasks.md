# Daftar Tugas — PX-Stream

## Fase 1 — MVP v0.1.0 (Selesai)
- [x] Inisialisasi repositori `px-stream`, konfigurasi TOML, dan dokumentasi standar PX.
- [x] Skema SQLite (WAL) + autentikasi multi-user Argon2 & bearer token.
- [x] Scanner incremental (`walkdir`) + parser pola nama anime/serial/film + `ffprobe` opsional (codec & chapter OP/ED).
- [x] Fetcher metadata opsional AniList (anime) & TMDB (film/serial) dengan cache gambar lokal.
- [x] Endpoint subset API kompatibel Jellyfin + HTTP Range streaming + UDP `7359` discovery.
- [x] Web Admin ringkas (`/px/admin`) + build & uji coba di Windows.

## Fase 2 — v0.2.0 (Selesai)
- [x] Filesystem watcher (`notify`) dengan debounce 5 detik untuk deteksi otomatis file baru + pembersihan file terhapus.
- [x] Dashboard tunggal (`/`, `/px/admin` redirect ke `/`) dengan telemetry RAM/uptime, polling scan live, refresh metadata kosong, dan tambah user.
- [x] Deploy ke `pratamax-homeserver` sebagai `systemd --user` service + catat port `7805` di `~/notes/infra-ports.md`.

## Fase 3 — Rencana Berikutnya
- [ ] Resize gambar poster on-the-fly (`?maxWidth=`) dengan cache disk.
- [ ] Dukungan baca file `.nfo` lokal (format Kodi/Jellyfin).
