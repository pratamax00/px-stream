# Arsitektur — PX-Stream

## 1. Diagram Alur

```text
PX-Player (Android, LAN / Tailscale)
        │
        ├── UDP 7359 ("who is JellyfinServer?") ──▶ discovery.rs
        │
        └── HTTP :7805 ──▶ Axum Router (main.rs)
                              ├── /System/*, /Users/*, /Shows/*,
                              │   /Items/*, /Videos/*, /Sessions/*,
                              │   /MediaSegments/*  ──▶ api/jellyfin.rs
                              │                             ├── auth.rs (Token / Argon2)
                              │                             ├── db.rs (SQLite WAL)
                              │                             └── ServeFile (HTTP Range 206)
                              └── /px/* ──────────────▶ api/admin.rs
                                                            └── scanner.rs ──▶ ffprobe (opsional)
                                                                           └── metadata.rs (AniList / TMDB)
```

## 2. Peta Endpoint Kompatibel PX-Player

| Method & Path | Fungsi |
| :--- | :--- |
| `GET /System/Info/Public` | Identitas server saat probe URL |
| `POST /Users/AuthenticateByName` | Login username/password, kembalikan `AccessToken` & `User.Id` |
| `GET /Users/{userId}/Views` | Daftar pustaka (`anime` dipetakan ke `tvshows`, `movies`, `homevideos`) |
| `GET /Users/{userId}/Items/Resume` | Daftar *Continue Watching* |
| `GET /Users/{userId}/Items` | Daftar item pustaka, filter `IncludeItemTypes`, `ParentId`, `SearchTerm` |
| `GET /Users/{userId}/Items/{itemId}` | Detail item beserta `MediaSources` & `MediaStreams` |
| `GET /Shows/{seriesId}/Seasons` | Daftar season untuk Series/Anime |
| `GET /Shows/{seriesId}/Episodes` | Daftar episode untuk Series/Season |
| `POST /Items/{itemId}/PlaybackInfo` | Metadata stream Direct Play (`SupportsDirectPlay: true`) |
| `GET /Videos/{itemId}/stream` & `/stream.{ext}` | Streaming file asli dengan HTTP Range (`206 Partial Content`) |
| `GET /Items/{itemId}/Download` | Unduh file asli untuk simpan offline di PX-Player |
| `GET /Items/{itemId}/Images/Primary` & `/Backdrop/0` | Poster & backdrop (lokal atau cache AniList/TMDB) |
| `GET /MediaSegments/{itemId}` | Timestamp `Intro`, `Outro`, `Recap` dari chapter MKV |
| `POST /Sessions/Playing` (`/Progress`, `/Stopped`) | Sinkronisasi progress nonton & status `Played` |
