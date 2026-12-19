//! Live sources: memory file watcher, brain WebSocket client, hook receiver,
//! plus the shared state they feed (cache, journal, sessions).
//! Everything here runs without a Tauri runtime: emission goes through `Emit`.

use crate::code::{normalize_roots, CodeSet};
use crate::commands::{graph_dto, health_dto, CodeEventDto, GraphDto, HealthDto, SettingsDto, TreeDiffDto, TreeDto};
use memcore_core::backfill::backfill;
use memcore_core::graph::build_graph;
use memcore_core::health::{health, is_local_disk};
use memcore_core::events::{classify_brain, classify_hook, is_memory_path, norm_path, MemEvent, MemEventKind};
use memcore_core::memory::{parse_memory, Memory};
use memcore_core::sessions::Sessions;
use memcore_core::spine::SpineOrder;
use memcore_core::stats::Journal;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BRAIN_PORT: u16 = 3333;
pub const DEFAULT_RECEIVER_PORT: u16 = 3535;
const DEBOUNCE: Duration = Duration::from_millis(300);
const DEBOUNCE_MAX: Duration = Duration::from_secs(2);
const BRAIN_RETRY: Duration = Duration::from_secs(3);
/// A watcher `Write` this close to a brain `Write` on the same file is the same write.
const WRITE_DEDUP_MS: i64 = 5_000;
const MAX_HOOK_BODY: u64 = 1 << 20;
/// At most one live-triggered `mem://graph` per second.
const GRAPH_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// How often the active-session list is compared with the last emitted graph (30-min expiry).
const SESSION_TICK: Duration = Duration::from_secs(60);

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn log(msg: &str) {
    eprintln!("[memcore] {msg}");
}

// ---------------------------------------------------------------- paths

#[derive(Debug, Clone)]
pub struct Paths {
    pub projects: PathBuf,
    pub settings: PathBuf,
    pub data: PathBuf,
    pub hook_exe: PathBuf,
    pub port: u16,
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Windows: `%LOCALAPPDATA%\MemoryCore`. Elsewhere: `$XDG_DATA_HOME/MemoryCore`, by default
/// `~/.local/share/MemoryCore`.
fn default_data_dir(home: &Path) -> PathBuf {
    if cfg!(windows) {
        env_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData").join("Local")).join("MemoryCore")
    } else {
        env_path("XDG_DATA_HOME")
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local").join("share"))
            .join("MemoryCore")
    }
}

const HOOK_EXE_NAME: &str = if cfg!(windows) { "memcore-hook.exe" } else { "memcore-hook" };

/// Where the relay binary lives: next to the app exe (dev/target layout), else in the Tauri
/// resource directory (installed layout, also under `resources/`). Falls back to the exe-dir
/// path so that error messages name a sensible location when nothing exists.
pub fn resolve_hook_exe(exe_dir: Option<&Path>, resource_dir: Option<&Path>) -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = exe_dir {
        candidates.push(d.join(HOOK_EXE_NAME));
    }
    if let Some(d) = resource_dir {
        candidates.push(d.join(HOOK_EXE_NAME));
        candidates.push(d.join("resources").join(HOOK_EXE_NAME));
    }
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| candidates.into_iter().next())
        .unwrap_or_else(|| PathBuf::from(HOOK_EXE_NAME))
}

impl Paths {
    /// `MEMCORE_PROJECTS`, `MEMCORE_SETTINGS`, `MEMCORE_DATA`, `MEMCORE_PORT` override the defaults.
    pub fn from_env() -> Paths {
        let home = env_path("USERPROFILE").or_else(|| env_path("HOME")).unwrap_or_default();
        let claude = home.join(".claude");
        let data = env_path("MEMCORE_DATA").unwrap_or_else(|| default_data_dir(&home));
        let hook_exe = resolve_hook_exe(
            std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).as_deref(),
            None,
        );
        let port = std::env::var("MEMCORE_PORT")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(DEFAULT_RECEIVER_PORT);
        Paths {
            projects: env_path("MEMCORE_PROJECTS").unwrap_or_else(|| claude.join("projects")),
            settings: env_path("MEMCORE_SETTINGS").unwrap_or_else(|| claude.join("settings.json")),
            data,
            hook_exe,
            port,
        }
    }

    /// Re-resolve `hook_exe` once the Tauri resource directory is known (installed layout).
    pub fn with_resource_dir(mut self, resource_dir: Option<&Path>) -> Paths {
        let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
        self.hook_exe = resolve_hook_exe(exe_dir.as_deref(), resource_dir);
        self
    }

    /// `~/.claude/CLAUDE.md`, i.e. next to the projects dir.
    pub fn home_claude_md(&self) -> Option<PathBuf> {
        self.projects.parent().map(|d| d.join("CLAUDE.md"))
    }

    pub fn backups(&self) -> PathBuf {
        self.data.join("backups")
    }
}

// ---------------------------------------------------------------- memory cache

pub struct CachedMemory {
    pub mem: Memory,
    text: String,
    pub mtime_ms: Option<i64>,
    /// Shown as-is (lossy) after its retry failed, with no earlier valid version: its first
    /// valid read is still its creation.
    forced_new: bool,
}

/// Outcome of re-reading one memory file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSync {
    /// Not a memory path, or content identical.
    Unchanged,
    Changed(MemEventKind),
    /// Half-written or unreadable: the previous version (if any) is kept. Worth one retry.
    Kept,
}

/// `path -> last valid Memory`. A half-written or unreadable file keeps its previous version.
#[derive(Default)]
pub struct MemCache {
    entries: BTreeMap<String, CachedMemory>,
}

enum FileRead {
    Missing,
    Invalid,
    Valid(String, Option<i64>),
}

/// A file is complete unless it is empty or opens a frontmatter it never closes.
fn is_complete(text: &str) -> bool {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    if t.trim().is_empty() {
        return false;
    }
    match t.strip_prefix("---\n") {
        None => true,
        Some(rest) => rest.starts_with("---") || rest.lines().any(|l| l.trim_end() == "---"),
    }
}

fn read_memory_file(path: &Path) -> FileRead {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return FileRead::Missing,
        Err(_) => return FileRead::Invalid,
    };
    if !meta.is_file() {
        return FileRead::Missing;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) if is_complete(&text) => FileRead::Valid(text, mtime),
            _ => FileRead::Invalid,
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => FileRead::Missing,
        Err(_) => FileRead::Invalid,
    }
}

