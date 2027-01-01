# Changelog

All notable changes to **YouRust** are documented in this file.

## [3.0.5] - 2027-01-01

### Fixed
- **Video frame stutter & permanent delay when switching from Song to Video (`EGUI-73`):**
  - Restored Windows Media Foundation (`MfH264Decoder`) as the primary H.264 decoder on Windows in `crates/yourust/src/video/mod.rs` (falling back to `OpenH264Decoder` only on MFT init failure; Linux/macOS continue using `OpenH264Decoder`), and logged the active decoder (`video fmp4-h264 decoder=...`).
  - Removed the 16-entry `MAX_PENDING_PTS` truncation on the MFT decode path so buffered DPB timestamps are never dropped and shifted into the future, scoped mid-stream IDR DPB draining (`needs_idr_drain()`) to `OpenH264` only, and restored `SEEK_BACK = 0.5`.
  - Cleared stale previous-track PCM immediately via `output.reset_stream(generation, at, false)` in `CrossPlatformAudioEngine::play()` (`crates/yourust/src/audio/engine.rs`) so hot Song ↔ Video swaps (which skip `AudioCmd::Stop`) cannot advance `position_ms` ahead of `at` and snap backward once the replacement stream opens.
  - Added `ActiveTrack::start_ms` and synced `status.set_position(track.start_ms)` when `DirectHttp`/local initial seek fails (falling back to `0:00`) so audio/video clocks stay aligned.

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.5_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust_3.0.5_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust_3.0.5_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.5/yourust-macos-arm64.tar.gz.sha256.txt)).

## [3.0.4] - 2027-01-01

### Fixed
- **Spotify-imported playlists missing in Add to Playlist (`EGUI-71`):**
  - Normalized playlist IDs by stripping leading `VL` browse prefixes (`canonical_playlist_id`, `is_addable_playlist_id`), so `playlists_to_add_to` no longer hides `VLPL...` or valid non-`PL` playlist IDs (including split parts when importing `> 5,000` tracks) while still excluding system/read-only IDs (`LM`, `SE`, `LL`, `WL`, `FE*`, `RD*`, `OLAK*`, `MPSP*`, `MPREb_*`, empty).
  - Kept `pinned_first`, `Ticks` (`set`/`unset`/`put_back`/`answered`/`tick`), sidebar drag-and-drop targets, and Spotify sync badge matching (`row_for_playlist`) consistent across bare and `VL`-prefixed IDs.
  - Added optimistic insertion (`upsert_library_playlists` + `imported_playlist_cards`), `sidebar_cache` fallback/updates, and dirty flags (`library_dirty`/`liked_dirty`) across import and background sync so newly created playlists appear immediately in the sidebar and Add to Playlist dialog.
  - Added unit tests covering non-`PL` prefixes, split parts, deduplication, and `VL`-prefix matching (`21 passed; 0 failed`).

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.4_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust_3.0.4_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust_3.0.4_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.4/yourust-macos-arm64.tar.gz.sha256.txt)).

## [3.0.3] - 2026-12-31

### Fixed
- **Linux GUI startup on Wayland & X11 (`EGUI-69`):**
  - Enabled `eframe`'s `wayland` and `x11` features in `crates/yourust/Cargo.toml` (`glutin` now includes `wayland-sys`, `x11-dl`, and `glutin_glx_sys`, plus Wayland clipboard support via `wl-clipboard-rs`), fixing `Error: Glutin(NotSupported("provided native window is not supported"))` when launching on Ubuntu desktop.
  - Promoted `libwayland-egl1` and `libwayland-cursor0` from `Recommends` to `Depends` in `packaging/linux/build-deb.sh` and `[package.metadata.deb]`.
  - Verified green across Linux, Windows, and macOS in CI run `52974249395`.

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.3_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust_3.0.3_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust_3.0.3_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.3/yourust-macos-arm64.tar.gz.sha256.txt)).

## [3.0.2] - 2026-12-31

