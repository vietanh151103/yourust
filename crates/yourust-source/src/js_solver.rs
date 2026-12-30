//! Embedded QuickJS (`rquickjs`) solver for YouTube `signatureCipher` (`sig`) and `n` challenges
//! using `yt-dlp/ejs` scripts (`yt.solver.lib.min.js` + `yt.solver.core.min.js`).

use crate::http::HttpTransport;
use crate::SourceError;
use log::{debug, warn};
use rquickjs::{Context, Function, Module, Object, Runtime, Value, WriteOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SOLVER_LIB_JS: &str = include_str!("../assets/ejs/yt.solver.lib.min.js");
const SOLVER_CORE_JS: &str = include_str!("../assets/ejs/yt.solver.core.min.js");

const BYTECODE_MAGIC: &[u8; 8] = b"YRQJSB01";
const BYTECODE_HEADER_LEN: usize = 8 + 4;
const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(20);
const PLAYER_META_TTL: Duration = Duration::from_secs(6 * 60 * 60);

const YT_EMBED_URL: &str = "https://www.youtube.com/embed/";
const YTM_HOME_URL: &str = "https://music.youtube.com/";
const YT_IFRAME_API_URL: &str = "https://www.youtube.com/iframe_api";
const YT_BASE_ORIGIN: &str = "https://www.youtube.com";
const PLAYER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const SOLVER_MODULE_NAME: &str = "yt_player_solver";
const SOLVER_GLOBAL: &str = "__yr_solver";

const POLYFILL_JS: &str = r#"
if (typeof globalThis.structuredClone === "undefined") {
    globalThis.structuredClone = function structuredClone(val, seen) {
        if (val === null || typeof val !== "object") return val;
        if (!seen) seen = new WeakMap();
        if (seen.has(val)) return seen.get(val);
        if (val instanceof Date) return new Date(val.getTime());
        if (val instanceof RegExp) return new RegExp(val.source, val.flags);
        if (Array.isArray(val)) {
            const out = new Array(val.length);
            seen.set(val, out);
            for (let i = 0; i < val.length; i++) out[i] = structuredClone(val[i], seen);
            return out;
        }
        const out = {};
        seen.set(val, out);
        for (const k of Object.keys(val)) out[k] = structuredClone(val[k], seen);
        return out;
    };
}
"#;

/// Discovered YouTube player JS metadata (`player_id`, script URL, and `signatureTimestamp`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerJsMeta {
    pub player_id: String,
    pub js_url: String,
    pub sts: Option<u32>,
}

/// Parsed fields from a YouTube format `signatureCipher` / `cipher` string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CipherParts {
    pub url: String,
    pub s: String,
    pub sp: String,
}

/// Batch of `sig` and `n` challenges to evaluate inside QuickJS.
#[derive(Debug, Clone, Default)]
pub struct SolveRequest {
    pub sig: Vec<String>,
    pub n: Vec<String>,
}

/// Solved `sig` and `n` values keyed by original challenge string.
#[derive(Debug, Clone, Default)]
pub struct SolveResponse {
    pub sig: HashMap<String, String>,
    pub n: HashMap<String, String>,
}

enum WorkerCmd {
    EnsureLoaded {
        player_id: String,
        sts: u32,
        raw_player_js: Option<String>,
        reply: Sender<Result<u32, String>>,
    },
    Solve {
        player_id: String,
        raw_player_js: Option<String>,
        sts: u32,
        req: SolveRequest,
        reply: Sender<Result<SolveResponse, String>>,
    },
    #[cfg(test)]
    CompileAndLoadModule {
        player_id: String,
        sts: u32,
        module_src: String,
        reply: Sender<Result<u32, String>>,
    },
}

struct WorkerState {
    tx: Option<Sender<WorkerCmd>>,
    alive: Arc<AtomicBool>,
}

/// Thread-safe on-demand QuickJS solver with disk bytecode caching and automatic idle shutdown.
pub struct JsSolver {
    cache_dir: Mutex<Option<PathBuf>>,
    idle_timeout: Duration,
    meta_cache: Mutex<Option<(Instant, PlayerJsMeta)>>,
    worker: Mutex<WorkerState>,
}

impl Default for JsSolver {
    fn default() -> Self {
        Self::new(None, DEFAULT_IDLE_TIMEOUT)
    }
}

impl JsSolver {
    /// Creates a new solver storing compiled `.qjsbc` bytecode under `cache_dir` (if provided)
    /// and terminating its background QuickJS thread after `idle_timeout` of inactivity.
    pub fn new(cache_dir: Option<PathBuf>, idle_timeout: Duration) -> Self {
        Self {
            cache_dir: Mutex::new(cache_dir),
            idle_timeout,
            meta_cache: Mutex::new(None),
            worker: Mutex::new(WorkerState {
                tx: None,
                alive: Arc::new(AtomicBool::new(false)),
            }),
        }
    }

