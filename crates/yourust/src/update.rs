//! Self-updater for Windows builds via GitHub Releases and Inno Setup.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use yourust_source::http::{DefaultHttpTransport, HttpTransport};

pub const RELEASES: &str = "https://github.com/vietanh151103/yourust/releases";
const RELEASES_API: &str =
    "https://api.github.com/repos/vietanh151103/yourust/releases?per_page=10";
const INSTALLER_ASSET: &str = "YouRust-Setup-x64.exe";
const SHA256_ASSET: &str = "YouRust-Setup-x64.sha256.txt";
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(900);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String, percent: u8 },
    Ready { version: String, installer: PathBuf },
    Available { version: String, url: String },
    RateLimited { until: Instant },
    Failed(String),
}

struct Inner {
    data_dir: PathBuf,
    nightly: AtomicBool,
    checking: AtomicBool,
    state: Mutex<State>,
    notes: Mutex<HashMap<String, String>>,
    downloads: Mutex<Option<u64>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
pub struct Updater {
    inner: Arc<Inner>,
}

#[derive(Debug, Deserialize)]
struct ReleaseDto {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<AssetDto>,
}

#[derive(Debug, Clone, Deserialize)]
struct AssetDto {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    download_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectedUpdate {
    version: String,
    installer_url: String,
    sha256_url: Option<String>,
}

impl Updater {
    pub fn new(data_dir: &Path, nightly: bool, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let notes = load_cached_notes(data_dir);
        Self {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_path_buf(),
                nightly: AtomicBool::new(nightly),
                checking: AtomicBool::new(false),
                state: Mutex::new(State::Idle),
                notes: Mutex::new(notes),
                downloads: Mutex::new(None),
                wake: Arc::new(wake),
            }),
        }
    }

    pub fn set_nightly(&self, nightly: bool) {
        self.inner.nightly.store(nightly, Ordering::Relaxed);
    }