### Added
- **Standard Linux `.deb` packaging (`EGUI-66`):**
  - New `packaging/linux/` with `build-deb.sh` (`amd64` / `arm64`, auto `Installed-Size`, copyright file, SHA-256 output), `yourust.desktop` (`Exec=yourust %u`, `Icon=yourust`, `StartupWMClass=yourust`, `Categories=AudioVideo;Audio;Player;`) and `postinst` / `postrm` scripts that refresh `desktop-database` and the icon cache, so `sudo apt remove --purge yourust` leaves nothing behind and the app shows up (and can be removed) in the Ubuntu App Center.
  - Icon is now installed at `/usr/share/icons/hicolor/512x512/apps/yourust.png` (previously the 512x512 PNG was misfiled under `256x256`).
  - Runtime dependencies audited against `ci.yml` and `Cargo.lock`: added `libfontconfig1`, `libx11-6`, `libxcb1`, `libxcb-render0`, `libxcb-shape0`, `libxcb-xfixes0`, `libgl1`, `libegl1`, `libstdc++6`, `libgcc-s1`, `libc6` (plus `Recommends`), so a fresh Ubuntu install no longer fails to launch because of a missing `.so`.
  - `[package.metadata.deb]` for `cargo-deb`, `.gitattributes` forcing LF for packaging scripts, and `yourust --version` / `--help` for headless smoke checks.
- **Linux release smoke-checks in CI (`release.yml` `build-linux`):** `ldd` fails the build on any missing shared library, `--version` must print `yourust <version>`, then the built `.deb` is validated (`desktop-file-validate`, `dpkg-deb --info/--contents`), installed with `apt`, run, and purged, asserting the binary, `.desktop` and icon are removed. Verified green in run `52967889873`.

### Changed
- README: install / uninstall (`apt remove --purge`) instructions for Ubuntu and how to build the `.deb` locally.

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.2_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust_3.0.2_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust_3.0.2_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.2/yourust-macos-arm64.tar.gz.sha256.txt)).

## [3.0.1] - 2026-12-31