    /// Updates or clears the disk directory used to cache compiled QuickJS bytecode.
    pub fn set_cache_dir(&self, cache_dir: Option<PathBuf>) {
        let mut guard = self.cache_dir.lock().unwrap_or_else(|p| p.into_inner());
        *guard = cache_dir;
    }

    /// Returns the configured bytecode cache directory, if any.
    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.cache_dir
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Clears cached player discovery metadata so the next call re-checks YouTube's active player JS.
    pub fn invalidate(&self) {
        *self.meta_cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Returns `true` if the background QuickJS worker thread is currently alive.
    pub fn is_worker_alive(&self) -> bool {
        let guard = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        guard.alive.load(Ordering::Acquire)
    }

    /// Ensures the active player JS metadata and `signatureTimestamp` (`sts`) are resolved.
    ///
    /// When a matching `.qjsbc` file already exists on disk with a non-zero `sts`, this avoids
    /// downloading the full `base.js` script.
    pub fn resolve_player_meta(
        &self,
        transport: &dyn HttpTransport,
    ) -> Result<PlayerJsMeta, SourceError> {
        {
            let guard = self.meta_cache.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((cached_at, ref meta)) = *guard {
                if cached_at.elapsed() < PLAYER_META_TTL && meta.sts.is_some() {
                    return Ok(meta.clone());
                }
            }
        }

        let mut meta = discover_player_js(transport)?;
        let cache_dir = self.cache_dir();

        if let Some(ref dir) = cache_dir {
            if let Some((cached_sts, _)) = read_cached_bytecode(dir, &meta.player_id) {
                if cached_sts > 0 && meta.sts.is_none() {
                    meta.sts = Some(cached_sts);
                }
                debug!(
                    "player JS bytecode cache hit for {} (sts={:?})",
                    meta.player_id, meta.sts
                );
                *self.meta_cache.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some((Instant::now(), meta.clone()));
                return Ok(meta);
            }
        }

        if meta.sts.is_none() {
            let raw_js = fetch_player_js_text(transport, &meta.js_url)?;
            let sts = extract_sts(&raw_js).unwrap_or(0);
            if sts > 0 {
                meta.sts = Some(sts);
            }
            // Precompile immediately while we already have the downloaded player script in memory.
            let _ = self.send_ensure_loaded(&meta.player_id, sts, Some(raw_js));
        }

        *self.meta_cache.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Instant::now(), meta.clone()));
        Ok(meta)
    }

    /// Solves a batch of `sig` and `n` challenges using the active YouTube player JS.
    ///
    /// Loads `{player_id}.qjsbc` from disk when available; otherwise fetches `base.js`,
    /// preprocesses it with `yt-dlp/ejs`, compiles it to QuickJS bytecode, and caches it.
    pub fn solve(
        &self,
        transport: &dyn HttpTransport,
        meta: &PlayerJsMeta,
        req: SolveRequest,
    ) -> Result<SolveResponse, SourceError> {
        if req.sig.is_empty() && req.n.is_empty() {
            return Ok(SolveResponse::default());
        }

        let sts = meta.sts.unwrap_or(0);
        let has_cache = self
            .cache_dir()
            .is_some_and(|dir| read_cached_bytecode(&dir, &meta.player_id).is_some());

        // Fast path: solve directly from cached bytecode (or already-loaded worker state).
        if has_cache {
            match self.send_solve(&meta.player_id, sts, None, req.clone()) {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    warn!(
                        "cached QuickJS solver failed for {} ({err}); refetching player JS",
                        meta.player_id
                    );
                    if let Some(dir) = self.cache_dir() {
                        remove_cached_bytecode(&dir, &meta.player_id);
                    }
                }
            }
        }

        let raw_js = fetch_player_js_text(transport, &meta.js_url)?;
        let effective_sts = meta.sts.or_else(|| extract_sts(&raw_js)).unwrap_or(0);
        self.send_solve(&meta.player_id, effective_sts, Some(raw_js), req)
    }

    fn send_ensure_loaded(
        &self,
        player_id: &str,
        sts: u32,
        raw_player_js: Option<String>,
    ) -> Result<u32, SourceError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.dispatch(WorkerCmd::EnsureLoaded {
            player_id: player_id.to_string(),
            sts,
            raw_player_js,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| SourceError::Parse("QuickJS worker stopped unexpectedly".to_string()))?
            .map_err(SourceError::Parse)
    }

    fn send_solve(
        &self,
        player_id: &str,
        sts: u32,
        raw_player_js: Option<String>,
        req: SolveRequest,
    ) -> Result<SolveResponse, SourceError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.dispatch(WorkerCmd::Solve {
            player_id: player_id.to_string(),
            raw_player_js,
            sts,
            req,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| SourceError::Parse("QuickJS worker stopped unexpectedly".to_string()))?
            .map_err(SourceError::Parse)
    }

    fn dispatch(&self, cmd: WorkerCmd) -> Result<(), SourceError> {
        let mut guard = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        let pending = if let Some(ref tx) = guard.tx {
            match tx.send(cmd) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    guard.tx = None;
                    err.0
                }
            }
        } else {
            cmd
        };

        let (tx, rx) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_bg = Arc::clone(&alive);
        let cache_dir = self.cache_dir();
        let idle_timeout = self.idle_timeout;

        std::thread::Builder::new()
            .name("yourust-qjs-solver".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                run_worker(rx, cache_dir, idle_timeout);
                alive_bg.store(false, Ordering::Release);
            })
            .map_err(|e| SourceError::Parse(format!("spawn QuickJS worker failed: {e}")))?;

        tx.send(pending)
            .map_err(|_| SourceError::Parse("QuickJS worker stopped before command".to_string()))?;
        guard.alive = alive;
        guard.tx = Some(tx);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn precompile_module_for_test(
        &self,
        player_id: &str,
        sts: u32,
        solver_body: &str,
    ) -> Result<u32, SourceError> {
        let module_src = wrap_solver_module(solver_body);
        self.send_compile_module(player_id, sts, &module_src)
    }

    #[cfg(test)]
    fn send_compile_module(
        &self,
        player_id: &str,
        sts: u32,
        module_src: &str,
    ) -> Result<u32, SourceError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.dispatch(WorkerCmd::CompileAndLoadModule {
            player_id: player_id.to_string(),
            sts,
            module_src: module_src.to_string(),
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| SourceError::Parse("QuickJS worker stopped unexpectedly".to_string()))?
            .map_err(SourceError::Parse)
    }
}