    pub fn state(&self) -> State {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn notes(&self, version: &str) -> Option<String> {
        let key = normalize_version(version);
        let guard = self.inner.notes.lock().unwrap_or_else(|p| p.into_inner());
        guard.get(version).or_else(|| guard.get(&key)).cloned()
    }

    pub fn downloads(&self) -> Option<u64> {
        *self
            .inner
            .downloads
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    pub fn check(&self) {
        if self
            .inner
            .checking
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let inner = Arc::clone(&self.inner);
        if std::thread::Builder::new()
            .name("yourust-updater".to_owned())
            .spawn(move || {
                run_check(&inner);
                inner.checking.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.inner.checking.store(false, Ordering::Release);
        }
    }

    pub fn install(&self, relaunch: bool) {
        let installer = match self.state() {
            State::Ready { installer, .. } => installer,
            _ => return,
        };
        let updates_dir = self.inner.data_dir.join("updates");
        if !installer.exists() || !is_within_dir(&installer, &updates_dir) {
            log::warn!(
                "update installer missing or outside updates dir: {}",
                installer.display()
            );
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            log::warn!("unable to resolve current_exe for update install");
            return;
        };
        let Some(app_dir) = exe.parent() else {
            return;
        };
        let is_per_user = is_per_user_install_dir(app_dir);
        let cmd_line = build_install_cmd_line(&installer, app_dir, &exe, is_per_user, relaunch);
        if let Err(err) = spawn_detached_cmd(&cmd_line) {
            log::warn!("failed to launch update installer: {err}");
        }
    }
}

fn set_state(inner: &Inner, next: State) {
    let mut guard = inner.state.lock().unwrap_or_else(|p| p.into_inner());
    if *guard != next {
        *guard = next;
        drop(guard);
        (inner.wake)();
    }
}

fn github_headers() -> [(&'static str, &'static str); 3] {
    [
        ("User-Agent", concat!("YouRust/", env!("CARGO_PKG_VERSION"))),
        ("Accept", "application/vnd.github+json"),
        ("X-GitHub-Api-Version", "2022-11-28"),
    ]
}

fn run_check(inner: &Inner) {
    set_state(inner, State::Checking);
    let current = current_version();
    let nightly = inner.nightly.load(Ordering::Relaxed);
    let transport = DefaultHttpTransport::new();

    let feed_json = match read_releases_json(&transport) {
        FeedOutcome::Json(text) => text,
        FeedOutcome::RateLimited => {
            set_state(
                inner,
                State::RateLimited {
                    until: Instant::now() + RATE_LIMIT_COOLDOWN,
                },
            );
            return;
        }
        FeedOutcome::UpToDate => {
            set_state(inner, State::UpToDate);
            return;
        }
        FeedOutcome::Error(msg) => {
            set_state(inner, State::Failed(msg));
            return;
        }
    };

    let releases: Vec<ReleaseDto> = match serde_json::from_str(&feed_json) {
        Ok(list) => list,
        Err(err) => {
            set_state(
                inner,
                State::Failed(format!("Invalid release metadata: {err}")),
            );
            return;
        }
    };

    record_release_metadata(inner, &releases);

    let Some(picked) = select_release(&releases, &current, nightly) else {
        set_state(inner, State::UpToDate);
        return;
    };

    let expected_sha256 = picked
        .sha256_url
        .as_deref()
        .and_then(|url| fetch_sha256_text(&transport, url))
        .and_then(|txt| parse_sha256_text(&txt, INSTALLER_ASSET));

    if picked.sha256_url.is_some() && expected_sha256.is_none() {
        set_state(
            inner,
            State::Failed("Failed to read or parse SHA-256 checksum".to_owned()),
        );
        return;
    }

    let updates_dir = inner.data_dir.join("updates");
    if let Err(err) = std::fs::create_dir_all(&updates_dir) {
        set_state(
            inner,
            State::Failed(format!("Cannot prepare updates folder: {err}")),
        );
        return;
    }

    let file_name = format!(
        "YouRust-Setup-x64-{}.exe",
        sanitize_version(&picked.version)
    );
    let dest = updates_dir.join(file_name);

    if dest.exists() {
        let valid = match expected_sha256.as_deref() {
            Some(expected) => sha256_file(&dest)
                .map(|actual| actual.eq_ignore_ascii_case(expected))
                .unwrap_or(false),
            None => true,
        };
        if valid {
            set_state(
                inner,
                State::Ready {
                    version: picked.version,
                    installer: dest,
                },
            );
            return;
        }
        let _ = std::fs::remove_file(&dest);
    }

    cleanup_old_installers(&updates_dir, &dest);
    let part = updates_dir.join(format!("{}.part", sanitize_version(&picked.version)));
    let _ = std::fs::remove_file(&part);

    set_state(
        inner,
        State::Downloading {
            version: picked.version.clone(),
            percent: 0,
        },
    );

    let mut last_pct: u8 = 0;
    let download_res = download_asset(
        &transport,
        &picked.installer_url,
        &part,
        &mut |done, total| {
            if let Some(total) = total.filter(|&t| t > 0) {
                let pct = ((done.saturating_mul(100)) / total).min(100) as u8;
                if pct != last_pct {
                    last_pct = pct;
                    set_state(
                        inner,
                        State::Downloading {
                            version: picked.version.clone(),
                            percent: pct,
                        },
                    );
                }
            }
        },
    );

    if let Err(err) = download_res {
        let _ = std::fs::remove_file(&part);
        set_state(inner, State::Failed(err));
        return;
    }

    if let Some(expected) = expected_sha256.as_deref() {
        match sha256_file(&part) {
            Ok(actual) if actual.eq_ignore_ascii_case(expected) => {}
            Ok(_) => {
                let _ = std::fs::remove_file(&part);
                set_state(
                    inner,
                    State::Failed("Checksum SHA-256 verification failed".to_owned()),
                );
                return;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&part);
                set_state(inner, State::Failed(format!("Checksum read error: {err}")));
                return;
            }
        }
    }

    if let Err(err) = std::fs::rename(&part, &dest) {
        let _ = std::fs::remove_file(&part);
        set_state(
            inner,
            State::Failed(format!("Cannot finalize update file: {err}")),
        );
        return;
    }

    set_state(
        inner,
        State::Ready {
            version: picked.version,
            installer: dest,
        },
    );
}

enum FeedOutcome {
    Json(String),
    RateLimited,
    UpToDate,
    Error(String),
}

fn read_releases_json(transport: &DefaultHttpTransport) -> FeedOutcome {
    if let Some(feed_path) = std::env::var_os("YTM_UPDATE_FEED") {
        return match std::fs::read_to_string(feed_path) {
            Ok(s) => FeedOutcome::Json(s),
            Err(e) => FeedOutcome::Error(format!("Cannot read YTM_UPDATE_FEED: {e}")),
        };
    }

    let headers = github_headers();
    match transport.get_bytes(RELEASES_API, &headers) {
        Ok(resp) if (200..300).contains(&resp.status) => match String::from_utf8(resp.bytes) {
            Ok(s) => FeedOutcome::Json(s),
            Err(e) => FeedOutcome::Error(format!("Invalid UTF-8 release response: {e}")),
        },
        Ok(resp) if resp.status == 403 || resp.status == 429 => FeedOutcome::RateLimited,
        Ok(resp) if resp.status == 404 => FeedOutcome::UpToDate,
        Ok(resp) => FeedOutcome::Error(format!("GitHub API HTTP {}", resp.status)),
        Err(err) => FeedOutcome::Error(err.to_string()),
    }
}

fn fetch_sha256_text(transport: &DefaultHttpTransport, url: &str) -> Option<String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return std::fs::read_to_string(url).ok();
    }
    let headers = github_headers();
    let resp = transport.get_bytes(url, &headers).ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    String::from_utf8(resp.bytes).ok()
}