### Fixed
- **Playlists & Liked Songs past 100 tracks (`EGUI-63`, fixes [#1](https://github.com/vietanh151103/yourust/issues/1)):**
  - Added safe continuation pagination in `yourust-source` (`get_playlist_first_page`, `get_playlist_continuation`, `cache_complete_playlist`, `DEFAULT_MAX_PLAYLIST_TRACKS = 10_000`), scoping track parsing and continuation extraction to the playlist tracks shelf so outer `sectionListRenderer` suggestion tokens are ignored.
  - Switched playlist and Liked Songs disk caches to `v2:` keys so stale 100-track caches from `v3.0.0` are never reused.
  - Wired streaming `Resp::Collection { more: true }` + `Resp::CollectionMore` in `crates/yourust/src/backend.rs` so playback can start immediately on page 1 while remaining pages stream into the queue; errors mid-stream report `failed: true` without caching partial data.
  - Updated `DownloadMany` so offline batch downloads fetch complete playlists and Liked Songs past 100 tracks.

### Contributors
- Thanks to **[@IamConfussion](https://github.com/IamConfussion)** for reporting [#1](https://github.com/vietanh151103/yourust/issues/1).

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.1_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust_3.0.1_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust_3.0.1_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.1/yourust-macos-arm64.tar.gz.sha256.txt)).

## [3.0.0] - 2026-12-30

### Added
- **Cross-platform Audio & Video Engine (`EGUI-49`):** Replaced the Windows-only Media Foundation + WASAPI audio stack with `rodio` + `symphonia` (AAC, ALAC, FLAC, ISOMP4, MKV, MP3, OGG, PCM, Vorbis, WAV) + `rusty-opus` + `rubato`, keeping the full DSP chain (`eq` → `stereo` → `reverb` → `tempo` → `limiter` → `spectrum`), and switched H.264 decoding to `openh264` across Windows, Linux, and macOS (keeping Windows Media Foundation as a runtime fallback on Windows).
- **Parallel Seek-Aware Stream Buffer (`EGUI-49`):** 4-worker HTTP buffer (`64 KB` initial block, `256 KB` subsequent blocks) supporting standard `Range: bytes=from-to`, YouTube `?range=from-to`, HLS `.m3u8`, and DASH fMP4 streams.
- **Native Linux & macOS Support (`EGUI-51..59`):**
  - Added non-Windows `ureq` HTTP transport across `yourust-source`, `yourust-lyrics`, and `yourust-translit`.
  - Added macOS/XDG app paths, owner-only `0o600` private session file storage, and Unix Discord IPC socket discovery in `yourust-platform`.
  - Implemented cross-platform RFC 6455 WebSocket client (`portable_ws` over `rustls` + `webpki-roots`) in `jam.rs`.
  - Enabled `wgpu` `metal` and `objc2-app-kit` `NSScreen` on macOS, plus `dbus` on Linux.
- **GitHub Actions CI & Multi-OS Release Packaging (`EGUI-53..60`):** Added `.github/workflows/ci.yml` (verified green on Windows, Linux, and macOS in run `52688798389`) and `.github/workflows/release.yml` to build and publish Windows x64, Linux x64, and macOS arm64 artifacts.
- **Localization Parity (`EGUI-48`):** Completed `vi-VN` translations matching 100% of `en-US` keys and removed hard-coded Vietnamese strings from Rust code, guarded by automated tests.

### Changed
- **Workspace Consolidation (`EGUI-51`):** Removed legacy `crates/yourust-app`, `crates/yourust-player`, and `t0-poc`; renamed `crates/yourust-egui` to `crates/yourust` and removed obsolete workspace dependencies (`iced`, `image 0.24.9`, `libmpv2`, `tokio`, `toml`, `yourust-player`).

### Fixed
- **1-Hour Video & Rapid MV Seeking Stability (`EGUI-50`):** Fixed Symphonia probing full 1-hour fMP4 files, added immediate stream reset & coalescing on seeks, added `VISIONOS` HTTP 403 throttling/failover, drained OpenH264 DPB before IDR frames, and fixed `Tempo` DSP premature EOS on temporary queue underruns.
- **Non-Windows Compatibility (`EGUI-53`, `EGUI-56..58`):** Removed unsupported `souvlaki 0.8.3` MPRIS calls (`seeked`, `set_shuffle`, `set_loop_status`), cleaned non-Windows `dead_code` warnings in `yourust-platform`, and switched `yourust-platform` path tests to `PathBuf::join`.

### Downloads
- **Windows x64:** [YouRust-Setup-x64.exe](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/YouRust-Setup-x64.exe) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/YouRust-Setup-x64.sha256.txt)), [yourust-win-x64.zip](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-win-x64.zip) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-win-x64.zip.sha256.txt)).
- **Linux x64:** [yourust_3.0.0_amd64.deb](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust_3.0.0_amd64.deb) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust_3.0.0_amd64.deb.sha256.txt)), [yourust-linux-x64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-linux-x64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-linux-x64.tar.gz.sha256.txt)).
- **macOS (Apple Silicon arm64):** [YouRust-macOS-arm64.dmg](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/YouRust-macOS-arm64.dmg) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/YouRust-macOS-arm64.dmg.sha256.txt)), [yourust-macos-arm64.tar.gz](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-macos-arm64.tar.gz) ([SHA-256](https://github.com/vietanh151103/yourust/releases/download/v3.0.0/yourust-macos-arm64.tar.gz.sha256.txt)).

### Known Limitations on Linux & macOS (v3.0.0)
- Session storage on Linux/macOS currently uses an owner-only (`0o600`) private file instead of Secret Service / macOS Keychain.
- Interactive Google/Spotify WebView sign-in is Windows-only (WebView2); on Linux/macOS use manual cookie import where supported.
- The macOS `.app`/`.dmg` is ad-hoc signed (not notarized with an Apple Developer ID); right-click → Open or remove quarantine if Gatekeeper blocks first launch.
- H.264 video decoding uses OpenH264 without a secondary hardware decoder fallback on Linux/macOS.

## [2.3.1] - 2026-12-27

### Fixed
- **Stay signed in across restarts (`EGUI-46`):** the YouTube Music session no longer silently dies while the app keeps showing a stale avatar.
  - Rotated `Set-Cookie` values (`__Secure-1PSIDTS`, `__Secure-3PSIDTS`, `SIDCC`) are now captured from InnerTube and `WEB_REMIX` responses and saved back to the encrypted session store.
  - Only `youtube.com` / `music.youtube.com` cookies are sent to YouTube Music (no more `.google.com` cookies leaking into requests), and expired cookies are skipped.
  - The app-private WebView2 profile is kept after sign-in (the browser process still closes) so Google can renew the session; it is removed on sign-out. A hidden, off-screen WebView2 refresh runs when a request comes back signed-out.
  - A `loggedOut: true` reply (HTTP 200) is now detected. If the session cannot be renewed, YouRust signs out and clears the cached avatar instead of showing a signed-in state that no longer works.
  - Note: accounts signed in before this version have no kept WebView2 profile; sign in once more to benefit from the silent refresh.

### Windows x64
- Download the [installer](https://github.com/vietanh151103/yourust/releases/download/v2.3.1/YouRust-Setup-x64.exe) and its [SHA-256 checksum](https://github.com/vietanh151103/yourust/releases/download/v2.3.1/YouRust-Setup-x64.sha256.txt).

## [2.3.0] - 2026-12-26

### Added
- **Japanese Romaji transliteration:** Kanji + Kana to Hepburn Romaji via lindera (IPADIC downloaded lazily on first use) and wana_kana, including word-level mapping for synced lyrics.
- **Custom LRC lyrics provider:** user-defined source (name, URL template with {title}/{artist}/{duration}, optional headers) returning .lrc, TTML, plain text or JSON; toggle and reorder in Settings, and switch source per song from the Now Playing options menu.
- **Lyrics source list shows real availability:** opening the source list in Now Playing now checks sources that are not loaded yet; sources without lyrics show a dash instead of a misleading sync label.

## [2.2.0] - 2026-12-26

### Added
- **Spotify Web Player Import & Auto-Sync (`EGUI-45`):** Rebuilt Spotify transfer and automatic sync on the Spotify Web Player protocol without needing a Spotify Developer App or Spotify Premium. Supports TOTP access tokens + client tokens + automatic persisted query hash discovery (`spotify_queries.json`), WebView2 `sp_dc` sign-in stored in Windows Credential Manager (`YouRust:spotify_sp_dc`) with manual paste fallback, playlist (`343`/page) and Liked Songs/library (`50`/page) pagination, 16-worker signed-out search, 8-worker review with videos, private playlist splitting past 5,000 tracks & oldest-first Liked Music import, 5s resumable auto-save, and `Off`/`Start`/`Hours` (6h) URI-based Auto-Sync.

### Fixed
- **Transferred Playlist Infinite Spinner:** Fixed an issue where opening a newly transferred playlist from the sidebar (or after a transient load failure) spun indefinitely until restarting the app. `YtmClient::get_playlist` now normalizes cached `PlaylistDetail.id` to the requested ID (`PL...` vs `VLPL...`) and skips caching empty playlists still propagating on YouTube Music; `Backend` normalizes `Collection.id` for both `Req::Album` and `Req::Playlist` and sends `Resp::CollectionMore { failed: true }` on collection errors so the spinner clears and Retry appears.

### Windows x64
- Download the [installer](https://github.com/vietanh151103/yourust/releases/download/v2.2.0/YouRust-Setup-x64.exe) and its [SHA-256 checksum](https://github.com/vietanh151103/yourust/releases/download/v2.2.0/YouRust-Setup-x64.sha256.txt).

## [2.1.0] - 2026-12-25

### Added
- **YouTube Music Premium 256kbps AAC (`itag=141`) (`EGUI-43`):** Authenticated `WEB_REMIX` stream resolution with Brand Account `X-Goog-PageId` sync, embedded QuickJS (`rquickjs` + `yt-dlp/ejs`) `signatureCipher` / `n`-parameter solver with `.qjsbc` disk cache and 20s idle worker auto-exit, and per-track anonymous fallback without locking out authenticated playback.
- **Import Spotify (`Settings → Connections → Import Spotify`):** Spotify OAuth PKCE sign-in, owned playlist & Liked Songs import, track match review, resumable progress, scheduled sync, and improved HTTP 403 access diagnostics.

### Fixed & Improved
- **Artist Page Metadata & Multilingual Counts (`EGUI-44`):** Parsed `monthlyListenerCount`, subscriber count fallbacks (`shortSubscriberCountText` / `longSubscriberCountText`), Start Radio (`mix`), Top Songs `See all` (`top_playlist`), Videos shelf, and From Your Library shelf; rewrote `parse_approx_count` to handle `.`/`,` decimal vs thousands separators and multilingual suffixes (`N`/`Tr`/`T`, CJK, European units).
- **Windows Release Scripts:** Automatically prepend `target\tools\w64devkit\bin` (after `target\tools`) and configure `RUSTFLAGS` in `scripts/build-installer.ps1` and `scripts/package-release.ps1` for `rquickjs-sys` builds.

### Windows x64
- Download the [installer](https://github.com/vietanh151103/yourust/releases/download/v2.1.0/YouRust-Setup-x64.exe) and its [SHA-256 checksum](https://github.com/vietanh151103/yourust/releases/download/v2.1.0/YouRust-Setup-x64.sha256.txt).

## [2.0.10] - 2026-12-21

### Fixed

- Discord Rich Presence uses the selected app icon as a badge and combines both lines when requested. Hidden card fields stay out of the activity, and the third line appears as the cover tooltip.
- The Discord Listen together button opens a YouRust invitation that preserves the room's relay or LAN/VPN address, including when YouRust is already open. The Inno Setup installer registers the `yourust://` links used by the invitation page.

## [2.0.9] - 2026-12-20

### Added
- **Internet rooms by code** — Listening Together uses the shared YouRust relay by default. Create a room and share its six-character code so friends can join from another network.

### Changed
- **Hosting options** — Choose Internet or LAN/VPN when creating a room. LAN/VPN rooms run directly on the host device and use `IP:PORT#CODE` invitations. YouRust remembers the host's choice.
- **Update ordering** — The release originally published as `0.2.9` is now numbered `2.0.9` so the updater can offer it to users on both `2.0.8` and `0.2.9`.

### Windows x64
- Download the [installer](https://github.com/vietanh151103/yourust/releases/download/v2.0.9/YouRust-Setup-x64.exe) and its [SHA-256 checksum](https://github.com/vietanh151103/yourust/releases/download/v2.0.9/YouRust-Setup-x64.sha256.txt).

## [2.0.8] - 2026-12-20

This release was withdrawn. Its changes are included in [v2.0.9](https://github.com/vietanh151103/yourust/releases/tag/v2.0.9).

### Added
- **Automatic Discord Rich Presence** — YouRust includes its own Discord Application ID. With activity sharing enabled, Discord Desktop can display the song currently playing without per-user ID setup.
- **New default YouRust icon** — The new artwork appears in the app, Windows executable, system tray, and installer. Classic remains available in the icon picker.

### Improved & Fixed
- YouRust retries Rich Presence when Discord Desktop opens after playback starts. Discord acknowledgements and errors now appear in the application log.

## [0.2.7] - 2026-12-20

### Added
- **Listening Together / Jam (`EGUI-41`):** Implemented full dual-mode room sync using native Windows WinHTTP WebSockets (`wss://` Relay + built-in RFC 6455 LAN/VPN `LocalRelay` on port `39472` with auto-fallback port) and zero new external crates. Added random 6-char room codes, flexible join parsing (`ABC234`, `IP:PORT#CODE`, `yourust://jam/CODE?r=...`), **Relay server** (`jam_relay`) UI setting, keepalive pings, bounded 3-attempt auto-reconnect, and late-join elapsed position sync.
- **Self-Hostable Cloudflare Worker Relay (`EGUI-41`):** Added `relay/` (`wrangler.toml`, `src/worker.js`, `README.md`) using SQLite-backed Durable Objects compatible with the Cloudflare Workers Free Plan.

### Improved & Fixed
- **Vietnamese Jam Localization (`EGUI-41`):** Rewrote all entries in `locales/vi-VN/jam.ftl` into natural Vietnamese and added `jam-relay` / `jam-relay-desc` to both `en-US` and `vi-VN`.
- **Clean Room Disconnect (`EGUI-41`):** Emitted `Event::Closed` immediately when the host ends a session and shortened writer-thread shutdown wait to `<= 250 ms`.

## [0.2.6] - 2026-12-20

### Added
- **Offline M4A (fMP4 AAC) + LRC/TXT Downloads (`EGUI-38`):** Full offline downloads manager with persistent index (`downloads.json`), per-album/playlist subfolders, Windows-safe filenames, cached offline cover art (`download-covers/`), sidecar `.lrc` (timed) / `.txt` (plain) lyrics with offline fallback, batch progress/cancel/cleanup, 100% offline local `.m4a` playback in `NativeAudioEngine` (`TrackSource::LocalFile`), and unlocked **Settings → Downloads** controls (`AAC (.m4a)` native-only).
- **Audio Effects & Keep Screen On (`EGUI-39`):** Unlocked and wired **Visualizer**, **Pulse with the music**, **Headphone crossfeed** (auto-disabled when **Mono** is active), **Fade when pausing**, and Win32 `SetThreadExecutionState` **Keep screen on** (`awake.rs`) with zero new external crates.

### Improved & Fixed
- **Smooth Pause/Resume Fade & Pre-Volume Metering (`EGUI-39`):** Added `180 ms` pause fade-out / `140 ms` resume fade-in (`5 ms` anti-click cut when off) while keeping PCM playback advancing through the fade-out tail; moved `level` and `spectrum` metering post-DSP / pre-volume with an asymmetric attack/release envelope (`smooth_level_envelope`) so Visualizer and Pulse stay vivid even at low volume and reset cleanly to zero when paused or disabled.

## [0.2.5] - 2026-12-19

### Added
- **Windows System Tray & Autostart (`EGUI-35`, `EGUI-35b`):** Native Win32 `Shell_NotifyIconW` close-to-tray with `TaskbarCreated` recovery, grapheme-safe localized tooltip & context menu, left-click window toggle with double-click debounce, focus-loss suppression, `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` autostart, and single-instance named-pipe wake (`\\.\pipe\yourust-ipc-<user>`).
- **RTSS Overlay Opt-Out (`EGUI-37`):** Implemented real **Settings → Advanced → Disable RTSS overlay** (`ProcessExtensionPointDisablePolicy` + `DISABLE_RTSS_LAYER` / `RTSS_DISABLE` env vars before graphics init, taking effect on restart).
- **Log File Access (`EGUI-37`):** Implemented **Settings → About → Log files → Open** to flush and reveal `yourust.log` directly in File Explorer, plus logger flush on exit.

### Changed & Optimized
- **Removed `libmpv-2.dll`, `yt-dlp.exe`, and legacy `yourust.exe` (`EGUI-36`):** Decoupled `yourust-egui` completely from `yourust-player` for 100% native Windows Media Foundation (AAC + H.264) + WASAPI playback. Portable package shrank from `170.7 MiB` to `~21.1 MiB` (`-87.6%`) and the Inno Setup installer from `64.5 MiB` to `~9.1 MiB` (`-85.9%`).

### Fixed
- **InnerTube `HTTP 401` on Radio / Public Endpoints (`EGUI-36b`):** Emitted full `SAPISIDHASH` / `SAPISID1PHASH` / `SAPISID3PHASH` headers without mislabeling and added single anonymous retry on `HTTP 401` for public read-only InnerTube endpoints.

## [0.2.4] - 2026-12-19

### Added
- **Native fMP4 AAC Audio Engine (`EGUI-29`, `EGUI-29b`, `EGUI-32`):** Streamed AAC-LC playback via Windows Media Foundation (`CMSAACDecMFT`) and event-driven WASAPI shared mode with live Rust DSP, keeping `libmpv2` as a lazy fallback.
- **Native fMP4 H.264 Music Video & Seamless Switching (`EGUI-28`–`EGUI-28d`):** Chunked Media Foundation H.264 decoding with RAM `moov`/`sidx` caching, instant bidirectional Song <-> Video switching, and exact seek guarding.
- **High Quality Audio & Diagnostics (`EGUI-25`, `EGUI-26`):** Added 256 kbps Premium audio toggle (with anonymous non-Premium fallback) and playback quality logging to `yourust.log`.
- **Direct Google Sign-In & Brand Accounts (`EGUI-27`):** Opened the Google sign-in page directly in WebView2 and added a Brand Account channel selector in **Settings → Account**.
- **Liquid Glass Mini Player Overhaul (`EGUI-31`–`EGUI-33`):** Added word-by-word karaoke sweep with soft edge feathering, vertical lift, and accent glow; balanced 2-line centered wrapping; 6-zone monitor directional expand/collapse anchoring; enlarged `444 × 448 px` expanded card with `24 pt` original lyrics (+ romanization/translation); Lock and Pin buttons beside Previous; and a `5s` no-lyric threshold displaying `Title - Artist` with a progressively filling music note.

### Improved & Fixed
- **Networking & UI Responsiveness (`EGUI-30`):** Enabled WinHTTP HTTP/2, GZIP/DEFLATE decompression, connection pooling (`CONNECT_POOL`), parallel Search/Home enrichment, and off-UI-thread async cover decoding.
- **Audio Reliability (`EGUI-32`):** Resolved legacy bare-GUID `wasapi/{...}` IDs to MMDevice format to eliminate `0x80070057`, paced fragment batch fetching (`BATCH_FRAGMENTS = 2`) outside HTTP callbacks, and added seamless mid-track profile failover (`IOS_PRODUCER`/`IOS`/`ANDROID_VR`) when `VISIONOS` hits `HTTP 403`.
- **Smooth Pill Transitions (`EGUI-33`):** Eliminated short-to-long lyric resize stutter with 1-frame delayed `SetWindowRgn` expansion, target-width layout stabilization, outer-position anchor gating, and matched critically-damped springs.

## [0.2.2] - 2026-12-16

### Fixed
- **Volume Curve:** Fixed double cubic volume scaling in `mpv_volume` (`crates/yourust-egui/src/audio.rs`) so audio no longer drops to near-silence at or below 50% volume, while keeping perceptual vs linear loudness smooth when toggling logarithmic volume.

## [0.2.1] - 2026-12-14

### Fixed & Improved
- Fix bugs and improve performance, including consistent `YouRust` branding and log filenames across UI strings, theme presets, and all 22 locales.

## [0.2.0] - 2026-12-14

### Added
- **Liquid Glass Mini Player (`EGUI-21`):**
  - Floating dynamic capsule (`38 px` tall) that auto-sizes between `136 px` and `444 px` to fit active Latin-only synced lyrics (or track title + live 4-bar equalizer during instrumental sections).
  - Strictly single-line pill lyric layout with clean `0.16s` in-place opacity crossfading (no vertical sliding or 2-line wrapping).
  - Smooth spring physics (`step_spring`) morphing between collapsed pill and expanded `444 × 286 px` Liquid Glass control card on hover/click, with pin lock, close (`X`) button, cover art click-to-Now-Playing, and straight seek bar.
- **In-App About & Bilingual Docs:**
  - Updated **Settings → About** (`YouRust 0.2.0`) with direct Repository & Releases links, clear license/credits attribution, and localized branding across `en-US` / `vi-VN` update dialogs.
  - Updated `README.md` with full **English** and **Tiếng Việt** documentation plus `About` overview.

### Fixed
- Eliminated corner aliasing artifacts and resize flicker on Windows by snapping glass geometry to physical pixels and padding `SetWindowRgn` outside the anti-aliased edge.
- Kept collapsed pill hover/drag interaction active while capsule width adjusts smoothly across lyric transitions, and scheduled exact repaint wakeups for lyric line boundaries while maintaining ~0% idle CPU.

## [0.1.0-beta] - 2026-12-14

### Added
- Initial Windows release of **YouRust** (`yourust-egui` + `yourust`) with direct InnerTube playback, Music Video switching, multi-provider synced karaoke lyrics, offline Chinese/Korean transliteration, lyric translation, 10-band EQ, SponsorBlock, Discord Rich Presence, Last.fm scrobbling, Windows SMTC/tray integration, Inno Setup 7 installer (`YouRust-Setup-x64.exe`), and GitHub Releases self-updater.