fn run_worker(rx: mpsc::Receiver<WorkerCmd>, cache_dir: Option<PathBuf>, idle_timeout: Duration) {
    let rt = match Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            warn!("QuickJS Runtime::new failed: {err}");
            return;
        }
    };
    rt.set_max_stack_size(2 * 1024 * 1024);
    let ctx = match Context::full(&rt) {
        Ok(ctx) => ctx,
        Err(err) => {
            warn!("QuickJS Context::full failed: {err}");
            return;
        }
    };
    let mut loaded_player_id: Option<String> = None;

    loop {
        let cmd = match rx.recv_timeout(idle_timeout) {
            Ok(cmd) => cmd,
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
                debug!("QuickJS solver worker exiting after idle timeout");
                break;
            }
        };

        match cmd {
            WorkerCmd::EnsureLoaded {
                player_id,
                sts,
                raw_player_js,
                reply,
            } => {
                let res = ensure_player_loaded(
                    &rt,
                    &ctx,
                    &mut loaded_player_id,
                    cache_dir.as_deref(),
                    &player_id,
                    sts,
                    raw_player_js.as_deref(),
                );
                let _ = reply.send(res);
            }
            WorkerCmd::Solve {
                player_id,
                raw_player_js,
                sts,
                req,
                reply,
            } => {
                let load_res = ensure_player_loaded(
                    &rt,
                    &ctx,
                    &mut loaded_player_id,
                    cache_dir.as_deref(),
                    &player_id,
                    sts,
                    raw_player_js.as_deref(),
                );
                let res = match load_res {
                    Ok(_) => eval_challenges(&ctx, &req),
                    Err(err) => Err(err),
                };
                let _ = reply.send(res);
            }
            #[cfg(test)]
            WorkerCmd::CompileAndLoadModule {
                player_id,
                sts,
                module_src,
                reply,
            } => {
                let res = compile_and_cache_module(
                    &rt,
                    &ctx,
                    &mut loaded_player_id,
                    cache_dir.as_deref(),
                    &player_id,
                    sts,
                    &module_src,
                );
                let _ = reply.send(res);
            }
        }
    }
}

