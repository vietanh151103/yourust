# Changelog

All notable changes to **YouRust** are documented in this file.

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