fn download_asset(
    transport: &DefaultHttpTransport,
    url: &str,
    dest: &Path,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let bytes = std::fs::read(url).map_err(|e| format!("Local asset read failed: {e}"))?;
        let total = Some(bytes.len() as u64);
        on_progress(0, total);
        std::fs::write(dest, &bytes).map_err(|e| format!("Local asset write failed: {e}"))?;
        on_progress(bytes.len() as u64, total);
        return Ok(());
    }
    let headers = github_headers();
    let status = transport
        .download_to_file(url, &headers, dest, on_progress)
        .map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("Installer download HTTP {status}"));
    }
    Ok(())
}

fn select_release(releases: &[ReleaseDto], current: &str, nightly: bool) -> Option<SelectedUpdate> {
    let mut best: Option<SelectedUpdate> = None;
    for rel in releases {
        if rel.draft || (!nightly && rel.prerelease) {
            continue;
        }
        let ver = normalize_version(&rel.tag_name);
        if ver.is_empty() || !newer(&ver, current) {
            continue;
        }
        let Some(installer) = pick_installer_asset(&rel.assets) else {
            continue;
        };
        if best
            .as_ref()
            .is_some_and(|existing| !newer(&ver, &existing.version))
        {
            continue;
        }
        let sha256_url = pick_sha256_asset(&rel.assets).map(|a| a.browser_download_url.clone());
        best = Some(SelectedUpdate {
            version: ver,
            installer_url: installer.browser_download_url.clone(),
            sha256_url,
        });
    }
    best
}

fn pick_installer_asset(assets: &[AssetDto]) -> Option<&AssetDto> {
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(INSTALLER_ASSET))
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with("-setup-x64.exe"))
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        })
}

fn pick_sha256_asset(assets: &[AssetDto]) -> Option<&AssetDto> {
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(SHA256_ASSET))
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".sha256.txt"))
        })
}

fn record_release_metadata(inner: &Inner, releases: &[ReleaseDto]) {
    let mut total_downloads: u64 = 0;
    let mut saw_asset = false;
    let updates_dir = inner.data_dir.join("updates");

    let mut notes_guard = inner.notes.lock().unwrap_or_else(|p| p.into_inner());
    for rel in releases {
        if rel.draft {
            continue;
        }
        if let Some(asset) = pick_installer_asset(&rel.assets) {
            saw_asset = true;
            total_downloads = total_downloads.saturating_add(asset.download_count);
        }
        let ver = normalize_version(&rel.tag_name);
        if !ver.is_empty()
            && let Some(body) = rel.body.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            notes_guard.insert(ver.clone(), body.to_owned());
            let _ = std::fs::create_dir_all(&updates_dir);
            let note_path = updates_dir.join(format!("notes-{}.md", sanitize_version(&ver)));
            let _ = std::fs::write(note_path, body);
        }
    }
    drop(notes_guard);

    if saw_asset {
        *inner.downloads.lock().unwrap_or_else(|p| p.into_inner()) = Some(total_downloads);
    }
}

fn load_cached_notes(data_dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let dir = data_dir.join("updates");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(ver) = name
            .strip_prefix("notes-")
            .and_then(|s| s.strip_suffix(".md"))
            && let Ok(text) = std::fs::read_to_string(entry.path())
        {
            out.insert(ver.to_owned(), text);
        }
    }
    out
}