fn ensure_player_loaded(
    rt: &Runtime,
    ctx: &Context,
    loaded_player_id: &mut Option<String>,
    cache_dir: Option<&Path>,
    player_id: &str,
    sts: u32,
    raw_player_js: Option<&str>,
) -> Result<u32, String> {
    if loaded_player_id.as_deref() == Some(player_id) {
        return Ok(sts);
    }

    if let Some(dir) = cache_dir {
        if let Some((cached_sts, bytecode)) = read_cached_bytecode(dir, player_id) {
            match load_and_eval_bytecode(rt, ctx, &bytecode) {
                Ok(()) => {
                    *loaded_player_id = Some(player_id.to_string());
                    return Ok(if sts > 0 { sts } else { cached_sts });
                }
                Err(err) => {
                    warn!("stale QuickJS bytecode for {player_id} ({err}); removing cached file");
                    remove_cached_bytecode(dir, player_id);
                }
            }
        }
    }

    let raw_js = raw_player_js
        .ok_or_else(|| format!("missing player JS source and bytecode cache for {player_id}"))?;
    let preprocessed = preprocess_player_with_ejs(raw_js)?;
    let module_src = wrap_solver_module(&preprocessed);
    compile_and_cache_module(
        rt,
        ctx,
        loaded_player_id,
        cache_dir,
        player_id,
        sts,
        &module_src,
    )
}

fn wrap_solver_module(preprocessed_player: &str) -> String {
    format!(
        "{POLYFILL_JS}\nconst _result = {{ n: null, sig: null }};\n{preprocessed_player}\nglobalThis.{SOLVER_GLOBAL} = _result;\nexport default true;\n"
    )
}

/// Runs `yt-dlp/ejs` (`meriyah` + `astring`) inside a short-lived temporary QuickJS runtime
/// so the large AST parser memory is freed immediately once `preprocessed_player` is generated.
fn preprocess_player_with_ejs(raw_player_js: &str) -> Result<String, String> {
    let temp_rt = Runtime::new().map_err(|e| format!("temp QuickJS Runtime::new: {e}"))?;
    temp_rt.set_max_stack_size(4 * 1024 * 1024);
    let temp_ctx =
        Context::full(&temp_rt).map_err(|e| format!("temp QuickJS Context::full: {e}"))?;

    temp_ctx.with(|ctx| {
        ctx.eval::<(), _>(POLYFILL_JS)
            .map_err(|e| format!("install polyfill failed: {e}"))?;
        ctx.eval::<(), _>(SOLVER_LIB_JS)
            .map_err(|e| format!("eval yt.solver.lib.min.js failed: {e}"))?;
        ctx.eval::<(), _>(
            r#"globalThis.require = function(name) {
                if (globalThis.lib && globalThis.lib.lib && globalThis.lib.lib[name]) {
                    return globalThis.lib.lib[name];
                }
                throw new Error("unknown ejs module: " + name);
            };"#,
        )
        .map_err(|e| format!("install require shim failed: {e}"))?;
        ctx.eval::<(), _>(SOLVER_CORE_JS)
            .map_err(|e| format!("eval yt.solver.core.min.js failed: {e}"))?;

        let jsc: Object = ctx
            .globals()
            .get("jsc")
            .map_err(|e| format!("missing global jsc: {e}"))?;
        let solve_fn: Function = jsc
            .get("default")
            .map_err(|e| format!("missing jsc.default: {e}"))?;

        let input = Object::new(ctx.clone()).map_err(|e| format!("new input object: {e}"))?;
        input
            .set("type", "player")
            .map_err(|e| format!("set input.type: {e}"))?;
        input
            .set("player", raw_player_js)
            .map_err(|e| format!("set input.player: {e}"))?;
        let empty_reqs =
            rquickjs::Array::new(ctx.clone()).map_err(|e| format!("new requests array: {e}"))?;
        input
            .set("requests", empty_reqs)
            .map_err(|e| format!("set input.requests: {e}"))?;
        input
            .set("output_preprocessed", true)
            .map_err(|e| format!("set output_preprocessed: {e}"))?;

        let out: Object = solve_fn
            .call((input,))
            .map_err(|e| format_js_error(&ctx, e))?;
        let out_type: String = out
            .get("type")
            .map_err(|e| format!("read result.type: {e}"))?;
        if out_type != "result" {
            return Err(format!("ejs returned unexpected type: {out_type}"));
        }
        out.get::<_, String>("preprocessed_player")
            .map_err(|e| format!("missing preprocessed_player: {e}"))
    })
}

fn compile_and_cache_module(
    _rt: &Runtime,
    ctx: &Context,
    loaded_player_id: &mut Option<String>,
    cache_dir: Option<&Path>,
    player_id: &str,
    sts: u32,
    module_src: &str,
) -> Result<u32, String> {
    let bytecode = ctx.with(|ctx| {
        let module = Module::declare(ctx.clone(), SOLVER_MODULE_NAME, module_src)
            .map_err(|e| format_js_error(&ctx, e))?;
        let bytes = module
            .write(WriteOptions::default())
            .map_err(|e| format_js_error(&ctx, e))?;
        let (_evaled, promise) = module.eval().map_err(|e| format_js_error(&ctx, e))?;
        let () = promise.finish().map_err(|e| format_js_error(&ctx, e))?;
        Ok::<Vec<u8>, String>(bytes)
    })?;

    if let Some(dir) = cache_dir {
        if let Err(err) = write_cached_bytecode(dir, player_id, sts, &bytecode) {
            warn!("failed to write QuickJS bytecode cache for {player_id}: {err}");
        }
    }

    *loaded_player_id = Some(player_id.to_string());
    Ok(sts)
}

