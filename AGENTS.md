# AGENTS.md — PX-Stream

Aturan kerja untuk pengembangan repositori `px-stream` (`https://github.com/pratamax00/px-stream`).

## 1. Invarian Wajib

1. **Direct Play Only**: jangan menambahkan real-time video/audio transcoding (FFmpeg HLS encoding) secara default; target utama adalah konsumsi RAM < 35 MB idle dan CPU < 5% di `pratamax-homeserver`.
2. **Kompatibilitas PX-Player**: seluruh endpoint di `src/api/jellyfin.rs` wajib cocok dengan kontrak `JellyfinApiClient.kt` di `px-player`. Ekstensi khusus PX hanya boleh berada di bawah prefix `/px/*`.
3. **Metadata Bersifat Opsional & Cached**: server wajib tetap berjalan normal walau offline atau tanpa `tmdb_api_key`. Hasil metadata/gambar dari AniList atau TMDB disimpan lokal di `data_dir` agar tidak menembak API berulang.
4. **Satu Binary + SQLite**: jangan menambah dependency daemon eksternal (Redis, PostgreSQL, dll.).
5. **Konvensi PHS**: build di PHS wajib menggunakan `cargo build --release -j2` dan membersihkan `target/` setelah binary dipindahkan.

## 2. Struktur Kode

```text
px-stream/
├── Cargo.toml
├── px-stream.example.toml
├── docs/
│   ├── PRD.md
│   ├── Architecture.md
│   └── Tasks.md
└── src/
    ├── main.rs            # Entry point, router Axum, UDP discovery
    ├── config.rs          # Loader konfigurasi TOML
    ├── db.rs              # Skema SQLite, query user/session/items/progress/segments
    ├── auth.rs            # Argon2 password hashing & ekstraksi token Jellyfin
    ├── scanner.rs         # Walkdir incremental scan, parser anime/serial/film, ffprobe
    ├── metadata.rs        # Fetcher opsional AniList & TMDB + cache gambar lokal
    ├── discovery.rs       # UDP 7359 LAN responder ("who is JellyfinServer?")
    └── api/
        ├── mod.rs
        ├── jellyfin.rs    # Subset API kompatibel Jellyfin untuk PX-Player
        └── admin.rs       # Endpoint /px/health, /px/scan, dan Web Admin ringkas
```

## 3. Komit & Dokumentasi

- Bahasa Indonesia, istilah teknis English natural.
- Format Conventional Commits: `feat(vX.Y.Z): ...`, `fix(vX.Y.Z): ...`, `docs: ...`.
- Jangan commit `px-stream.toml`, `data/`, `*.db`, atau kredensial/API key.