fn slug_of(path: &Path) -> String {
    path.parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Every `<projects>/<slug>/memory/*.md`.
fn list_memory_files(projects: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(projects) else { return out };
    for dir in dirs.flatten() {
        let Ok(files) = std::fs::read_dir(dir.path().join("memory")) else { continue };
        for f in files.flatten() {
            let p = f.path();
            if p.is_file() && is_memory_path(&p.to_string_lossy(), projects) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

impl MemCache {
    /// At startup there is no retry: a file unreadable now is shown as it is.
    pub fn load(projects: &Path) -> MemCache {
        let mut c = MemCache::default();
        for p in c.sync_all(projects).kept {
            c.force_file(&p, projects);
        }
        c
    }

    /// Re-reads one file.
    pub fn sync_file(&mut self, path: &Path, projects: &Path) -> FileSync {
        if !is_memory_path(&path.to_string_lossy(), projects) {
            return FileSync::Unchanged;
        }
        let key = norm_path(&path.to_string_lossy());
        match read_memory_file(path) {
            FileRead::Missing => match self.entries.remove(&key) {
                Some(_) => FileSync::Changed(MemEventKind::Delete),
                None => FileSync::Unchanged,
            },
            FileRead::Invalid => FileSync::Kept,
            FileRead::Valid(text, mtime_ms) => {
                let kind = match self.entries.get_mut(&key) {
                    Some(e) if e.text == text && !e.forced_new => {
                        e.mtime_ms = mtime_ms;
                        return FileSync::Unchanged;
                    }
                    Some(e) if e.forced_new => MemEventKind::Create,
                    Some(_) => MemEventKind::Write,
                    None => MemEventKind::Create,
                };
                let mem = parse_memory(path, &slug_of(path), &text);
                self.entries.insert(key, CachedMemory { mem, text, mtime_ms, forced_new: false });
                FileSync::Changed(kind)
            }
        }
    }

    /// Last resort for a file still unreadable after its retry (empty, not UTF-8, frontmatter
    /// never closed): shown as it is, lossy, as an untyped node rather than hidden.
    /// Returns true if the cache changed.
    pub fn force_file(&mut self, path: &Path, projects: &Path) -> bool {
        if !is_memory_path(&path.to_string_lossy(), projects) {
            return false;
        }
        let Ok(bytes) = std::fs::read(path) else { return false };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let key = norm_path(&path.to_string_lossy());
        let previous = self.entries.get(&key);
        if previous.is_some_and(|e| e.text == text) {
            return false;
        }
        let forced_new = previous.is_none_or(|e| e.forced_new);
        let mtime_ms = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        let mem = parse_memory(path, &slug_of(path), &text);
        self.entries.insert(key, CachedMemory { mem, text, mtime_ms, forced_new });
        true
    }

    /// Re-reads the given files: (changes, files kept at their previous version).
    pub fn sync_files(&mut self, paths: impl IntoIterator<Item = PathBuf>, projects: &Path) -> SyncOutcome {
        let mut out = SyncOutcome::default();
        for p in paths {
            match self.sync_file(&p, projects) {
                FileSync::Changed(k) => out.changes.push((k, p)),
                FileSync::Kept => out.kept.push(p),
                FileSync::Unchanged => {}
            }
        }
        out
    }

    /// Full resync against the disk (new, changed and vanished files).
    pub fn sync_all(&mut self, projects: &Path) -> SyncOutcome {
        let mut paths = list_memory_files(projects);
        let on_disk: BTreeSet<String> = paths.iter().map(|p| norm_path(&p.to_string_lossy())).collect();
        paths.extend(
            self.entries
                .iter()
                .filter(|(k, _)| !on_disk.contains(*k))
                .map(|(_, e)| e.mem.path.clone()),
        );
        self.sync_files(paths, projects)
    }

    pub fn memories(&self) -> Vec<Memory> {
        self.entries.values().map(|e| e.mem.clone()).collect()
    }

    pub fn get(&self, path: &str) -> Option<&CachedMemory> {
        self.entries.get(&norm_path(path))
    }
}

#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub changes: Vec<(MemEventKind, PathBuf)>,
    pub kept: Vec<PathBuf>,
}

// ---------------------------------------------------------------- core state

pub struct Core {
    pub paths: Paths,
    pub cache: MemCache,
    pub journal: Journal,
    pub sessions: Sessions,
    pub settings: SettingsDto,
    pub brain_online: bool,
    /// Last vertebra order given to the graph (kept for an hour by `spine_order`).
    pub spine: Mutex<Option<SpineOrder>>,
    /// Brain `Write` events by normalized path -> local reception time.
    recent_writes: HashMap<String, i64>,
    /// Watcher `Create` events by normalized path -> local reception time.
    recent_creates: HashMap<String, i64>,
}

const BACKFILL_MARKER: &str = "backfill.done";

impl Core {
    /// Returns the core and whether a backfill has never completed (auto backfill wanted).
    pub fn open(paths: Paths) -> io::Result<(Core, bool)> {
        std::fs::create_dir_all(&paths.data)?;
        let needs_backfill = !paths.data.join(BACKFILL_MARKER).exists();
        let journal = Journal::open(&paths.data)?;
        let settings = SettingsDto::load(&paths.data);
        let cache = MemCache::load(&paths.projects);
        Ok((
            Core {
                paths,
                cache,
                journal,
                sessions: Sessions::default(),
                settings,
                brain_online: false,
                spine: Mutex::new(None),
                recent_writes: HashMap::new(),
                recent_creates: HashMap::new(),
            },
            needs_backfill,
        ))
    }

    /// Updates sessions, journals the events and returns those to emit (newly journaled,
    /// plus duplicates of one write kept only for the live flash).
    /// `SessionStart` also yields a `Recall` on the project's `MEMORY.md`.
    pub fn ingest(&mut self, evs: Vec<MemEvent>) -> Vec<MemEvent> {
        let mut out = Vec::new();
        for e in evs {
            let mut batch = vec![e];
            if let Some(r) = self.session_start_recall(&batch[0]) {
                batch.push(r);
            }
            for e in batch {
                if let Some(sid) = &e.session {
                    if e.kind == MemEventKind::SessionEnd {
                        self.sessions.end(sid);
                    } else {
                        self.sessions.touch(sid, e.ts_ms);
                    }
                }
                if !self.should_journal(&e) {
                    out.push(e);
                    continue;
                }
                match self.journal.append(std::slice::from_ref(&e)) {
                    // Resume/compact replays SessionStart: MEMORY.md still flashes, journaled once.
                    Ok(0) if is_session_start_recall(&e) => out.push(e),
                    Ok(0) => {}
                    Ok(_) => out.push(e),
                    Err(err) => {
                        log(&format!("journal indisponible : {err}"));
                        out.push(e);
                    }
                }
            }
        }
        out
    }

    /// A new memory is seen twice (brain `Write` + watcher `Create`): journal only the first.
    fn should_journal(&mut self, e: &MemEvent) -> bool {
        let Some(p) = &e.path else { return true };
        let now = now_ms();
        self.recent_writes.retain(|_, t| now - *t <= WRITE_DEDUP_MS);
        self.recent_creates.retain(|_, t| now - *t <= WRITE_DEDUP_MS);
        let key = norm_path(&p.to_string_lossy());
        let from_watcher = e.tool_use_id.is_none() && e.session.is_none();
        match e.kind {
            // A pair (brain Write + watcher Create) is one write: once matched, the Create is
            // consumed, so a later Edit within the window still counts.
            MemEventKind::Write if e.tool_use_id.is_some() => {
                let dup = self.recent_creates.remove(&key).is_some();
                self.recent_writes.insert(key, now);
                !dup
            }
            MemEventKind::Create if from_watcher => {
                let dup = self.recent_writes.contains_key(&key);
                if !dup {
                    self.recent_creates.insert(key, now);
                }
                !dup
            }
            _ => true,
        }
    }

    fn session_start_recall(&self, e: &MemEvent) -> Option<MemEvent> {
        if e.kind != MemEventKind::SessionStart {
            return None;
        }
        let sid = e.session.as_ref()?;
        let cwd = e.path.as_ref()?.to_string_lossy().into_owned();
        let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let index = self.paths.projects.join(slug).join("memory").join("MEMORY.md");
        index.is_file().then(|| MemEvent {
            kind: MemEventKind::Recall,
            path: Some(index),
            session: Some(sid.clone()),
            ts_ms: e.ts_ms,
            tool_use_id: Some(format!("{SESSION_START_TUID}{sid}")),
            detail: None,
        })
    }

    /// File changes -> events, minus watcher `Write`s already reported by the brain.
    fn file_events(&mut self, changes: Vec<(MemEventKind, PathBuf)>) -> Vec<MemEvent> {
        let now = now_ms();
        self.recent_writes.retain(|_, t| now - *t <= WRITE_DEDUP_MS);
        changes
            .into_iter()
            .filter(|(k, p)| {
                !(*k == MemEventKind::Write && self.recent_writes.contains_key(&norm_path(&p.to_string_lossy())))
            })
            .map(|(kind, p)| MemEvent { kind, path: Some(p), session: None, ts_ms: now, tool_use_id: None, detail: None })
            .collect()
    }
}

const SESSION_START_TUID: &str = "sessionstart:";

fn is_session_start_recall(e: &MemEvent) -> bool {
    e.kind == MemEventKind::Recall && e.tool_use_id.as_deref().is_some_and(|t| t.starts_with(SESSION_START_TUID))
}

// ---------------------------------------------------------------- emission

pub trait Emit: Send + Sync + 'static {
    fn graph(&self, g: &GraphDto);
    fn event(&self, e: &MemEvent);
    fn brain(&self, online: bool);
    fn health(&self, h: &HealthDto);
    fn tree(&self, t: &TreeDto);
    fn tree_diff(&self, d: &TreeDiffDto);
    fn code(&self, c: &CodeEventDto);
    /// `mem://scan`: the brain's project figures, for the "Code & memory" panel.
    fn scan(&self, _s: &memcore_core::codescan::CodeScan) {}
    /// `mem://settings`: the settings after a change (also when the file was edited by the CLI).
    fn settings(&self, _s: &SettingsDto) {}
}

/// Forwards every emission to each of its emitters (the app windows, the browser-mode clients).
pub struct MultiEmit(pub Vec<Arc<dyn Emit>>);

impl Emit for MultiEmit {
    fn graph(&self, g: &GraphDto) {
        self.0.iter().for_each(|e| e.graph(g));
    }
    fn event(&self, ev: &MemEvent) {
        self.0.iter().for_each(|e| e.event(ev));
    }
    fn brain(&self, online: bool) {
        self.0.iter().for_each(|e| e.brain(online));
    }
    fn health(&self, h: &HealthDto) {
        self.0.iter().for_each(|e| e.health(h));
    }
    fn tree(&self, t: &TreeDto) {
        self.0.iter().for_each(|e| e.tree(t));
    }
    fn tree_diff(&self, d: &TreeDiffDto) {
        self.0.iter().for_each(|e| e.tree_diff(d));
    }
    fn code(&self, c: &CodeEventDto) {
        self.0.iter().for_each(|e| e.code(c));
    }
    fn scan(&self, s: &memcore_core::codescan::CodeScan) {
        self.0.iter().for_each(|e| e.scan(s));
    }
    fn settings(&self, s: &SettingsDto) {
        self.0.iter().for_each(|e| e.settings(s));
    }
}

/// What the `start_graph_emitter` thread still has to send.
#[derive(Default)]
struct Pending {
    graph: bool,
    /// Set by every `mem://graph`: a `mem://health` follows it.
    health: bool,
}

/// Pending `mem://graph` / `mem://health` requests, served by the `start_graph_emitter` thread.
#[derive(Default)]
struct GraphRequest {
    pending: Mutex<Pending>,
    cv: Condvar,
}

impl GraphRequest {
    fn set(&self, f: impl FnOnce(&mut Pending)) {
        f(&mut self.pending.lock().unwrap_or_else(|p| p.into_inner()));
        self.cv.notify_one();
    }
}

// ---------------------------------------------------------------- health

/// `GetDriveTypeW` on `X:\`: fixed or removable only. Mapped network drives
/// (`DRIVE_REMOTE`), CD-ROM, RAM disks and unknown drives are not local.
#[cfg(windows)]
pub fn drive_is_local(d: char) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    if !d.is_ascii_alphabetic() {
        return false;
    }
    let root: Vec<u16> = format!("{}:\\", d.to_ascii_uppercase()).encode_utf16().chain([0]).collect();
    // SAFETY: `root` is a valid NUL-terminated UTF-16 string that outlives the call.
    let t = unsafe { GetDriveTypeW(root.as_ptr()) };
    matches!(t, DRIVE_FIXED | DRIVE_REMOVABLE)
}

/// Unix: there are no drive letters; `is_local_disk` asks about `/` for any absolute path.
#[cfg(not(windows))]
pub fn drive_is_local(d: char) -> bool {
    d == '/'
}

/// "Missing paths" check: `None` (not checked) for anything that is not a plain path on a
/// local drive — decided lexically and by drive type before any filesystem call, so a UNC path
/// or a mapped network drive never causes SMB traffic.
pub fn health_path_exists(p: &Path, drive_is_local: impl Fn(char) -> bool) -> Option<bool> {
    if !is_local_disk(p, drive_is_local) {
        return None;
    }
    p.try_exists().ok()
}

/// Shared handle used by the sources and the commands.
#[derive(Clone)]
pub struct Live {
    core: Arc<Mutex<Core>>,
    emit: Arc<dyn Emit>,
    request: Arc<GraphRequest>,
    /// Active sessions of the last emitted graph.
    shown_sessions: Arc<Mutex<Vec<String>>>,
    /// Code tree of the overview (own lock: never the core lock during filesystem work).
    pub code: Arc<CodeSet>,
    /// Last complete project scan received from the brain (`pstats`).
    brain_scan: Arc<Mutex<Option<memcore_core::codescan::CodeScan>>>,
    /// Last scan this app made itself (brain offline), with when it finished.
    local_scan: Arc<Mutex<HashMap<String, (Instant, memcore_core::codescan::CodeScan)>>>,
    /// Browser-mode event clients: every emission also goes to them (nothing to do while empty).
    pub web: Arc<crate::web::SseHub>,
}

impl Live {
    /// `emit` (the app windows) plus the browser-mode clients, through one `MultiEmit`.
    pub fn new(core: Core, emit: Arc<dyn Emit>) -> Live {
        let web = Arc::new(crate::web::SseHub::default());
        let emit: Arc<dyn Emit> = Arc::new(MultiEmit(vec![emit, Arc::new(crate::web::WebEmit(web.clone()))]));
        let (roots, notices) = normalize_roots(&core.settings.code_roots);
        for n in &notices {
            log(n);
        }
        let code = Arc::new(CodeSet::new(emit.clone(), roots, drive_is_local));
        Live {
            code,
            core: Arc::new(Mutex::new(core)),
            emit,
            request: Arc::default(),
            shown_sessions: Arc::default(),
            brain_scan: Arc::default(),
            local_scan: Arc::default(),
            web,
        }
    }

    /// Figures of the "Code & memory" panel for the code roots: the brain's when exactly one root is
    /// kept and the brain scanned it, otherwise this app's own walk of each root that passes
    /// `check_root` (reused 5 minutes per root), merged. Blocking: call off the main thread.
    pub fn code_scan(&self) -> Option<memcore_core::codescan::CodeScan> {
        use memcore_core::codescan::{merge_scans, scan_root};
        let roots: Vec<String> = self
            .code
            .roots()
            .iter()
            .filter(|r| crate::code::check_root(r, drive_is_local).is_ok())
            .map(|r| r.to_string_lossy().into_owned())
            .collect();
        if roots.is_empty() {
            return None;
        }
        if let [only] = roots.as_slice() {
            let same = |r: &str| norm_root(r) == norm_root(only);
            if let Some(b) = self.brain_scan.lock().unwrap_or_else(|p| p.into_inner()).clone().filter(|b| same(&b.root)) {
                return Some(b);
            }
        }
        let mut scans = Vec::new();
        for root in &roots {
            let key = norm_root(root);
            let cached = self
                .local_scan
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&key)
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(300))
                .map(|(_, s)| s.clone());
            let s = match cached {
                Some(s) => s,
                None => {
                    let Some(s) = scan_root(Path::new(root), &|| false) else { continue };
                    self.local_scan.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (Instant::now(), s.clone()));
                    s
                }
            };
            scans.push(s);
        }
        match scans.len() {
            0 => None,
            1 => Some(scans.remove(0)),
            _ => Some(merge_scans(&scans)),
        }
    }

    /// Re-reads `settings.json`, applies the code roots when they changed (`CodeSet::replace`) and emits
    /// `mem://settings`. Returns the notices of the roots dropped by `normalize_roots`.
    pub fn reload_settings(&self) -> Vec<String> {
        let settings = {
            let mut core = self.lock();
            let s = SettingsDto::load(&core.paths.data);
            core.settings = s.clone();
            s
        };
        let (roots, notices) = normalize_roots(&settings.code_roots);
        for n in &notices {
            log(n);
        }
        if roots != self.code.roots() {
            self.code.replace(roots);
        }
        self.emit.settings(&settings);
        notices
    }

    pub fn tree(&self) -> TreeDto {
        self.code.dto()
    }

    /// One brain message: memory events exactly as before (`classify_brain`), plus a
    /// `mem://code` for every `event` of phase `pre`.
    pub fn on_brain(&self, v: &Value, projects: &Path) {
        if let Some(e) = classify_brain(v, projects) {
            self.push_events(vec![e]);
        }
        if let Some(c) = self.code.code_event(v) {
            self.emit.code(&c);
        }
        let stats = match v.get("kind").and_then(Value::as_str) {
            Some("pstats") => v.get("stats"),
            Some("hello") => v.get("pstats"),
            _ => None,
        };
        if let Some(s) = stats.and_then(memcore_core::codescan::from_brain) {
            *self.brain_scan.lock().unwrap_or_else(|p| p.into_inner()) = Some(s.clone());
            self.emit.scan(&s);
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn graph(&self) -> GraphDto {
        graph_dto(&self.lock(), now_ms())
    }

    pub fn emit_graph(&self) {
        let g = self.graph();
        self.emit_graph_dto(&g);
    }

    fn emit_graph_dto(&self, g: &GraphDto) {
        *self.shown_sessions.lock().unwrap_or_else(|p| p.into_inner()) = g.sessions.clone();
        self.emit.graph(g);
        self.request.set(|p| p.health = true);
    }

    /// Asks the emitter thread for a `mem://graph` (coalesced, at most one per second).
    pub fn request_graph(&self) {
        self.request.set(|p| p.graph = true);
    }

    /// Health report. The core lock is only held to copy what is needed: the path checks run
    /// after it is released. Blocking (disk): call off the UI thread.
    pub fn health(&self) -> HealthDto {
        let (graph, stats, start, mtimes) = {
            let core = self.lock();
            let mems = core.cache.memories();
            let mtimes: HashMap<String, i64> = mems
                .iter()
                .filter_map(|m| {
                    let id = m.path.to_string_lossy();
                    core.cache.get(&id).and_then(|c| c.mtime_ms).map(|t| (norm_path(&id), t))
                })
                .collect();
            let start = core.journal.events().iter().map(|e| e.ts_ms).min();
            (build_graph(mems), core.journal.aggregate(), start, mtimes)
        };
        // One `GetDriveTypeW` per drive letter and report.
        let drives = std::cell::RefCell::new(HashMap::<char, bool>::new());
        let local = |d: char| *drives.borrow_mut().entry(d).or_insert_with(|| drive_is_local(d));
        let report = health(
            &graph,
            &stats,
            start,
            now_ms(),
            |p| mtimes.get(&norm_path(&p.to_string_lossy())).copied(),
            |p| health_path_exists(p, local),
        );
        health_dto(&report, &graph.nodes)
    }

    fn emit_health(&self) {
        let h = self.health();
        self.emit.health(&h);
    }

    /// True when the active sessions at `now` differ from those of the last emitted graph.
    pub fn sessions_changed(&self, now: i64) -> bool {
        let active = self.lock().sessions.active(now);
        active != *self.shown_sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Journal then emit live events. A recall, a write or a `CLAUDE.md` load (sizes, glow,
    /// ring) or a change of the active sessions (satellites) also asks for a new graph.
    pub fn push_events(&self, evs: Vec<MemEvent>) {
        let added = self.lock().ingest(evs);
        for e in &added {
            self.emit.event(e);
        }
        let reshapes = added
            .iter()
            .any(|e| matches!(e.kind, MemEventKind::Recall | MemEventKind::Write | MemEventKind::ClaudeMdLoad));
        if reshapes || self.sessions_changed(now_ms()) {
            self.request_graph();
        }
    }

    /// Shows files still unreadable after their retry (see `MemCache::force_file`).
    /// Nothing is journaled; the graph is emitted if the map changed.
    pub fn force_files(&self, paths: &[PathBuf]) {
        let graph = {
            let mut core = self.lock();
            let projects = core.paths.projects.clone();
            let mut changed = false;
            for p in paths {
                changed |= core.cache.force_file(p, &projects);
            }
            if !changed {
                return;
            }
            graph_dto(&core, now_ms())
        };
        self.emit_graph_dto(&graph);
    }

    /// Re-reads the given files (or everything when `full`), journals and emits the changes.
    /// Returns the files kept at their previous version (half-written or locked).
    pub fn files_changed(&self, paths: &BTreeSet<PathBuf>, full: bool) -> Vec<PathBuf> {
        let (added, graph, kept) = {
            let mut core = self.lock();
            let projects = core.paths.projects.clone();
            let outcome = if full {
                core.cache.sync_all(&projects)
            } else {
                core.cache.sync_files(paths.iter().cloned(), &projects)
            };
            if outcome.changes.is_empty() {
                return outcome.kept;
            }
            let evs = core.file_events(outcome.changes);
            let added = core.ingest(evs);
            (added, graph_dto(&core, now_ms()), outcome.kept)
        };
        for e in &added {
            self.emit.event(e);
        }
        self.emit_graph_dto(&graph);
        kept
    }

    pub fn set_brain(&self, online: bool) {
        let changed = {
            let mut core = self.lock();
            std::mem::replace(&mut core.brain_online, online) != online
        };
        if changed {
            log(if online { "brain online" } else { "brain offline" });
            self.emit.brain(online);
        }
    }

    /// Runs the transcript backfill (blocking: call off the UI thread). Returns events added.
    /// Writes `<data>/backfill.done` once the events are journaled.
    pub fn backfill_now(&self) -> usize {
        let projects = self.lock().paths.projects.clone();
        let (evs, metas) = backfill(&projects);
        let added = {
            let mut core = self.lock();
            for m in &metas {
                core.sessions.touch(&m.id, m.last_ts);
            }
            match core.journal.append(&evs) {
                Ok(n) => {
                    if let Err(e) = std::fs::write(core.paths.data.join(BACKFILL_MARKER), b"") {
                        log(&format!("catch-up marker not written: {e}"));
                    }
                    n
                }
                Err(e) => {
                    log(&format!("catch-up not logged: {e}"));
                    0
                }
            }
        };
        log(&format!("catch-up: {added} event(s) added"));
        self.emit_graph();
        added
    }
}

// ---------------------------------------------------------------- graph emitter

/// One thread: serves `request_graph` (then waits `GRAPH_MIN_INTERVAL`, so requests made
/// meanwhile are coalesced) and, every `SESSION_TICK`, re-emits when sessions expired.
/// Every `mem://graph` (sent here or elsewhere) is followed by a `mem://health` computed
/// here, off the UI thread, at the same rate.
pub fn start_graph_emitter(live: Live) {
    let spawned = std::thread::Builder::new().name("memcore-graph".into()).spawn(move || {
        let mut next_tick = Instant::now() + SESSION_TICK;
        loop {
            let (mut due, health_due) = {
                let pending = live.request.pending.lock().unwrap_or_else(|p| p.into_inner());
                let wait = next_tick.saturating_duration_since(Instant::now());
                let (mut pending, _) = live
                    .request
                    .cv
                    .wait_timeout_while(pending, wait, |p| !p.graph && !p.health)
                    .unwrap_or_else(|p| p.into_inner());
                (std::mem::take(&mut pending.graph), pending.health)
            };
            if Instant::now() >= next_tick {
                next_tick = Instant::now() + SESSION_TICK;
                due |= live.sessions_changed(now_ms());
            }
            if due {
                live.emit_graph();
            }
            if due || health_due {
                live.request.set(|p| p.health = false);
                live.emit_health();
                std::thread::sleep(GRAPH_MIN_INTERVAL);
            }
        }
    });
    if let Err(e) = spawned {
        log(&format!("live map update unavailable: {e}"));
    }
}

// ---------------------------------------------------------------- watcher

#[derive(Default)]
struct Batch {
    paths: BTreeSet<PathBuf>,
    full: bool,
}

impl Batch {
    /// Adds a notify event; returns true if it concerns memories (restarts the quiet window).
    fn take(&mut self, r: notify::Result<notify::Event>, projects: &Path) -> bool {
        let ev = match r {
            Ok(ev) => ev,
            Err(_) => {
                self.full = true;
                return true;
            }
        };
        let mut relevant = false;
        if ev.need_rescan() {
            self.full = true;
            relevant = true;
        }
        for p in ev.paths {
            match classify_watch_path(&p, projects) {
                WatchPath::Memory => {
                    self.paths.insert(p);
                    relevant = true;
                }
                WatchPath::Dir => {
                    self.full = true;
                    relevant = true;
                }
                WatchPath::Other => {}
            }
        }
        relevant
    }

    fn is_empty(&self) -> bool {
        !self.full && self.paths.is_empty()
    }
}

/// Waits until 300 ms without memory events (transcript noise does not extend it), at most 2 s.
/// Returns false when the channel is closed.
fn collect_window(rx: &mpsc::Receiver<notify::Result<notify::Event>>, batch: &mut Batch, projects: &Path) -> bool {
    let hard = Instant::now() + DEBOUNCE_MAX;
    let mut quiet_until = Instant::now() + DEBOUNCE;
    loop {
        let deadline = quiet_until.min(hard);
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(r) => {
                if batch.take(r, projects) {
                    quiet_until = Instant::now() + DEBOUNCE;
                }
            }
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

/// Starts the recursive watcher with a 300 ms debounce. The watcher lives in its thread.
/// A file kept at its previous version (half-written, locked) is re-read once 300 ms later;
/// still unreadable then, it is shown as it is (`Live::force_files`).
pub fn start_watcher(live: Live) -> notify::Result<()> {
    use notify::{RecursiveMode, Watcher};
    let projects = live.lock().paths.projects.clone();
    let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(&projects, RecursiveMode::Recursive)?;
    std::thread::Builder::new().name("memcore-watcher".into()).spawn(move || {
        let _watcher = watcher;
        let mut retry: BTreeSet<PathBuf> = BTreeSet::new();
        let mut retry_at = Instant::now();
        loop {
            let mut batch = Batch::default();
            let got = if retry.is_empty() {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(retry_at.saturating_duration_since(Instant::now()))
            };
            match got {
                Ok(r) => {
                    if batch.take(r, &projects) && !collect_window(&rx, &mut batch, &projects) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let due = !retry.is_empty() && Instant::now() >= retry_at;
            if batch.is_empty() && !due {
                continue;
            }
            let retried = if due { std::mem::take(&mut retry) } else { BTreeSet::new() };
            batch.paths.extend(retried.iter().cloned());
            let (failed_again, kept): (Vec<PathBuf>, Vec<PathBuf>) =
                live.files_changed(&batch.paths, batch.full).into_iter().partition(|p| retried.contains(p));
            if !failed_again.is_empty() {
                live.force_files(&failed_again);
            }
            if !kept.is_empty() {
                retry.extend(kept);
                retry_at = Instant::now() + DEBOUNCE;
            }
        }
    })?;
    Ok(())
}

enum WatchPath {
    Memory,
    /// A project or `memory` directory itself: resync everything.
    Dir,
    Other,
}

fn classify_watch_path(p: &Path, projects: &Path) -> WatchPath {
    let s = p.to_string_lossy();
    if is_memory_path(&s, projects) {
        return WatchPath::Memory;
    }
    let base = norm_path(&projects.to_string_lossy());
    let n = norm_path(&s);
    let Some(rest) = n.strip_prefix(base.trim_end_matches('/')).and_then(|r| r.strip_prefix('/')) else {
        return WatchPath::Other;
    };
    let parts: Vec<&str> = rest.split('/').filter(|x| !x.is_empty()).collect();
    match parts.as_slice() {
        [_] | [_, "memory"] => WatchPath::Dir,
        _ => WatchPath::Other,
    }
}

// ---------------------------------------------------------------- brain client

/// Connects to the brain WebSocket (no `Origin` header), reports status changes,
/// forwards JSON messages, retries every `retry` until `stop` is set.
pub fn run_brain(
    addr: SocketAddr,
    retry: Duration,
    stop: Arc<AtomicBool>,
    mut on_status: impl FnMut(bool),
    mut on_msg: impl FnMut(&Value),
) {
    use tungstenite::{Error as WsError, Message};
    let mut online: Option<bool> = None;
    let mut set = |v: bool, online: &mut Option<bool>| {
        if *online != Some(v) {
            *online = Some(v);
            on_status(v);
        }
    };
    while !stop.load(Ordering::Relaxed) {
        if let Some(mut ws) = brain_connect(addr) {
            set(true, &mut online);
            while !stop.load(Ordering::Relaxed) {
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                            on_msg(&v);
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(WsError::Io(e))
                        if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
            let _ = ws.close(None);
        }
        set(false, &mut online);
        let until = Instant::now() + retry;
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn brain_connect(addr: SocketAddr) -> Option<tungstenite::WebSocket<TcpStream>> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let (ws, _) = tungstenite::client::client(format!("ws://{addr}/"), stream).ok()?;
    // Short read timeout from now on, so `stop` is checked regularly.
    ws.get_ref().set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    Some(ws)
}

pub fn start_brain(live: Live) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, BRAIN_PORT));
    let projects = live.lock().paths.projects.clone();
    let status = live.clone();
    let _ = std::thread::Builder::new().name("memcore-brain".into()).spawn(move || {
        run_brain(
            addr,
            BRAIN_RETRY,
            Arc::new(AtomicBool::new(false)),
            |on| status.set_brain(on),
            |v| live.on_brain(v, &projects),
        )
    });
}

// ---------------------------------------------------------------- hook receiver

/// Most hook requests handled at once; beyond that the receiver answers 503.
const MAX_IN_FLIGHT: usize = 8;

/// Listens on `addr` (`127.0.0.1:<port>`; port 0 = ephemeral). Returns the bound port.
/// Each request is handled on its own short-lived thread, so a client that stalls
/// while sending its body never blocks the receiver.
pub fn start_receiver(addr: SocketAddr, live: Live) -> io::Result<u16> {
    let server = tiny_http::Server::http(addr).map_err(io::Error::other)?;
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(addr.port());
    let in_flight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    std::thread::Builder::new().name("memcore-receiver".into()).spawn(move || {
        for req in server.incoming_requests() {
            if in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
                in_flight.fetch_sub(1, Ordering::SeqCst);
                let _ = req.respond(tiny_http::Response::empty(503));
                continue;
            }
            let (live, slot) = (live.clone(), in_flight.clone());
            let spawned = std::thread::Builder::new().name("memcore-hook-req".into()).spawn(move || {
                handle_hook(req, &live, port);
                slot.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                // The closure (and its request) was dropped: release its slot.
                in_flight.fetch_sub(1, Ordering::SeqCst);
                log("hook request ignored: thread unavailable");
            }
        }
    })?;
    Ok(port)
}

fn header<'a>(req: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// Status for a request before its body is read. Browser pages cannot reach the
/// receiver: they send an `Origin`, a foreign `Host` (DNS rebinding), or a
/// "simple" content type (a JSON one forces a preflight that is never answered).
fn hook_precheck(req: &tiny_http::Request, port: u16) -> Option<u16> {
    if !matches!(req.url(), "/hook" | "/reload-settings") {
        return Some(404);
    }
    if *req.method() != tiny_http::Method::Post {
        return Some(405);
    }
    if header(req, "Origin").is_some() {
        return Some(403);
    }
    let host_ok = header(req, "Host").is_some_and(|h| {
        let h = h.trim().to_ascii_lowercase();
        h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}")
    });
    if !host_ok {
        return Some(403);
    }
    let json = header(req, "Content-Type").is_some_and(|c| c.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Some(415);
    }
    None
}

fn handle_hook(mut req: tiny_http::Request, live: &Live, port: u16) {
    let status = match hook_precheck(&req, port) {
        Some(s) => s,
        None if req.url() == "/reload-settings" => {
            live.reload_settings();
            204
        }
        None => {
            let mut body = Vec::new();
            match req.as_reader().take(MAX_HOOK_BODY + 1).read_to_end(&mut body) {
                Err(_) => 400,
                Ok(n) if n as u64 > MAX_HOOK_BODY => 413,
                Ok(_) => match serde_json::from_slice::<Value>(&body) {
                    Err(_) => 400,
                    Ok(v) => {
                        if let Some(e) = classify_hook(&v) {
                            live.push_events(vec![e]);
                        }
                        204
                    }
                },
            }
        }
    };
    let _ = req.respond(tiny_http::Response::empty(status));
}

/// Starts every live source; failures are logged, the app keeps running.
pub fn start_all(live: &Live, needs_backfill: bool) {
    start_graph_emitter(live.clone());
    if let Err(e) = start_watcher(live.clone()) {
        log(&format!("memory watcher unavailable: {e}"));
    }
    start_brain(live.clone());
    live.code.start();
    let port = live.lock().paths.port;
    match start_receiver(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), live.clone()) {
        Ok(p) => log(&format!("hook receiver on 127.0.0.1:{p}")),
        Err(e) => log(&format!("hook receiver unavailable (port {port}): {e}")),
    }
    if needs_backfill {
        let l = live.clone();
        let _ = std::thread::Builder::new().name("memcore-backfill".into()).spawn(move || {
            l.backfill_now();
        });
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[derive(Default)]
    struct Rec {
        graphs: Mutex<Vec<GraphDto>>,
        events: Mutex<Vec<MemEvent>>,
        brain: Mutex<Vec<bool>>,
        healths: Mutex<Vec<HealthDto>>,
        codes: Mutex<Vec<CodeEventDto>>,
        settings: Mutex<Vec<SettingsDto>>,
    }
    impl Emit for Rec {
        fn tree(&self, _: &TreeDto) {}
        fn tree_diff(&self, _: &TreeDiffDto) {}
        fn code(&self, c: &CodeEventDto) {
            self.codes.lock().unwrap().push(c.clone());
        }
        fn settings(&self, s: &SettingsDto) {
            self.settings.lock().unwrap().push(s.clone());
        }
        fn graph(&self, g: &GraphDto) {
            self.graphs.lock().unwrap().push(g.clone());
        }
        fn health(&self, h: &HealthDto) {
            self.healths.lock().unwrap().push(h.clone());
        }
        fn event(&self, e: &MemEvent) {
            self.events.lock().unwrap().push(e.clone());
        }
        fn brain(&self, online: bool) {
            self.brain.lock().unwrap().push(online);
        }
    }

    const MEM: &str = "---\nname: alpha\ndescription: d\nmetadata:\n  type: project\n---\nbody\n";
    const MEM2: &str = "---\nname: alpha\ndescription: d2\nmetadata:\n  type: feedback\n---\nbody 2\n";

    #[test]
    fn hook_exe_resolution_order() {
        let tmp = tempfile::tempdir().unwrap();
        let exe_dir = tmp.path().join("bin");
        let res = tmp.path().join("res");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(res.join("resources")).unwrap();
        // nothing exists: falls back to the exe-dir path
        assert_eq!(resolve_hook_exe(Some(&exe_dir), Some(&res)), exe_dir.join(HOOK_EXE_NAME));
        // only under resources/
        std::fs::write(res.join("resources").join(HOOK_EXE_NAME), b"x").unwrap();
        assert_eq!(resolve_hook_exe(Some(&exe_dir), Some(&res)), res.join("resources").join(HOOK_EXE_NAME));
        // resource dir root beats resources/
        std::fs::write(res.join(HOOK_EXE_NAME), b"x").unwrap();
        assert_eq!(resolve_hook_exe(Some(&exe_dir), Some(&res)), res.join(HOOK_EXE_NAME));
        // next to the exe beats everything
        std::fs::write(exe_dir.join(HOOK_EXE_NAME), b"x").unwrap();
        assert_eq!(resolve_hook_exe(Some(&exe_dir), Some(&res)), exe_dir.join(HOOK_EXE_NAME));
        assert_eq!(resolve_hook_exe(None, None), PathBuf::from(HOOK_EXE_NAME));
    }

    fn setup() -> (tempfile::TempDir, Paths) {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        std::fs::create_dir_all(projects.join("C--Projects").join("memory")).unwrap();
        let paths = Paths {
            projects,
            settings: tmp.path().join("settings.json"),
            data: tmp.path().join("data"),
            hook_exe: tmp.path().join("memcore-hook.exe"),
            port: 0,
        };
        (tmp, paths)
    }

    fn new_live(paths: Paths) -> (Live, Arc<Rec>) {
        let rec = Arc::new(Rec::default());
        let (core, _) = Core::open(paths).unwrap();
        (Live::new(core, rec.clone()), rec)
    }

    fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        f()
    }

    // ---- watcher / cache

    #[test]
    fn half_written_memory_keeps_previous_version() {
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("alpha.md");
        std::fs::write(&file, MEM).unwrap();
        let mut cache = MemCache::load(&paths.projects);
        let key = file.to_string_lossy().into_owned();
        assert_eq!(cache.get(&key).unwrap().mem.description, "d");

        // Frontmatter opened, never closed.
        std::fs::write(&file, "---\nname: alpha\ndescr").unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Kept);
        assert_eq!(cache.get(&key).unwrap().mem.description, "d");
        // Invalid UTF-8.
        std::fs::write(&file, b"---\nname: \xff\xfe\n---\n").unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Kept);
        // Empty (truncated before rewrite).
        std::fs::write(&file, "").unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Kept);
        assert_eq!(cache.get(&key).unwrap().mem.description, "d");

        std::fs::write(&file, MEM2).unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Changed(MemEventKind::Write));
        assert_eq!(cache.get(&key).unwrap().mem.description, "d2");
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Unchanged, "unchanged content is not a write");

        std::fs::remove_file(&file).unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Changed(MemEventKind::Delete));
        assert!(cache.get(&key).is_none());
    }

    #[test]
    fn half_written_new_file_does_not_appear_until_complete() {
        let (_tmp, paths) = setup();
        let mut cache = MemCache::load(&paths.projects);
        let file = paths.projects.join("C--Projects").join("memory").join("test-memcore.md");
        std::fs::write(&file, "---\nname: test").unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Kept);
        assert!(cache.memories().is_empty());
        std::fs::write(&file, MEM).unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Changed(MemEventKind::Create));
        assert_eq!(cache.memories().len(), 1);
        // Non-memory paths are ignored.
        assert_eq!(cache.sync_file(&paths.projects.join("C--Projects").join("x.jsonl"), &paths.projects), FileSync::Unchanged);
    }

    #[test]
    fn watcher_debounces_and_updates_graph() {
        let (_tmp, paths) = setup();
        let dir = paths.projects.join("C--Projects").join("memory");
        std::fs::write(dir.join("MEMORY.md"), "- [[alpha]]\n").unwrap();
        let (live, rec) = new_live(paths);
        start_watcher(live.clone()).unwrap();
        let file = dir.join("test-memcore.md");
        let has_node = |live: &Live| live.graph().nodes.iter().any(|n| n.id.ends_with("test-memcore.md"));

        // Half-written then completed: no error. Still unreadable after its retry, it shows as
        // an untyped node (no lying map); once complete it takes its real type.
        std::fs::write(&file, "---\nname: test-memcore\ndesc").unwrap();
        let mtype = |live: &Live| {
            live.graph().nodes.iter().find(|n| n.id.ends_with("test-memcore.md")).map(|n| n.mtype.clone())
        };
        assert!(wait_until(Duration::from_secs(5), || mtype(&live).as_deref() == Some("unknown")), "shown after retry");
        let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(b"ription: x\nmetadata:\n  type: user\n---\nbody\n").unwrap();
        drop(f);
        assert!(wait_until(Duration::from_secs(5), || mtype(&live).as_deref() == Some("user")), "real type once complete");
        assert!(wait_until(Duration::from_secs(2), || rec
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == MemEventKind::Create)));
        assert!(!rec.graphs.lock().unwrap().is_empty(), "mem://graph emitted");

        std::fs::remove_file(&file).unwrap();
        assert!(wait_until(Duration::from_secs(5), || !has_node(&live)), "node disappears");
        assert!(wait_until(Duration::from_secs(2), || rec
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.kind == MemEventKind::Delete)));
    }

    #[test]
    fn watcher_write_after_brain_write_is_not_counted_twice() {
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("alpha.md");
        std::fs::write(&file, MEM).unwrap();
        let (live, _rec) = new_live(paths);
        live.push_events(vec![MemEvent {
            kind: MemEventKind::Write,
            path: Some(file.clone()),
            session: Some("s1".into()),
            ts_ms: now_ms(),
            tool_use_id: Some("toolu_1".into()),
            detail: None,
        }]);
        std::fs::write(&file, MEM2).unwrap();
        live.files_changed(&BTreeSet::from([file.clone()]), false);
        let stats = live.lock().journal.aggregate();
        assert_eq!(stats[&norm_path(&file.to_string_lossy())].writes, 1);
    }

    // ---- receiver

    /// Same bytes as memcore-hook, with `headers` replacing Host/Content-Type when given.
    fn raw_request(port: u16, path_method: &str, headers: Option<&str>, body: &[u8]) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let std_headers = format!("Host: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n");
        let head = format!(
            "{path_method} HTTP/1.1\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
            headers.map(str::to_string).unwrap_or(std_headers),
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn raw_post(port: u16, path_method: &str, body: &[u8]) -> String {
        raw_request(port, path_method, None, body)
    }

    const LOAD: &[u8] = br#"{"hook_event_name":"InstructionsLoaded","session_id":"s9","file_path":"C:\\x\\CLAUDE.md","load_reason":"session_start"}"#;

    fn receiver() -> (tempfile::TempDir, Live, u16) {
        let (tmp, paths) = setup();
        let (live, _rec) = new_live(paths);
        let port = start_receiver(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), live.clone()).unwrap();
        (tmp, live, port)
    }

    #[test]
    fn receiver_reload_settings_route() {
        let (_tmp, live, port) = receiver();
        let data = live.lock().paths.data.clone();
        let mut edited = SettingsDto::default();
        edited.shortcut = "Ctrl+Alt+R".into();
        edited.save(&data).unwrap();
        let h = format!("Host: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n");
        let r = raw_request(port, "POST /reload-settings", Some(&h), b"{}");
        assert!(r.starts_with("HTTP/1.1 204"), "{r}");
        assert_eq!(live.lock().settings.shortcut, "Ctrl+Alt+R");
        // Same guards as /hook.
        let bad = format!("{h}Origin: https://evil.example\r\n");
        assert!(raw_request(port, "POST /reload-settings", Some(&bad), b"{}").starts_with("HTTP/1.1 403"));
        assert!(raw_post(port, "GET /reload-settings", b"").starts_with("HTTP/1.1 405"));
        let foreign = "Host: evil.example:1\r\nContent-Type: application/json\r\n";
        assert!(raw_request(port, "POST /reload-settings", Some(foreign), b"{}").starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn reload_settings_emits_mem_settings() {
        let (_tmp, paths) = setup();
        let (live, rec) = new_live(paths);
        let data = live.lock().paths.data.clone();
        let mut edited = SettingsDto::default();
        edited.shortcut = "Ctrl+Alt+E".into();
        edited.save(&data).unwrap();
        assert!(live.reload_settings().is_empty());
        let got = rec.settings.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].shortcut, "Ctrl+Alt+E");
    }

    #[test]
    fn receiver_rejects_browser_origin() {
        let (_tmp, live, port) = receiver();
        let h = format!("Host: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nOrigin: https://evil.example\r\n");
        let r = raw_request(port, "POST /hook", Some(&h), LOAD);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(live.lock().journal.events().is_empty());
    }

    #[test]
    fn receiver_rejects_foreign_host() {
        let (_tmp, live, port) = receiver();
        let h = format!("Host: evil.example:{port}\r\nContent-Type: application/json\r\n");
        let r = raw_request(port, "POST /hook", Some(&h), LOAD);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        let r = raw_request(port, "POST /hook", Some("Content-Type: application/json\r\n"), LOAD);
        assert!(r.starts_with("HTTP/1.1 403"), "missing Host: {r}");
        assert!(live.lock().journal.events().is_empty());
    }

    #[test]
    fn receiver_rejects_simple_content_types() {
        let (_tmp, live, port) = receiver();
        for ct in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data; boundary=x"] {
            let h = format!("Host: 127.0.0.1:{port}\r\nContent-Type: {ct}\r\n");
            let r = raw_request(port, "POST /hook", Some(&h), LOAD);
            assert!(r.starts_with("HTTP/1.1 415"), "{ct}: {r}");
        }
        let r = raw_request(port, "POST /hook", Some(&format!("Host: 127.0.0.1:{port}\r\n")), LOAD);
        assert!(r.starts_with("HTTP/1.1 415"), "no content type: {r}");
        assert!(live.lock().journal.events().is_empty());
    }

    #[test]
    fn receiver_is_not_blocked_by_a_stalled_client() {
        let (_tmp, live, port) = receiver();
        // Announces 100 bytes, sends 10, then stalls with the socket open.
        let mut stalled = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{\"hook_ev"
        );
        stalled.write_all(head.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        let r = raw_post(port, "POST /hook", LOAD);
        assert!(r.starts_with("HTTP/1.1 204"), "{r}");
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(live.lock().journal.events().len(), 1);
        drop(stalled);
    }

    // ---- write / create deduplication, backfill marker, debounce

    fn brain_write(file: &Path) -> MemEvent {
        MemEvent {
            kind: MemEventKind::Write,
            path: Some(file.to_path_buf()),
            session: Some("s1".into()),
            ts_ms: now_ms(),
            tool_use_id: Some("toolu_new".into()),
            detail: None,
        }
    }

    #[test]
    fn new_memory_counts_one_write_whatever_the_order() {
        // Brain first, then watcher Create: Create emitted live, not journaled.
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("new.md");
        let (live, rec) = new_live(paths);
        live.push_events(vec![brain_write(&file)]);
        std::fs::write(&file, MEM).unwrap();
        live.files_changed(&BTreeSet::from([file.clone()]), false);
        let key = norm_path(&file.to_string_lossy());
        assert_eq!(live.lock().journal.aggregate()[&key].writes, 1);
        assert!(rec.events.lock().unwrap().iter().any(|e| e.kind == MemEventKind::Create), "flash kept");

        // Watcher Create first, then brain Write: the Write is not journaled.
        let (_tmp2, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("new.md");
        let (live, rec) = new_live(paths);
        std::fs::write(&file, MEM).unwrap();
        live.files_changed(&BTreeSet::from([file.clone()]), false);
        live.push_events(vec![brain_write(&file)]);
        let key = norm_path(&file.to_string_lossy());
        assert_eq!(live.lock().journal.aggregate()[&key].writes, 1);
        assert_eq!(rec.events.lock().unwrap().len(), 2, "both still emitted live");
    }

    #[test]
    fn edit_right_after_creation_still_counts() {
        let second = |file: &Path| MemEvent { tool_use_id: Some("toolu_edit".into()), ..brain_write(file) };

        // Write tool (brain), watcher Create, then an Edit a few seconds later: 2 writes.
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("new.md");
        let (live, _rec) = new_live(paths);
        live.push_events(vec![brain_write(&file)]);
        std::fs::write(&file, MEM).unwrap();
        live.files_changed(&BTreeSet::from([file.clone()]), false);
        live.push_events(vec![second(&file)]);
        let key = norm_path(&file.to_string_lossy());
        assert_eq!(live.lock().journal.aggregate()[&key].writes, 2);

        // Watcher Create first, its brain Write, then the Edit: 2 writes.
        let (_tmp2, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("new.md");
        let (live, _rec) = new_live(paths);
        std::fs::write(&file, MEM).unwrap();
        live.files_changed(&BTreeSet::from([file.clone()]), false);
        live.push_events(vec![brain_write(&file)]);
        live.push_events(vec![second(&file)]);
        let key = norm_path(&file.to_string_lossy());
        assert_eq!(live.lock().journal.aggregate()[&key].writes, 2);
    }

    #[test]
    fn auto_backfill_until_marker_written() {
        let (_tmp, paths) = setup();
        let (core, needs) = Core::open(paths.clone()).unwrap();
        assert!(needs);
        drop(core);
        // Interrupted run: journal exists, marker does not -> still wanted.
        let (core, needs) = Core::open(paths.clone()).unwrap();
        assert!(needs && paths.data.join("events.jsonl").exists());
        let live = Live::new(core, Arc::new(Rec::default()));
        live.backfill_now();
        drop(live);
        let (_core, needs) = Core::open(paths).unwrap();
        assert!(!needs);
    }

    fn ev(p: &Path) -> notify::Result<notify::Event> {
        Ok(notify::Event::new(notify::EventKind::Any).add_path(p.to_path_buf()))
    }

    #[test]
    fn transcript_noise_does_not_extend_the_debounce() {
        let projects = PathBuf::from(r"C:\p");
        let mem = projects.join("C--Projects").join("memory").join("a.md");
        let noise = projects.join("C--Projects").join("s.jsonl");
        let (tx, rx) = mpsc::channel();
        let feeder = std::thread::spawn(move || {
            for _ in 0..30 {
                if tx.send(ev(&noise)).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let mut batch = Batch::default();
        assert!(batch.take(ev(&mem), &projects));
        let start = Instant::now();
        assert!(collect_window(&rx, &mut batch, &projects));
        let took = start.elapsed();
        assert!(took < Duration::from_millis(700), "{took:?}");
        assert_eq!(batch.paths.len(), 1);
        drop(rx);
        feeder.join().unwrap();
    }

    #[test]
    fn continuous_memory_events_are_flushed_within_two_seconds() {
        let projects = PathBuf::from(r"C:\p");
        let mem = projects.join("C--Projects").join("memory").join("a.md");
        let (tx, rx) = mpsc::channel();
        let m2 = mem.clone();
        let feeder = std::thread::spawn(move || {
            for _ in 0..80 {
                if tx.send(ev(&m2)).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let mut batch = Batch::default();
        let start = Instant::now();
        assert!(collect_window(&rx, &mut batch, &projects));
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_millis(2500), "{took:?}");
        drop(rx);
        feeder.join().unwrap();
    }

    #[test]
    fn files_changed_reports_kept_files_for_retry() {
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("half.md");
        std::fs::write(&file, "---\nname: half").unwrap();
        let (live, _rec) = new_live(paths);
        assert_eq!(live.files_changed(&BTreeSet::from([file.clone()]), false), vec![file]);
    }

    #[test]
    fn receiver_journals_hook_and_rejects_bad_requests() {
        let (_tmp, paths) = setup();
        let (live, rec) = new_live(paths);
        let port = start_receiver(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), live.clone()).unwrap();

        let md = if cfg!(windows) { r"C:\\x\\CLAUDE.md" } else { "/x/CLAUDE.md" };
        let body = format!(r#"{{"hook_event_name":"InstructionsLoaded","session_id":"s9","file_path":"{md}","load_reason":"session_start"}}"#);
        let body = body.as_bytes();
        let r = raw_post(port, "POST /hook", body);
        assert!(r.starts_with("HTTP/1.1 204"), "{r}");
        assert_eq!(live.lock().journal.events().len(), 1);
        assert_eq!(live.lock().journal.events()[0].kind, MemEventKind::ClaudeMdLoad);
        assert_eq!(rec.events.lock().unwrap().len(), 1);
        assert!(live.graph().claude_md.iter().any(|p| p.ends_with("CLAUDE.md")));

        let r = raw_post(port, "POST /hook", &body[..body.len() / 2]);
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
        assert_eq!(live.lock().journal.events().len(), 1, "truncated body journals nothing");

        let r = raw_post(port, "GET /hook", b"");
        assert!(r.starts_with("HTTP/1.1 405"), "{r}");
        let r = raw_post(port, "POST /other", body);
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        assert_eq!(live.lock().journal.events().len(), 1);
    }

    #[test]
    fn session_start_recalls_project_index_and_tracks_session() {
        let (_tmp, paths) = setup();
        let index = paths.projects.join("C--Projects").join("memory").join("MEMORY.md");
        std::fs::write(&index, "- [[alpha]]\n").unwrap();
        let (live, rec) = new_live(paths);
        let port = start_receiver(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), live.clone()).unwrap();
        let body = br#"{"hook_event_name":"SessionStart","session_id":"s1","cwd":"C:\\Projects","source":"startup"}"#;
        assert!(raw_post(port, "POST /hook", body).starts_with("HTTP/1.1 204"));
        let evs = rec.events.lock().unwrap().clone();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[1].kind, MemEventKind::Recall);
        assert_eq!(evs[1].path.as_deref(), Some(index.as_path()));
        assert_eq!(evs[1].tool_use_id.as_deref(), Some("sessionstart:s1"));
        assert_eq!(live.graph().sessions, vec!["s1".to_string()]);
        // Replayed hook (resume, compact): MEMORY.md flashes again, but is journaled once.
        raw_post(port, "POST /hook", body);
        assert_eq!(rec.events.lock().unwrap().iter().filter(|e| e.kind == MemEventKind::Recall).count(), 2);
        assert_eq!(live.lock().journal.events().iter().filter(|e| e.kind == MemEventKind::Recall).count(), 1);

        let end = br#"{"hook_event_name":"SessionEnd","session_id":"s1","cwd":"C:\\Projects"}"#;
        raw_post(port, "POST /hook", end);
        assert!(live.graph().sessions.is_empty());
    }

    #[test]
    fn full_and_short_session_ids_make_one_satellite() {
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("alpha.md");
        std::fs::write(&file, MEM).unwrap();
        let projects = paths.projects.clone();
        let (live, _rec) = new_live(paths);
        let full = "0123abcd-1111-2222-3333-444455556666";
        let hook = |name: &str| {
            classify_hook(&serde_json::json!({"hook_event_name": name, "session_id": full, "cwd": "Z:\\nowhere"})).unwrap()
        };
        live.push_events(vec![hook("SessionStart")]);
        let recall = serde_json::json!({"type": "read", "phase": "pre", "file": file.to_string_lossy(),
            "session": "0123abcd", "timestamp": now_ms(), "tuid": "toolu_r"});
        live.push_events(vec![classify_brain(&recall, &projects).unwrap()]);
        assert_eq!(live.graph().sessions, vec!["0123abcd".to_string()], "one satellite");
        live.push_events(vec![hook("SessionEnd")]);
        assert!(live.graph().sessions.is_empty(), "then none");
    }

    // ---- unreadable files (shown after their retry)

    #[test]
    fn empty_or_non_utf8_memory_is_shown_untyped() {
        let (_tmp, paths) = setup();
        let dir = paths.projects.join("C--Projects").join("memory");
        std::fs::write(dir.join("empty.md"), "").unwrap();
        std::fs::write(dir.join("bad.md"), b"\xff\xfe body").unwrap();
        let cache = MemCache::load(&paths.projects);
        let mems = cache.memories();
        assert_eq!(mems.len(), 2, "both visible at startup");
        assert!(mems.iter().all(|m| m.mtype == memcore_core::memory::MemType::Unknown));
        let bad = mems.iter().find(|m| m.path.ends_with("bad.md")).unwrap();
        assert!(bad.body.contains("body"), "lossy text kept: {:?}", bad.body);
    }

    #[test]
    fn forced_file_then_completed_is_a_create() {
        let (_tmp, paths) = setup();
        let mut cache = MemCache::load(&paths.projects);
        let file = paths.projects.join("C--Projects").join("memory").join("half.md");
        std::fs::write(&file, "---\nname: half").unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Kept);
        assert!(cache.memories().is_empty());
        assert!(cache.force_file(&file, &paths.projects), "shown after the retry failed");
        assert!(!cache.force_file(&file, &paths.projects), "same content: unchanged");
        assert_eq!(cache.memories().len(), 1);
        std::fs::write(&file, MEM).unwrap();
        assert_eq!(cache.sync_file(&file, &paths.projects), FileSync::Changed(MemEventKind::Create));
        assert_eq!(cache.memories()[0].mtype, memcore_core::memory::MemType::Project);
    }

    #[test]
    fn force_files_emits_graph() {
        let (_tmp, paths) = setup();
        let (live, rec) = new_live(paths.clone());
        let file = paths.projects.join("C--Projects").join("memory").join("empty.md");
        std::fs::write(&file, "").unwrap();
        live.force_files(&[file.clone()]);
        assert!(live.graph().nodes.iter().any(|n| n.id.ends_with("empty.md")));
        assert_eq!(rec.graphs.lock().unwrap().len(), 1);
        assert!(rec.events.lock().unwrap().is_empty(), "nothing journaled or flashed");
    }

    // ---- graph re-emission on live events and time

    fn recall(file: &Path, tuid: &str) -> MemEvent {
        MemEvent {
            kind: MemEventKind::Recall,
            path: Some(file.to_path_buf()),
            session: Some("s1".into()),
            ts_ms: now_ms(),
            tool_use_id: Some(tuid.into()),
            detail: None,
        }
    }

    #[test]
    fn live_recalls_re_emit_a_coalesced_graph() {
        let (_tmp, paths) = setup();
        let file = paths.projects.join("C--Projects").join("memory").join("alpha.md");
        std::fs::write(&file, MEM).unwrap();
        let (live, rec) = new_live(paths);
        start_graph_emitter(live.clone());
        for i in 0..10 {
            live.push_events(vec![recall(&file, &format!("t{i}"))]);
        }
        assert!(wait_until(Duration::from_secs(2), || !rec.graphs.lock().unwrap().is_empty()), "graph re-emitted");
        std::thread::sleep(Duration::from_millis(1500));
        let graphs = rec.graphs.lock().unwrap();
        assert!(graphs.len() <= 2, "coalesced: {} graphs", graphs.len());
        let last = graphs.last().unwrap();
        let n = last.nodes.iter().find(|n| n.id.ends_with("alpha.md")).unwrap();
        assert_eq!(n.recalls, 10, "size follows the recalls");
        assert_eq!(last.sessions, vec!["s1".to_string()], "new satellite in the graph");
    }

    #[test]
    fn unseen_claude_md_joins_the_ring_live() {
        let (tmp, paths) = setup();
        let (live, rec) = new_live(paths);
        start_graph_emitter(live.clone());
        let md = tmp.path().join("repo").join("CLAUDE.md");
        live.push_events(vec![MemEvent {
            kind: MemEventKind::ClaudeMdLoad,
            path: Some(md.clone()),
            session: Some("s1".into()),
            ts_ms: now_ms(),
            tool_use_id: None,
            detail: None,
        }]);
        let want = md.to_string_lossy().into_owned();
        assert!(wait_until(Duration::from_secs(2), || rec
            .graphs
            .lock()
            .unwrap()
            .iter()
            .any(|g| g.claude_md.contains(&want))));
    }

    #[test]
    fn session_expiry_is_noticed_against_the_last_emitted_graph() {
        let (_tmp, paths) = setup();
        let (live, _rec) = new_live(paths);
        let t0 = now_ms();
        live.lock().sessions.touch("abcd1234", t0);
        live.emit_graph();
        assert!(!live.sessions_changed(t0 + 60_000), "still active");
        assert!(live.sessions_changed(t0 + 31 * 60_000), "expired: re-emit");
        live.lock().sessions.end("abcd1234");
        live.emit_graph();
        assert!(!live.sessions_changed(t0 + 31 * 60_000));
    }

    // ---- health

    const DAY: i64 = 86_400_000;

    fn health_fixture() -> (tempfile::TempDir, Paths, PathBuf) {
        let (tmp, paths) = setup();
        let dir = paths.projects.join("C--Projects").join("memory");
        let gone = tmp.path().join("gone-folder").join("x.md");
        std::fs::write(dir.join("MEMORY.md"), "- [[a]] a.md\n").unwrap();
        let a = format!("---\nname: a\ndescription: release installer build rules\n---\nsee [[nowhere]] and {}\n", gone.display());
        std::fs::write(dir.join("a.md"), a).unwrap();
        std::fs::write(dir.join("b.md"), "---\nname: b\ndescription: release installer build rules\n---\nbody\n").unwrap();
        // Old file: a candidate for "never recalled".
        let old = SystemTime::now() - Duration::from_millis((60 * DAY) as u64);
        std::fs::File::options().write(true).open(dir.join("b.md")).unwrap().set_modified(old).unwrap();
        (tmp, paths, dir)
    }

    fn old_journal(live: &Live, dir: &Path) {
        live.lock().ingest(vec![MemEvent {
            kind: MemEventKind::Recall,
            path: Some(dir.join("MEMORY.md")),
            session: Some("old".into()),
            ts_ms: now_ms() - 40 * DAY,
            tool_use_id: Some("toolu_old".into()),
            detail: None,
        }]);
    }

    #[test]
    fn health_follows_files_changed_and_matches_get_health() {
        let (_tmp, paths, dir) = health_fixture();
        let (live, rec) = new_live(paths);
        old_journal(&live, &dir);
        start_graph_emitter(live.clone());
        std::fs::write(dir.join("c.md"), "---\nname: c\ndescription: other words entirely\n---\nx\n").unwrap();
        live.files_changed(&BTreeSet::from([dir.join("c.md")]), false);
        assert!(wait_until(Duration::from_secs(3), || !rec.healths.lock().unwrap().is_empty()), "mem://health emitted");
        assert!(!rec.graphs.lock().unwrap().is_empty(), "after a mem://graph");
        let h = rec.healths.lock().unwrap().last().unwrap().clone();
        assert!(h.not_recalled_active);
        assert_eq!(h.coverage_days, 40);
        for (k, n) in [("notRecalled", 1), ("brokenLink", 1), ("orphan", 2), ("notInIndex", 2), ("duplicate", 1), ("missingPath", 1)] {
            assert_eq!(h.counts.get(k).copied(), Some(n), "{k}: {:?}", h.counts);
        }
        let b = h.items.iter().find(|i| i.kind == "notRecalled").unwrap();
        assert!(b.id.ends_with("b.md") && b.name == "b" && b.project == "C--Projects");
        let dup = h.items.iter().find(|i| i.kind == "duplicate").unwrap();
        let ids: Vec<String> = live.graph().nodes.iter().map(|n| n.id.clone()).collect();
        assert!(ids.contains(&dup.id) && ids.contains(dup.other.as_ref().unwrap()), "ids as in NodeDto.id");
        assert_eq!(live.health().counts, h.counts, "get_health gives the same counts");
        let json = serde_json::to_value(&h).unwrap();
        for k in ["items", "coverageDays", "notRecalledActive", "counts"] {
            assert!(json.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn health_short_history_does_not_count_not_recalled() {
        let (_tmp, paths, _dir) = health_fixture();
        let (live, _rec) = new_live(paths);
        let h = live.health();
        assert!(!h.not_recalled_active);
        assert_eq!(h.counts.get("notRecalled").copied(), Some(0));
        assert_eq!(h.counts.get("brokenLink").copied(), Some(1), "other checks still work");
    }

    #[test]
    fn health_path_check_skips_non_local_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope.md");
        let all_local = |_: char| true;
        let calls = std::cell::Cell::new(0);
        let none_local = |_: char| {
            calls.set(calls.get() + 1);
            false
        };
        if cfg!(windows) {
            assert_eq!(health_path_exists(&missing, all_local), Some(false));
            assert_eq!(health_path_exists(tmp.path(), all_local), Some(true));
            assert_eq!(health_path_exists(&missing, none_local), None, "drive said not local");
            assert_eq!(calls.get(), 1);
        }
        assert_eq!(health_path_exists(Path::new(r"\\server\share\f.md"), all_local), None);
        assert_eq!(health_path_exists(Path::new(r"\\?\UNC\server\share\f.md"), all_local), None);
        assert_eq!(health_path_exists(Path::new(r"Z:\mapped\f.md"), |d| d != 'Z'), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_root_is_local_and_data_dir_is_xdg() {
        assert!(drive_is_local('/'));
        assert!(!drive_is_local('C'));
        let home = Path::new("/home/me");
        let d = default_data_dir(home);
        assert!(d.ends_with("MemoryCore") && !d.to_string_lossy().contains("AppData"), "{d:?}");
    }

    #[cfg(windows)]
    #[test]
    fn system_drive_is_local() {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        assert!(drive_is_local(sys.chars().next().unwrap()));
    }

    // ---- brain client

    #[test]
    fn brain_messages_light_the_code_tree_and_still_feed_memories() {
        let (tmp, paths) = setup();
        let root = tmp.path().join("code");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("main.rs"), "").unwrap();
        let mem = paths.projects.join("C--Projects").join("memory").join("alpha.md");
        std::fs::write(&mem, MEM).unwrap();
        let projects = paths.projects.clone();
        let (mut core, _) = Core::open(paths).unwrap();
        core.settings.code_roots = vec![root.to_string_lossy().into_owned()];
        let rec = Arc::new(Rec::default());
        let live = Live::new(core, rec.clone());
        assert!(live.tree().nodes.is_empty(), "empty until the first scan");
        live.code.scan_now();
        assert!(!live.tree().nodes.is_empty());

        let file = root.join("src").join("main.rs");
        live.on_brain(&serde_json::json!({"kind": "event", "type": "write", "phase": "pre",
            "file": file.to_string_lossy(), "session": "abcd1234", "tuid": "toolu_w"}), &projects);
        live.on_brain(&serde_json::json!({"kind": "event", "type": "read", "phase": "pre",
            "file": mem.to_string_lossy(), "session": "abcd1234", "tuid": "toolu_r", "timestamp": now_ms()}), &projects);
        live.on_brain(&serde_json::json!({"kind": "event", "type": "read", "phase": "post",
            "file": file.to_string_lossy(), "session": "abcd1234"}), &projects);
        let codes = rec.codes.lock().unwrap().clone();
        assert_eq!(codes.len(), 2, "pre only: {codes:?}");
        assert_eq!((codes[0].id.as_deref(), codes[0].kind.as_str(), codes[0].session.as_deref()), (Some("code/src/main.rs"), "write", Some("abcd1234")));
        assert_eq!(codes[0].file.as_deref(), Some(&*file.to_string_lossy()));
        assert_eq!(codes[1].id, None, "memory file outside the code root");
        // Code scan: this app's own walk until the brain sends its figures for the same root.
        assert_eq!(live.code_scan().unwrap().source, "local");
        let other = serde_json::json!({"kind": "pstats", "stats": {"root": "Z:\\elsewhere", "files": 1, "done": true}});
        live.on_brain(&other, &projects);
        assert_eq!(live.code_scan().unwrap().source, "local", "brain scanned another root");
        let mine = serde_json::json!({"kind": "hello", "pstats": {"root": root.to_string_lossy().to_uppercase(), "files": 94400, "done": true}});
        live.on_brain(&mine, &projects);
        let s = live.code_scan().unwrap();
        assert_eq!((s.source.as_str(), s.files), ("brain", 94400));
        assert_eq!(codes[1].kind, "read");
        let evs = rec.events.lock().unwrap();
        assert_eq!(evs.len(), 1, "the recall still flows as in v1");
        assert_eq!(evs[0].kind, MemEventKind::Recall);
    }

    #[test]
    fn code_scan_skips_a_root_that_fails_the_check() {
        let (tmp, paths) = setup();
        let root = tmp.path().join("code");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        let (mut core, _) = Core::open(paths).unwrap();
        let gone = tmp.path().join("gone").to_string_lossy().into_owned();
        core.settings.code_roots = vec![root.to_string_lossy().into_owned(), gone];
        let live = Live::new(core, Arc::new(Rec::default()));
        assert_eq!(live.code.roots().len(), 2, "a saved root still loads");
        let s = live.code_scan().expect("the existing root is still scanned");
        assert_eq!((s.source.as_str(), s.files), ("local", 1));
        assert_eq!(s.root, root.to_string_lossy(), "the missing root is not walked nor merged");
    }

    fn serve_ws(listener: TcpListener, origin_seen: Arc<Mutex<Option<bool>>>, hold: Duration) {
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let cb = |req: &tungstenite::handshake::server::Request, resp| {
                *origin_seen.lock().unwrap() = Some(req.headers().contains_key("origin"));
                Ok(resp)
            };
            let mut ws = tungstenite::accept_hdr(stream, cb).unwrap();
            ws.send(tungstenite::Message::text(r#"{"kind":"hello"}"#)).unwrap();
            std::thread::sleep(hold);
            let _ = ws.close(None);
            let _ = ws.flush();
            drop(listener);
        });
    }

    #[test]
    fn brain_client_reports_status_and_reconnects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = Arc::new(Mutex::new(None));
        serve_ws(listener, origin.clone(), Duration::from_millis(500));

        let statuses = Arc::new(Mutex::new(Vec::<bool>::new()));
        let msgs = Arc::new(Mutex::new(0usize));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (statuses, msgs, stop) = (statuses.clone(), msgs.clone(), stop.clone());
            std::thread::spawn(move || {
                run_brain(
                    addr,
                    BRAIN_RETRY,
                    stop,
                    |on| statuses.lock().unwrap().push(on),
                    |_| *msgs.lock().unwrap() += 1,
                )
            });
        }
        assert!(wait_until(Duration::from_secs(3), || statuses.lock().unwrap().first() == Some(&true)));
        assert_eq!(*origin.lock().unwrap(), Some(false), "no Origin header");
        assert!(wait_until(Duration::from_secs(3), || *statuses.lock().unwrap() == vec![true, false]));
        assert!(*msgs.lock().unwrap() >= 1);

        // Server back on the same port: reconnects within ~4 s.
        let listener = TcpListener::bind(addr).unwrap();
        serve_ws(listener, origin.clone(), Duration::from_secs(10));
        assert!(wait_until(Duration::from_millis(4500), || *statuses.lock().unwrap() == vec![true, false, true]));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn brain_absent_reports_offline_once() {
        let addr = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let statuses = Arc::new(Mutex::new(Vec::<bool>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (statuses, stop) = (statuses.clone(), stop.clone());
            std::thread::spawn(move || {
                run_brain(addr, Duration::from_millis(200), stop, |on| statuses.lock().unwrap().push(on), |_| {})
            });
        }
        std::thread::sleep(Duration::from_millis(1500));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(*statuses.lock().unwrap(), vec![false]);
    }
}

/// Root path compared case-insensitively, separators and trailing slash ignored.
fn norm_root(r: &str) -> String {
    r.replace('\\', "/").trim_end_matches('/').to_lowercase()
}