fn load_and_eval_bytecode(_rt: &Runtime, ctx: &Context, bytecode: &[u8]) -> Result<(), String> {
    ctx.with(|ctx| {
        // SAFETY: `bytecode` was serialized by this exact `rquickjs` version and validated with
        // our `BYTECODE_MAGIC` header; corrupted files fall back to recompilation if QuickJS errors.
        let module =
            unsafe { Module::load(ctx.clone(), bytecode) }.map_err(|e| format_js_error(&ctx, e))?;
        let (_evaled, promise) = module.eval().map_err(|e| format_js_error(&ctx, e))?;
        let () = promise.finish().map_err(|e| format_js_error(&ctx, e))?;
        Ok::<(), String>(())
    })
}

fn eval_challenges(ctx: &Context, req: &SolveRequest) -> Result<SolveResponse, String> {
    ctx.with(|ctx| {
        let solver: Object = ctx
            .globals()
            .get(SOLVER_GLOBAL)
            .map_err(|e| format!("solver global missing: {e}"))?;
        let mut resp = SolveResponse::default();

        if !req.sig.is_empty() {
            let sig_fn: Function = solver
                .get("sig")
                .map_err(|e| format!("solver.sig missing or not callable: {e}"))?;
            for challenge in &req.sig {
                if resp.sig.contains_key(challenge) {
                    continue;
                }
                let solved: String = sig_fn
                    .call((challenge.as_str(),))
                    .map_err(|e| format!("solve sig failed: {}", format_js_error(&ctx, e)))?;
                resp.sig.insert(challenge.clone(), solved);
            }
        }

        if !req.n.is_empty() {
            let n_fn: Function = solver
                .get("n")
                .map_err(|e| format!("solver.n missing or not callable: {e}"))?;
            for challenge in &req.n {
                if resp.n.contains_key(challenge) {
                    continue;
                }
                let solved: String = n_fn
                    .call((challenge.as_str(),))
                    .map_err(|e| format!("solve n failed: {}", format_js_error(&ctx, e)))?;
                resp.n.insert(challenge.clone(), solved);
            }
        }

        Ok(resp)
    })
}

fn format_js_error(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if err.is_exception() {
        let exc = ctx.catch();
        if let Some(obj) = exc.as_object() {
            if let Ok(msg) = obj.get::<_, String>("message") {
                return msg;
            }
        }
        if let Ok(text) = exc.get::<String>() {
            return text;
        }
        if let Some(s) = value_to_debug_string(&exc) {
            return s;
        }
    }
    err.to_string()
}

fn value_to_debug_string(v: &Value<'_>) -> Option<String> {
    v.as_string().and_then(|s| s.to_string().ok())
}

fn sanitize_player_id(player_id: &str) -> String {
    player_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn bytecode_path(cache_dir: &Path, player_id: &str) -> Option<PathBuf> {
    let clean = sanitize_player_id(player_id);
    (!clean.is_empty()).then(|| cache_dir.join(format!("{clean}.qjsbc")))
}

fn read_cached_bytecode(cache_dir: &Path, player_id: &str) -> Option<(u32, Vec<u8>)> {
    let path = bytecode_path(cache_dir, player_id)?;
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() <= BYTECODE_HEADER_LEN || &bytes[..8] != BYTECODE_MAGIC {
        return None;
    }
    let sts = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    Some((sts, bytes[BYTECODE_HEADER_LEN..].to_vec()))
}

fn write_cached_bytecode(
    cache_dir: &Path,
    player_id: &str,
    sts: u32,
    bytecode: &[u8],
) -> std::io::Result<()> {
    let Some(path) = bytecode_path(cache_dir, player_id) else {
        return Ok(());
    };
    std::fs::create_dir_all(cache_dir)?;
    let tmp_path = path.with_extension("qjsbc.tmp");
    let mut buf = Vec::with_capacity(BYTECODE_HEADER_LEN + bytecode.len());
    buf.extend_from_slice(BYTECODE_MAGIC);
    buf.extend_from_slice(&sts.to_le_bytes());
    buf.extend_from_slice(bytecode);
    std::fs::write(&tmp_path, buf)?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp_path, &path)?;
    Ok(())
}