fn cleanup_old_installers(updates_dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("part") {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn is_within_dir(path: &Path, dir: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(dir)) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => path.starts_with(dir),
    }
}

fn is_per_user_install_dir(app_dir: &Path) -> bool {
    let dir_lower = app_dir.to_string_lossy().to_ascii_lowercase();
    for var in ["LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
        if let Some(val) = std::env::var_os(var) {
            let prefix = val.to_string_lossy().to_ascii_lowercase();
            if !prefix.is_empty() && dir_lower.starts_with(&prefix) {
                return true;
            }
        }
    }
    !dir_lower.contains("\\program files")
}

fn sanitize_version(ver: &str) -> String {
    ver.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).trim().to_owned()
}

fn parse_semver(raw: &str) -> Option<((u64, u64, u64), Option<String>)> {
    let trimmed = normalize_version(raw);
    let trimmed = trimmed.split('+').next()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, (!p.is_empty()).then(|| p.to_owned())),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(((major, minor, patch), pre))
}

fn cmp_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.split('.');
    let mut bi = b.split('.');
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => sa.cmp(sb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

pub fn build_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

pub fn current_version() -> String {
    build_version()
}

pub fn launch_nightly(
    saved: Option<&str>,
    _last_version: Option<&str>,
    current_version: &str,
    flatpak: bool,
) -> bool {
    if flatpak {
        return false;
    }
    match saved {
        Some("nightly") => true,
        Some("stable") => false,
        _ => current_version.contains('-'),
    }
}

#[cfg(windows)]
pub fn installed() -> bool {
    if std::env::var_os("YTM_UPDATE_FORCE").is_some()
        || std::env::var_os("YTM_UPDATE_FEED").is_some()
    {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    dir.join("unins000.exe").is_file() || dir.join("Uninstall-YouRust.exe").is_file()
}

#[cfg(not(windows))]
pub fn installed() -> bool {
    std::env::var_os("YTM_UPDATE_FORCE").is_some() || std::env::var_os("YTM_UPDATE_FEED").is_some()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn bundle_of(exe: &Path) -> Option<&Path> {
    exe.ancestors().find(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    })
}

pub fn flatpak() -> bool {
    false
}

pub fn packaged() -> bool {
    false
}

pub fn package_step() -> &'static str {
    ""
}

pub fn other_copy() -> Option<(&'static str, &'static str)> {
    None
}

pub fn portable_dir() -> Option<PathBuf> {
    None
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn build_install_cmd_line(
    installer: &Path,
    app_dir: &Path,
    relaunch_exe: &Path,
    per_user: bool,
    relaunch: bool,
) -> String {
    let mut cmd = format!(
        "/C ping 127.0.0.1 -n 2 >nul & \"{}\" /SILENT",
        installer.display()
    );
    if per_user {
        cmd.push_str(" /CURRENTUSER");
    }
    cmd.push_str(&format!(
        " /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=\"{}\" & del /F /Q \"{}\" >nul 2>&1",
        app_dir.display(),
        installer.display()
    ));
    if relaunch {
        cmd.push_str(&format!(" & start \"\" \"{}\"", relaunch_exe.display()));
    }
    cmd
}

#[cfg(windows)]
fn spawn_detached_cmd(raw_args: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("cmd.exe")
        .raw_arg(raw_args)
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
fn spawn_detached_cmd(_raw_args: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(windows)]
pub fn start_after_exit(exe: &Path) -> bool {
    let raw = format!(
        "/C ping 127.0.0.1 -n 2 >nul & start \"\" \"{}\"",
        exe.display()
    );
    spawn_detached_cmd(&raw).is_ok()
}

#[cfg(not(windows))]
pub fn start_after_exit(exe: &Path) -> bool {
    Command::new(exe).arg("--relaunch").spawn().is_ok()
}

pub fn newer(candidate: &str, current: &str) -> bool {
    let (Some((ca, pa)), Some((cb, pb))) = (parse_semver(candidate), parse_semver(current)) else {
        return false;
    };
    match ca.cmp(&cb) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (pa.as_deref(), pb.as_deref()) {
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => false,
            (Some(a), Some(b)) => cmp_prerelease(a, b) == std::cmp::Ordering::Greater,
        },
    }
}

pub fn parse_sha256_text(text: &str, filename: &str) -> Option<String> {
    let mut fallback_hex: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let lower = hash.to_ascii_lowercase();
        let rest = parts.next().map(|s| s.trim_start_matches('*'));
        if rest.is_some_and(|name| name.eq_ignore_ascii_case(filename)) {
            return Some(lower);
        }
        if fallback_hex.is_none() {
            fallback_hex = Some(lower);
        }
    }
    fallback_hex
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish_hex())
}

struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    fn new() -> Self {
        Self {
            h: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        let adds = [a, b, c, d, e, f, g, hh];
        for (dst, add) in self.h.iter_mut().zip(adds) {
            *dst = dst.wrapping_add(add);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.saturating_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finish_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = String::with_capacity(64);
        for word in self.h {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static FEED_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn semver_newer_handles_stable_and_prerelease() {
        assert!(newer("0.1.1", "0.1.0"));
        assert!(newer("v0.2.0", "0.1.0"));
        assert!(newer("0.1.0", "0.1.0-beta"));
        assert!(newer("0.1.0-beta.2", "0.1.0-beta.1"));
        assert!(newer("0.1.0-beta.1", "0.1.0-beta"));
        assert!(!newer("0.1.0-beta", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn launch_nightly_defaults_true_on_beta_and_respects_saved_choice() {
        assert!(launch_nightly(None, None, "0.1.0-beta", false));
        assert!(!launch_nightly(None, None, "0.1.0", false));
        assert!(!launch_nightly(Some("stable"), None, "0.1.0-beta", false));
        assert!(launch_nightly(Some("nightly"), None, "0.1.0", false));
        assert!(!launch_nightly(Some("nightly"), None, "0.1.0-beta", true));
    }

    #[test]
    fn select_release_filters_channels_and_picks_setup_and_sha256_assets() {
        let releases = vec![
            ReleaseDto {
                tag_name: "v0.3.0".to_owned(),
                draft: true,
                prerelease: false,
                body: Some("draft".to_owned()),
                assets: vec![AssetDto {
                    name: INSTALLER_ASSET.to_owned(),
                    browser_download_url: "https://example.invalid/draft.exe".to_owned(),
                    download_count: 1,
                }],
            },
            ReleaseDto {
                tag_name: "v0.2.0-beta.1".to_owned(),
                draft: false,
                prerelease: true,
                body: Some("beta".to_owned()),
                assets: vec![
                    AssetDto {
                        name: INSTALLER_ASSET.to_owned(),
                        browser_download_url: "https://example.invalid/beta.exe".to_owned(),
                        download_count: 5,
                    },
                    AssetDto {
                        name: SHA256_ASSET.to_owned(),
                        browser_download_url: "https://example.invalid/beta.sha256.txt".to_owned(),
                        download_count: 2,
                    },
                ],
            },
            ReleaseDto {
                tag_name: "v0.1.1".to_owned(),
                draft: false,
                prerelease: false,
                body: Some("stable".to_owned()),
                assets: vec![AssetDto {
                    name: INSTALLER_ASSET.to_owned(),
                    browser_download_url: "https://example.invalid/stable.exe".to_owned(),
                    download_count: 10,
                }],
            },
        ];

        let stable = select_release(&releases, "0.1.0", false).expect("stable update");
        assert_eq!(stable.version, "0.1.1");
        assert_eq!(stable.installer_url, "https://example.invalid/stable.exe");
        assert_eq!(stable.sha256_url, None);

        let nightly = select_release(&releases, "0.1.0", true).expect("nightly update");
        assert_eq!(nightly.version, "0.2.0-beta.1");
        assert_eq!(nightly.installer_url, "https://example.invalid/beta.exe");
        assert_eq!(
            nightly.sha256_url.as_deref(),
            Some("https://example.invalid/beta.sha256.txt")
        );
    }

    #[test]
    fn sha256_file_and_parse_sha256_text_verify_correctly() {
        let dir = std::env::temp_dir().join("yourust-update-sha-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.bin");
        std::fs::write(&file, b"abc").unwrap();

        let digest = sha256_file(&file).unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let sum_txt = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  other.exe\n{}  {}\n",
            digest.to_ascii_uppercase(),
            INSTALLER_ASSET
        );
        assert_eq!(
            parse_sha256_text(&sum_txt, INSTALLER_ASSET).as_deref(),
            Some(digest.as_str())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_install_command_uses_currentuser_for_localappdata_and_relaunch_flag() {
        let installer =
            Path::new(r"C:\Users\Test\AppData\Local\yourust\updates\YouRust-Setup-x64-0.2.0.exe");
        let app_dir = Path::new(r"C:\Users\Test\AppData\Local\Programs\YouRust");
        let exe = Path::new(r"C:\Users\Test\AppData\Local\Programs\YouRust\yourust.exe");

        let with_relaunch = build_install_cmd_line(installer, app_dir, exe, true, true);
        assert!(with_relaunch.contains("/SILENT /CURRENTUSER /CLOSEAPPLICATIONS"));
        assert!(with_relaunch.contains(&format!("/DIR=\"{}\"", app_dir.display())));
        assert!(with_relaunch.contains(&format!("start \"\" \"{}\"", exe.display())));

        let no_relaunch = build_install_cmd_line(installer, app_dir, exe, false, false);
        assert!(!no_relaunch.contains("/CURRENTUSER"));
        assert!(!no_relaunch.contains("start \"\""));
    }

    #[test]
    fn local_feed_check_downloads_verifies_sha256_and_reaches_ready_state() {
        let _guard = FEED_ENV_LOCK.lock().unwrap();
        let root = std::env::temp_dir().join("yourust-update-e2e-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let data_dir = root.join("data");
        let payload = root.join("YouRust-Setup-x64.exe");
        std::fs::write(&payload, b"MZ-fake-inno-installer-payload").unwrap();
        let digest = sha256_file(&payload).unwrap();

        let sha_file = root.join("YouRust-Setup-x64.sha256.txt");
        std::fs::write(&sha_file, format!("{digest}  {INSTALLER_ASSET}\n")).unwrap();

        let feed_file = root.join("releases.json");
        let write_feed = |sha_path: &Path| {
            let json = serde_json::json!([{
                "tag_name": "v99.0.0",
                "draft": false,
                "prerelease": false,
                "body": "## What's new\n- Faster updates",
                "assets": [
                    {
                        "name": INSTALLER_ASSET,
                        "browser_download_url": payload.to_string_lossy(),
                        "download_count": 42
                    },
                    {
                        "name": SHA256_ASSET,
                        "browser_download_url": sha_path.to_string_lossy(),
                        "download_count": 7
                    }
                ]
            }]);
            std::fs::write(&feed_file, serde_json::to_string(&json).unwrap()).unwrap();
        };

        write_feed(&sha_file);
        unsafe {
            std::env::set_var("YTM_UPDATE_FEED", &feed_file);
        }

        let updater = Updater::new(&data_dir, false, || {});
        updater.check();

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match updater.state() {
                State::Ready { .. } | State::Failed(_) | State::UpToDate => break,
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }

        let state = updater.state();
        match state {
            State::Ready { version, installer } => {
                assert_eq!(version, "99.0.0");
                assert!(installer.is_file());
                assert_eq!(
                    std::fs::read(&installer).unwrap(),
                    b"MZ-fake-inno-installer-payload"
                );
            }
            other => panic!("expected Ready state, got {other:?}"),
        }
        assert_eq!(updater.downloads(), Some(42));
        assert!(
            updater
                .notes("99.0.0")
                .is_some_and(|n| n.contains("Faster updates"))
        );

        // Verify tampered checksum deletes partial file and enters Failed state.
        let cached_installer = data_dir
            .join("updates")
            .join("YouRust-Setup-x64-99.0.0.exe");
        let _ = std::fs::remove_file(&cached_installer);
        let bad_sha = root.join("bad.sha256.txt");
        std::fs::write(
            &bad_sha,
            format!(
                "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff  {INSTALLER_ASSET}\n"
            ),
        )
        .unwrap();
        write_feed(&bad_sha);

        let updater2 = Updater::new(&data_dir, false, || {});
        updater2.check();
        let deadline2 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline2 {
            match updater2.state() {
                State::Ready { .. } | State::Failed(_) | State::UpToDate => break,
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        assert!(matches!(updater2.state(), State::Failed(_)));
        assert!(!cached_installer.exists());

        unsafe {
            std::env::remove_var("YTM_UPDATE_FEED");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