fn remove_cached_bytecode(cache_dir: &Path, player_id: &str) {
    if let Some(path) = bytecode_path(cache_dir, player_id) {
        let _ = std::fs::remove_file(path);
    }
}

fn discover_player_js(transport: &dyn HttpTransport) -> Result<PlayerJsMeta, SourceError> {
    let headers = [("User-Agent", PLAYER_UA)];
    for page_url in [YT_EMBED_URL, YTM_HOME_URL, YT_IFRAME_API_URL] {
        let resp = match transport.get_bytes(page_url, &headers) {
            Ok(r) => r,
            Err(err) => {
                debug!("player JS discovery GET {page_url} failed: {err}");
                continue;
            }
        };
        if resp.status == 429 {
            return Err(SourceError::RateLimited);
        }
        if !(200..300).contains(&resp.status) {
            continue;
        }
        let Ok(html) = std::str::from_utf8(&resp.bytes) else {
            continue;
        };
        if let Some(meta) = parse_player_meta_from_text(html) {
            return Ok(meta);
        }
    }
    Err(SourceError::Parse(
        "could not discover active YouTube player JS URL".to_string(),
    ))
}

fn fetch_player_js_text(
    transport: &dyn HttpTransport,
    js_url: &str,
) -> Result<String, SourceError> {
    let full_url = if js_url.starts_with("https://") || js_url.starts_with("http://") {
        js_url.to_string()
    } else if js_url.starts_with('/') {
        format!("{YT_BASE_ORIGIN}{js_url}")
    } else {
        format!("{YT_BASE_ORIGIN}/{js_url}")
    };
    let headers = [("User-Agent", PLAYER_UA)];
    let resp = transport.get_bytes(&full_url, &headers)?;
    if resp.status == 429 {
        return Err(SourceError::RateLimited);
    }
    if !(200..300).contains(&resp.status) {
        return Err(SourceError::Http(format!(
            "player JS fetch returned HTTP {}",
            resp.status
        )));
    }
    String::from_utf8(resp.bytes)
        .map_err(|e| SourceError::Parse(format!("player JS is not valid UTF-8: {e}")))
}

/// Extracts `PlayerJsMeta` from YouTube embed/home HTML or `iframe_api` JS.
pub fn parse_player_meta_from_text(text: &str) -> Option<PlayerJsMeta> {
    let unescaped = text.replace("\\/", "/");
    let js_url = extract_js_url(&unescaped)?;
    let player_id = extract_player_id_from_url(&js_url)?;
    let sts = extract_sts(&unescaped);
    Some(PlayerJsMeta {
        player_id,
        js_url,
        sts,
    })
}

fn extract_js_url(text: &str) -> Option<String> {
    for marker in ["\"jsUrl\":\"", "\"PLAYER_JS_URL\":\""] {
        if let Some((_, rest)) = text.split_once(marker) {
            if let Some((candidate, _)) = rest.split_once('"') {
                if candidate.contains("/s/player/") && candidate.ends_with(".js") {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    if let Some(pos) = text.find("/s/player/") {
        let slice = &text[pos..];
        let end = slice
            .find(['"', '\'', ' ', '\\', ')'])
            .unwrap_or(slice.len());
        let candidate = &slice[..end];
        if candidate.ends_with(".js") {
            return Some(candidate.to_string());
        }
        if let Some(player_id) = extract_player_id_from_url(candidate) {
            return Some(format!(
                "/s/player/{player_id}/player_ias.vflset/en_US/base.js"
            ));
        }
    }
    None
}

fn extract_player_id_from_url(js_url: &str) -> Option<String> {
    let (_, rest) = js_url.split_once("/s/player/")?;
    let id = rest.split('/').next()?.trim();
    (!id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then(|| id.to_string())
}

/// Extracts `signatureTimestamp` / `STS` integer from YouTube HTML or `base.js`.
pub fn extract_sts(text: &str) -> Option<u32> {
    for marker in ["\"STS\":", "signatureTimestamp:", "\"signatureTimestamp\":"] {
        let mut search = text;
        while let Some((_, rest)) = search.split_once(marker) {
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if digits.len() >= 4 {
                if let Ok(val) = digits.parse::<u32>() {
                    return Some(val);
                }
            }
            search = rest;
        }
    }
    None
}

/// Parses a YouTube `signatureCipher` (or legacy `cipher`) query string.
pub fn parse_signature_cipher(cipher: &str) -> Option<CipherParts> {
    let mut url = None;
    let mut s = None;
    let mut sp = None;

    for pair in cipher.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let decoded = percent_decode_query_value(v);
        match k {
            "url" => url = Some(decoded),
            "s" => s = Some(decoded),
            "sp" => sp = Some(decoded),
            _ => {}
        }
    }

    let url = url.filter(|u| u.starts_with("https://") || u.starts_with("http://"))?;
    let s = s.filter(|val| !val.is_empty())?;
    let sp = sp
        .filter(|val| !val.is_empty())
        .unwrap_or_else(|| "sig".to_string());
    Some(CipherParts { url, s, sp })
}

/// Extracts and percent-decodes query parameter `key` from `url`.
pub fn extract_query_param(url: &str, key: &str) -> Option<String> {
    let (_, after_q) = url.split_once('?')?;
    let query = after_q.split('#').next().unwrap_or(after_q);
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(percent_decode_query_value(v));
        }
    }
    None
}

/// Replaces or appends query parameter `key` in `url` with a percent-encoded value.
pub fn set_query_param(url: &str, key: &str, raw_value: &str) -> String {
    let encoded_val = percent_encode_query_value(raw_value);
    let (without_frag, frag) = match url.split_once('#') {
        Some((before, f)) => (before, Some(f)),
        None => (url, None),
    };
    let (base, query_opt) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };

    let mut pairs: Vec<String> = Vec::new();
    let mut replaced = false;
    if let Some(q) = query_opt {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, _) = pair.split_once('=').unwrap_or((pair, ""));
            if k == key {
                pairs.push(format!("{key}={encoded_val}"));
                replaced = true;
            } else {
                pairs.push(pair.to_string());
            }
        }
    }
    if !replaced {
        pairs.push(format!("{key}={encoded_val}"));
    }

    let mut out = format!("{base}?{}", pairs.join("&"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn percent_decode_query_value(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode_query_value(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpBytesResponse, HttpResponse};

    struct FailTransport;

    impl HttpTransport for FailTransport {
        fn post_json(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: &str,
        ) -> Result<HttpResponse, SourceError> {
            Err(SourceError::Http("unexpected POST".to_string()))
        }

        fn get_bytes(
            &self,
            _url: &str,
            _headers: &[(&str, &str)],
        ) -> Result<HttpBytesResponse, SourceError> {
            Err(SourceError::Http("unexpected GET".to_string()))
        }
    }

    #[test]
    fn parses_signature_cipher_and_rewrites_query_params() {
        let cipher = "s=ABC%3D123&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fitag%3D141%26n%3DOLD_N";
        let parts = parse_signature_cipher(cipher).expect("parse cipher");
        assert_eq!(parts.sp, "sig");
        assert_eq!(parts.s, "ABC=123");
        assert_eq!(
            parts.url,
            "https://rr1.googlevideo.com/videoplayback?itag=141&n=OLD_N"
        );
        assert_eq!(
            extract_query_param(&parts.url, "n").as_deref(),
            Some("OLD_N")
        );

        let signed = set_query_param(&parts.url, &parts.sp, "SOLVED/SIG+");
        assert!(signed.contains("sig=SOLVED%2FSIG%2B"));
        let throttled = set_query_param(&signed, "n", "NEW_N");
        assert!(throttled.contains("n=NEW_N"));
        assert!(!throttled.contains("OLD_N"));
    }

    #[test]
    fn extracts_player_meta_and_sts() {
        let html = r#"<script>var cfg={"jsUrl":"\/s\/player\/abcd1234\/player_ias.vflset\/en_US\/base.js","STS":20123};</script>"#;
        let meta = parse_player_meta_from_text(html).expect("parse player meta");
        assert_eq!(meta.player_id, "abcd1234");
        assert_eq!(
            meta.js_url,
            "/s/player/abcd1234/player_ias.vflset/en_US/base.js"
        );
        assert_eq!(meta.sts, Some(20123));

        let iframe = r#"yt.setConfig({'PLAYER_JS_URL':'/s/player/deadbeef/player_ias.vflset/en_US/base.js'});"#;
        let meta2 = parse_player_meta_from_text(iframe).expect("parse iframe meta");
        assert_eq!(meta2.player_id, "deadbeef");
        assert_eq!(extract_sts("x.signatureTimestamp:20456,"), Some(20456));
    }

    #[test]
    fn caches_quickjs_bytecode_reloads_offline_and_shuts_down_idle_worker() {
        let dir = std::env::current_dir()
            .expect("cwd")
            .join("target")
            .join(format!("test-tmp-qjs-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let solver = JsSolver::new(Some(dir.clone()), Duration::from_millis(80));
        let module_src = wrap_solver_module(
            r#"
            _result.sig = (s) => s.split("").reverse().join("");
            _result.n = (n) => "solved_" + n;
            "#,
        );
        let sts = solver
            .send_compile_module("testplayer1", 20500, &module_src)
            .expect("compile and cache module");
        assert_eq!(sts, 20500);
        assert!(solver.is_worker_alive());

        let qjsbc_path = bytecode_path(&dir, "testplayer1").expect("bytecode path");
        assert!(qjsbc_path.exists());

        // Second solver instance reloads bytecode strictly from disk with zero network calls.
        let solver2 = JsSolver::new(Some(dir.clone()), Duration::from_millis(80));
        let meta = PlayerJsMeta {
            player_id: "testplayer1".to_string(),
            js_url: "/s/player/testplayer1/player_ias.vflset/en_US/base.js".to_string(),
            sts: Some(20500),
        };
        let solved = solver2
            .solve(
                &FailTransport,
                &meta,
                SolveRequest {
                    sig: vec!["abc123".to_string()],
                    n: vec!["chal".to_string()],
                },
            )
            .expect("solve from cached bytecode offline");
        assert_eq!(solved.sig.get("abc123").map(String::as_str), Some("321cba"));
        assert_eq!(
            solved.n.get("chal").map(String::as_str),
            Some("solved_chal")
        );
        assert!(solver2.is_worker_alive());

        // Wait past idle timeout and confirm worker threads exit cleanly.
        std::thread::sleep(Duration::from_millis(260));
        assert!(!solver.is_worker_alive());
        assert!(!solver2.is_worker_alive());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ejs_bundle_loads_and_exposes_default_solver() {
        let rt = Runtime::new().expect("quickjs runtime");
        let ctx = Context::full(&rt).expect("quickjs context");
        let has_default: bool = ctx.with(|ctx| {
            ctx.eval::<(), _>(SOLVER_LIB_JS).expect("eval solver lib");
            ctx.eval::<(), _>(
                r#"globalThis.require = function(name) {
                    if (globalThis.lib && globalThis.lib.lib && globalThis.lib.lib[name]) {
                        return globalThis.lib.lib[name];
                    }
                    throw new Error("unknown ejs module: " + name);
                };"#,
            )
            .expect("require shim");
            ctx.eval::<(), _>(SOLVER_CORE_JS).expect("eval solver core");
            ctx.eval::<bool, _>("typeof jsc === 'object' && typeof jsc.default === 'function'")
                .expect("check jsc.default")
        });
        assert!(has_default);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "live network check against public YouTube base.js"]
    fn live_youtube_base_js_preprocesses_caches_qjsbc_and_solves() {
        let transport = crate::http::DefaultHttpTransport::new();
        let cache_dir = std::env::var_os("LOCALAPPDATA")
            .map(|p| {
                PathBuf::from(p)
                    .join("yourust")
                    .join("cache")
                    .join("player-js")
            })
            .unwrap_or_else(|| PathBuf::from("target/test-tmp-live-qjs"));

        let solver = JsSolver::new(Some(cache_dir.clone()), DEFAULT_IDLE_TIMEOUT);
        let t0 = Instant::now();
        let meta = solver
            .resolve_player_meta(&transport)
            .expect("discover live player JS");
        let meta_ms = t0.elapsed().as_millis();
        println!(
            "LIVE_PLAYER_META: id={} sts={:?} js_url={} elapsed_ms={meta_ms}",
            meta.player_id, meta.sts, meta.js_url
        );
        assert!(!meta.player_id.is_empty());
        assert!(meta.sts.is_some());

        let sample_req = SolveRequest {
            sig: vec![
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
                    .to_string(),
            ],
            n: vec!["a1B2c3D4e5F6g7H8i9".to_string()],
        };

        let t1 = Instant::now();
        let cold = solver
            .solve(&transport, &meta, sample_req.clone())
            .expect("cold solve live base.js");
        let cold_ms = t1.elapsed().as_millis();
        let qjsbc = bytecode_path(&cache_dir, &meta.player_id).expect("qjsbc path");
        let qjsbc_bytes = std::fs::metadata(&qjsbc).map(|m| m.len()).unwrap_or(0);
        println!(
            "LIVE_COLD_SOLVE: elapsed_ms={cold_ms} qjsbc_bytes={qjsbc_bytes} sig_ok={} n_ok={}",
            !cold.sig.is_empty(),
            !cold.n.is_empty()
        );
        assert!(qjsbc_bytes > BYTECODE_HEADER_LEN as u64);

        let solver2 = JsSolver::new(Some(cache_dir), DEFAULT_IDLE_TIMEOUT);
        let t2 = Instant::now();
        let warm = solver2
            .solve(&FailTransport, &meta, sample_req)
            .expect("warm offline solve from .qjsbc cache");
        let warm_ms = t2.elapsed().as_millis();
        println!("LIVE_WARM_SOLVE: elapsed_ms={warm_ms} (offline from .qjsbc)");
        assert_eq!(warm.sig, cold.sig);
        assert_eq!(warm.n, cold.n);
    }
}
