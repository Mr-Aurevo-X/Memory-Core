//! Code view: the tree of the configured code root (scanned and watched off the UI thread)
//! and the brain events that light it (`mem://tree`, `mem://tree-diff`, `mem://code`).

use crate::commands::{CodeEventDto, TreeDiffDto, TreeDto, TreeNodeDto};
use crate::live::{log, Emit};
use memcore_core::codetree::{scan_tree, CodeTree, TreeDiff, TreeNode, IGNORE, MAX_DEPTH, MAX_NODES};
use memcore_core::health::is_local_disk;
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// Quiet window of the code watcher.
const CODE_DEBOUNCE: Duration = Duration::from_millis(500);
/// A window never lasts longer than this, even under continuous churn.
const CODE_DEBOUNCE_MAX: Duration = Duration::from_secs(2);
/// More distinct paths than this in one window: one bounded rescan instead of path by path.
const MAX_BATCH: usize = 1_000;
/// At most one full rescan per this period (watcher overflow, huge batches).
const RESCAN_COOLDOWN: Duration = Duration::from_secs(10);
/// How often an idle code thread looks at its stop flag.
const STOP_POLL: Duration = Duration::from_millis(250);

/// Settings list -> roots. Trims, drops a verbatim disk prefix (`\\?\C:\...`), drops blank, network-share
/// (UNC), relative and drive-root entries, duplicates (case-insensitive on Windows) and roots nested in
/// another kept root. Lexical only: newly added roots also go through `vet_roots`. Returns
/// the kept roots in input order and one English notice per dropped entry.
pub fn normalize_roots(list: &[String]) -> (Vec<PathBuf>, Vec<String>) {
    let mut notices = Vec::new();
    // Pass 1: clean up, refuse drive roots (before nesting, so they never swallow a subfolder), dedupe.
    let mut uniq: Vec<(PathBuf, String)> = Vec::new();
    for raw in list {
        let s = raw.trim();
        let s = match s.strip_prefix(r"\\?\") {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
            _ => s,
        };
        let p = PathBuf::from(s);
        if s.is_empty() {
            notices.push("code folder ignored (blank entry)".to_string());
        } else if is_network_share(s) {
            notices.push(format!("code folder refused (network share, not a local drive): {s}"));
        } else if !p.is_absolute() {
            notices.push(format!("code folder ignored (not an absolute path): {s}"));
        } else if p.parent().is_none() {
            notices.push(format!("drive root refused, pick a subfolder: {s}"));
        } else {
            let key = key_of(&p);
            if uniq.iter().any(|(_, k)| *k == key) {
                notices.push(format!("code folder ignored (duplicate): {}", p.display()));
            } else {
                uniq.push((p, key));
            }
        }
    }
    // Pass 2: drop any entry nested in another one, whatever the order.
    let mut kept = Vec::new();
    for (p, _) in &uniq {
        match uniq.iter().find(|(o, _)| nested(p, o)) {
            Some((outer, _)) => notices.push(format!("code folder ignored (inside {}): {}", outer.display(), p.display())),
            None => kept.push(p.clone()),
        }
    }
    (kept, notices)
}

/// Comparison key: lowercase on Windows, separators and trailing slash normalised.
/// Real check of the roots that are new compared with `saved` (the list already in the settings):
/// each must pass `check_root` (local drive, not a drive root, existing folder) or it is dropped with
/// its notice. Roots already saved are kept as they are: one that went away is skipped by the scanner.
pub fn vet_roots(kept: Vec<PathBuf>, saved: &[String], drive_is_local: impl Fn(char) -> bool) -> (Vec<PathBuf>, Vec<String>) {
    let saved: HashSet<String> = normalize_roots(saved).0.iter().map(|p| key_of(p)).collect();
    let mut notices = Vec::new();
    let mut out = Vec::new();
    for p in kept {
        if saved.contains(&key_of(&p)) {
            out.push(p);
            continue;
        }
        match check_root(&p, &drive_is_local) {
            Ok(()) => out.push(p),
            Err(e) => notices.push(e),
        }
    }
    (out, notices)
}

/// `\\server\share`, `//server/share`, `\\?\UNC\...` and other `\\`-prefixed paths (a verbatim disk
/// path was already stripped): never a local drive. On Unix, `//server/share` likewise.
fn is_network_share(s: &str) -> bool {
    s.starts_with("//") || (cfg!(windows) && s.starts_with(r"\\"))
}

fn key_of(p: &Path) -> String {
    let s: String = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn nested(p: &Path, outer: &Path) -> bool {
    let (k, o) = (key_of(p), key_of(outer));
    k.len() > o.len() && k.starts_with(&o) && k.as_bytes()[o.len()] == b'/'
}

/// The root must be on a local drive (no UNC, no mapped network drive: decided before any
/// filesystem call) and be an existing folder.
pub fn check_root(root: &Path, drive_is_local: impl Fn(char) -> bool) -> Result<(), String> {
    if !is_local_disk(root, drive_is_local) {
        return Err(format!("code folder refused (not a local drive): {}", root.display()));
    }
    if root.parent().is_none() {
        return Err(format!(
            "code folder refused (drive root, too large): {}. Pick a subfolder.",
            root.display()
        ));
    }
    if !root.is_dir() {
        return Err(format!("code folder not found (or not a folder): {}", root.display()));
    }
    Ok(())
}

/// Touched path worth a look: strictly below `root`, at most `MAX_DEPTH` deep, no `IGNORE` segment.
fn relevant(p: &Path, root: &Path) -> bool {
    let Ok(rest) = p.strip_prefix(root) else { return false };
    let mut depth = 0;
    for c in rest.components() {
        let Component::Normal(name) = c else { return false };
        if name.to_str().is_some_and(|n| IGNORE.contains(&n)) {
            return false;
        }
        depth += 1;
    }
    (1..=MAX_DEPTH).contains(&depth)
}

fn node_dto(n: &TreeNode) -> TreeNodeDto {
    TreeNodeDto { id: n.id.clone(), is_dir: n.is_dir }
}

fn diff_dto(d: &TreeDiff) -> TreeDiffDto {
    TreeDiffDto { added: d.added.iter().map(node_dto).collect(), removed: d.removed.clone() }
}

pub struct CodeView {
    root: PathBuf,
    /// `None` until the first scan, and for good when the root is refused.
    tree: Mutex<Option<CodeTree>>,
}

impl CodeView {
    pub fn new(root: PathBuf) -> CodeView {
        CodeView { root, tree: Mutex::new(None) }
    }

    fn lock(&self) -> MutexGuard<'_, Option<CodeTree>> {
        self.tree.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn dto(&self) -> TreeDto {
        let nodes = self.lock().as_ref().map(|t| t.nodes.iter().map(node_dto).collect()).unwrap_or_default();
        TreeDto { root: self.root.to_string_lossy().into_owned(), nodes }
    }

    /// First scan (blocking: call on the code thread). The lock is not held while scanning.
    pub fn scan_now(&self) {
        let tree = scan_tree(&self.root);
        *self.lock() = Some(tree);
    }

    /// Applies touched paths (each checked on disk, outside the lock): present -> added,
    /// gone -> removed.
    fn apply_paths(&self, paths: &BTreeSet<PathBuf>) -> TreeDiff {
        let (created, removed): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.iter().cloned().partition(|p| std::fs::symlink_metadata(p).is_ok());
        match self.lock().as_mut() {
            Some(t) => t.apply(&created, &removed),
            None => TreeDiff::default(),
        }
    }

    /// Full bounded rescan (outside the lock), compared with the current tree.
    fn rescan(&self) -> TreeDiff {
        let fresh = scan_tree(&self.root);
        let mut guard = self.lock();
        let old: HashSet<String> = guard.as_ref().map(|t| t.nodes.iter().map(|n| n.id.clone()).collect()).unwrap_or_default();
        let new: HashSet<&str> = fresh.nodes.iter().map(|n| n.id.as_str()).collect();
        let added = fresh.nodes.iter().filter(|n| !old.contains(&n.id)).cloned().collect();
        let removed = guard
            .as_ref()
            .map(|t| t.nodes.iter().filter(|n| !new.contains(n.id.as_str())).map(|n| n.id.clone()).collect())
            .unwrap_or_default();
        *guard = Some(fresh);
        TreeDiff { added, removed }
    }

    /// `mem://code` for a brain message of kind `event` and phase `pre`; `None` otherwise.
    /// An unknown type counts as `think`, as in the brain.
    pub fn code_event(&self, v: &Value) -> Option<CodeEventDto> {
        if v.get("kind")?.as_str()? != "event" || v.get("phase")?.as_str()? != "pre" {
            return None;
        }
        let kind = match v.get("type").and_then(Value::as_str) {
            Some(t @ ("read" | "write" | "bash" | "think")) => t,
            _ => "think",
        };
        let id = v
            .get("file")
            .and_then(Value::as_str)
            .filter(|f| !f.is_empty())
            .and_then(|f| self.lock().as_ref().and_then(|t| t.locate(f)));
        let session = v
            .get("session")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(8).collect());
        let text = |k: &str, max: usize| {
            v.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(max).collect::<String>())
        };
        Some(CodeEventDto { id, kind: kind.into(), session, tool: text("tool", 64), file: text("file", 260), detail: text("detail", 160) })
    }
}

enum Change {
    Paths(Vec<PathBuf>),
    Rescan,
}

#[derive(Default)]
struct CodeBatch {
    paths: BTreeSet<PathBuf>,
    rescan: bool,
}

impl CodeBatch {
    fn take(&mut self, c: Change) {
        match c {
            Change::Rescan => self.rescan = true,
            Change::Paths(v) if !self.rescan => self.paths.extend(v),
            Change::Paths(_) => {}
        }
        if self.paths.len() > MAX_BATCH {
            self.rescan = true;
        }
        if self.rescan {
            self.paths.clear();
        }
    }
}

/// Validates the root, starts the watcher, scans, calls `on_tree`, then serves the watcher
/// (`on_diff`, 500 ms debounce). All on one thread of its own, returned; a refused or missing
/// root leaves an empty tree (logged) and the thread ends at once. The thread also ends soon after
/// `stop` is set, dropping its watcher.
fn run_root(
    code: Arc<CodeView>,
    stop: Arc<AtomicBool>,
    drive_is_local: impl Fn(char) -> bool + Send + 'static,
    on_tree: impl Fn() + Send + 'static,
    on_diff: impl Fn(&TreeDiff) + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new().name("memcore-code".into()).spawn(move || {
        if let Err(e) = check_root(&code.root, drive_is_local) {
            log(&format!("{e}: code tree empty"));
            return;
        }
        // Watcher first: what changes during the scan is replayed against the new tree.
        let (tx, rx) = mpsc::channel::<Change>();
        let watcher = watch(&code.root, tx);
        if let Err(e) = &watcher {
            log(&format!("code watcher unavailable: {e}"));
        }
        code.scan_now();
        if stop.load(Ordering::Relaxed) {
            return;
        }
        on_tree();
        let Ok(_watcher) = watcher else { return };
        let mut gate = RescanGate::default();
        loop {
            let mut batch = CodeBatch::default();
            let wait = gate.wait(Instant::now()).map_or(STOP_POLL, |w| w.min(STOP_POLL));
            let got = rx.recv_timeout(wait);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let open = match got {
                Ok(c) => {
                    batch.take(c);
                    collect_window(&rx, &mut batch)
                }
                Err(RecvTimeoutError::Timeout) if gate.wait(Instant::now()).is_none() => continue,
                Err(RecvTimeoutError::Timeout) => true,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let diff = if gate.ask(batch.rescan, Instant::now()) {
                code.rescan()
            } else {
                code.apply_paths(&batch.paths)
            };
            if !diff.added.is_empty() || !diff.removed.is_empty() {
                on_diff(&diff);
            }
            if !open {
                return;
            }
        }
    });
    match spawned {
        Ok(h) => Some(h),
        Err(e) => {
            log(&format!("code tree unavailable: {e}"));
            None
        }
    }
}

/// One root on its own, ids unprefixed (tests of the single-root logic).
#[cfg(test)]
fn start(
    code: Arc<CodeView>,
    emit: Arc<dyn Emit>,
    drive_is_local: impl Fn(char) -> bool + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let (c, e, e2) = (code.clone(), emit.clone(), emit);
    run_root(code, Arc::default(), drive_is_local, move || e.tree(&c.dto()), move |d| e2.tree_diff(&diff_dto(d)))
}

// ---------------------------------------------------------------- several roots

struct Entry {
    label: String,
    view: Arc<CodeView>,
    stop: Arc<AtomicBool>,
}

impl Drop for Entry {
    /// A replaced root stops its watcher thread.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

type Entries = Mutex<Vec<Entry>>;

/// The code roots of the settings: one `CodeView` and one watcher thread per root, merged into one
/// tree. Every node id is `"<label>/<relative id>"` and each root is a directory node `"<label>"`.
pub struct CodeSet {
    emit: Arc<dyn Emit>,
    drive_is_local: Arc<dyn Fn(char) -> bool + Send + Sync>,
    entries: Arc<Entries>,
}

fn lock_entries(e: &Entries) -> MutexGuard<'_, Vec<Entry>> {
    e.lock().unwrap_or_else(|p| p.into_inner())
}

/// Labels: folder name; a repeated label gets ` (2)`, ` (3)`.
fn labels(roots: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in roots {
        let base = r
            .file_name()
            .map(|n| n.to_string_lossy().replace(['/', '\\'], "_"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "root".to_string());
        let mut label = base.clone();
        let mut n = 2;
        while out.iter().any(|o| o.to_lowercase() == label.to_lowercase()) {
            label = format!("{base} ({n})");
            n += 1;
        }
        out.push(label);
    }
    out
}

fn prefixed(label: &str, id: &str) -> String {
    if id.is_empty() { label.to_string() } else { format!("{label}/{id}") }
}

fn merged(entries: &Entries) -> TreeDto {
    let guard = lock_entries(entries);
    let root = guard.iter().map(|e| e.view.root.to_string_lossy().into_owned()).collect::<Vec<_>>().join("; ");
    // The UI keeps at most MAX_NODES nodes: each root gets an equal share (label node first, then
    // its nodes in scan order, parents before children), so a big root never hides the others.
    let budget = MAX_NODES / guard.len().max(1);
    let mut nodes = Vec::new();
    for e in guard.iter() {
        let one = e.view.dto();
        for n in one.nodes.into_iter().take(budget) {
            nodes.push(TreeNodeDto { id: prefixed(&e.label, &n.id), is_dir: n.is_dir });
        }
    }
    TreeDto { root, nodes }
}

impl CodeSet {
    /// Nothing is scanned nor watched until `start` or `replace`.
    pub fn new(emit: Arc<dyn Emit>, roots: Vec<PathBuf>, drive_is_local: impl Fn(char) -> bool + Send + Sync + 'static) -> CodeSet {
        let set = CodeSet { emit, drive_is_local: Arc::new(drive_is_local), entries: Arc::default() };
        *lock_entries(&set.entries) = Self::make(&roots);
        set
    }

    fn make(roots: &[PathBuf]) -> Vec<Entry> {
        labels(roots)
            .into_iter()
            .zip(roots)
            .map(|(label, r)| Entry { label, view: Arc::new(CodeView::new(r.clone())), stop: Arc::default() })
            .collect()
    }

    /// Merged tree of every root (`root` = roots joined with `"; "`).
    pub fn dto(&self) -> TreeDto {
        merged(&self.entries)
    }

    /// The kept roots, in order.
    pub fn roots(&self) -> Vec<PathBuf> {
        lock_entries(&self.entries).iter().map(|e| e.view.root.clone()).collect()
    }

    /// Scans every root now (blocking, no watcher). Tests.
    #[allow(dead_code)]
    pub fn scan_now(&self) {
        for e in lock_entries(&self.entries).iter() {
            e.view.scan_now();
        }
    }

    /// One code thread per root: scan, then `mem://tree` (merged) and prefixed `mem://tree-diff`.
    pub fn start(&self) {
        for e in lock_entries(&self.entries).iter() {
            self.spawn(e);
        }
    }

    fn spawn(&self, e: &Entry) {
        let weak: Weak<Entries> = Arc::downgrade(&self.entries);
        let (emit, label, stop) = (self.emit.clone(), e.label.clone(), e.stop.clone());
        let (w2, emit2) = (weak.clone(), emit.clone());
        let drive = self.drive_is_local.clone();
        let stop2 = stop.clone();
        let _ = run_root(
            e.view.clone(),
            stop,
            move |c| drive(c),
            move || {
                if let Some(en) = weak.upgrade() {
                    emit.tree(&merged(&en));
                }
            },
            move |d| {
                if let (Some(en), false) = (w2.upgrade(), stop2.load(Ordering::Relaxed)) {
                    let mut dto = diff_dto(d);
                    // Nodes beyond this root's share are not in the merged tree: never sent as orphans.
                    let visible: HashSet<String> = merged(&en).nodes.into_iter().map(|n| n.id).collect();
                    dto.added.retain(|n| visible.contains(&prefixed(&label, &n.id)));
                    for n in &mut dto.added {
                        n.id = prefixed(&label, &n.id);
                    }
                    for r in &mut dto.removed {
                        *r = prefixed(&label, r);
                    }
                    if !dto.added.is_empty() || !dto.removed.is_empty() {
                        emit2.tree_diff(&dto);
                    }
                }
            },
        );
    }

    /// New roots (called on a settings change, wired by the settings command): the old watchers are stopped (their threads end), the new ones start, and the
    /// emptied tree is emitted at once (`mem://tree`; each scan emits it again).
    pub fn replace(&self, roots: Vec<PathBuf>) {
        let fresh = Self::make(&roots);
        let old = std::mem::replace(&mut *lock_entries(&self.entries), fresh);
        drop(old);
        self.emit.tree(&merged(&self.entries));
        self.start();
    }

    /// `mem://code` for a brain message: the id is prefixed with the label of the root holding the file.
    pub fn code_event(&self, v: &Value) -> Option<CodeEventDto> {
        let guard = lock_entries(&self.entries);
        if guard.is_empty() {
            return None;
        }
        let mut first: Option<CodeEventDto> = None;
        for e in guard.iter() {
            let Some(mut c) = e.view.code_event(v) else { return None };
            if let Some(id) = &c.id {
                c.id = Some(prefixed(&e.label, id));
                return Some(c);
            }
            first.get_or_insert(c);
        }
        first
    }
}

/// At most one rescan per `RESCAN_COOLDOWN`; rescans asked meanwhile become one, run when it ends.
#[derive(Default)]
struct RescanGate {
    last: Option<Instant>,
    due: bool,
}

impl RescanGate {
    /// Records a wish to rescan; true when the rescan must run now.
    fn ask(&mut self, want: bool, now: Instant) -> bool {
        self.due |= want;
        if !self.due || self.last.is_some_and(|t| now.duration_since(t) < RESCAN_COOLDOWN) {
            return false;
        }
        self.due = false;
        self.last = Some(now);
        true
    }

    /// How long to wait for changes before the deferred rescan is due; `None` when none is.
    fn wait(&self, now: Instant) -> Option<Duration> {
        if !self.due {
            return None;
        }
        Some(self.last.map_or(Duration::ZERO, |t| (t + RESCAN_COOLDOWN).saturating_duration_since(now)))
    }
}

/// What a notify event means for the tree. Allow-list: only creations, removals and renames
/// (plus overflow / errors -> rescan). Content saves (`Modify(Any)` on Windows, `Data`,
/// `Metadata`) and accesses are dropped, as are paths outside the root or in `IGNORE`.
fn classify(r: notify::Result<notify::Event>, root: &Path) -> Option<Change> {
    use notify::event::{EventKind, ModifyKind};
    let ev = match r {
        Err(_) => return Some(Change::Rescan),
        Ok(ev) if ev.need_rescan() => return Some(Change::Rescan),
        Ok(ev) => ev,
    };
    if !matches!(ev.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))) {
        return None;
    }
    let paths: Vec<PathBuf> = ev.paths.into_iter().filter(|p| relevant(p, root)).collect();
    (!paths.is_empty()).then_some(Change::Paths(paths))
}

/// Recursive watcher on the root. Filtering (`classify`) happens in the notify callback, so
/// file saves and churn in ignored folders never reach the queue nor wake the code thread.
fn watch(root: &Path, tx: mpsc::Sender<Change>) -> notify::Result<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    let base = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
        if let Some(c) = classify(r, &base) {
            let _ = tx.send(c);
        }
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Waits for 500 ms without changes, at most 2 s. Returns false when the channel is closed.
fn collect_window(rx: &mpsc::Receiver<Change>, batch: &mut CodeBatch) -> bool {
    let hard = Instant::now() + CODE_DEBOUNCE_MAX;
    let mut quiet_until = Instant::now() + CODE_DEBOUNCE;
    loop {
        let deadline = quiet_until.min(hard);
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(c) => {
                batch.take(c);
                quiet_until = Instant::now() + CODE_DEBOUNCE;
            }
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{GraphDto, HealthDto};
    use memcore_core::events::MemEvent;

    #[derive(Default)]
    struct Rec {
        trees: Mutex<Vec<TreeDto>>,
        diffs: Mutex<Vec<TreeDiffDto>>,
    }
    impl Emit for Rec {
        fn graph(&self, _: &GraphDto) {}
        fn event(&self, _: &MemEvent) {}
        fn brain(&self, _: bool) {}
        fn health(&self, _: &HealthDto) {}
        fn tree(&self, t: &TreeDto) {
            self.trees.lock().unwrap().push(t.clone());
        }
        fn tree_diff(&self, d: &TreeDiffDto) {
            self.diffs.lock().unwrap().push(d.clone());
        }
        fn code(&self, _: &CodeEventDto) {}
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

    fn sample() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("code");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("a.rs"), "").unwrap();
        (tmp, root)
    }

    fn has(nodes: &[TreeNodeDto], id: &str, is_dir: bool) -> bool {
        nodes.iter().any(|n| n.id == id && n.is_dir == is_dir)
    }

    #[test]
    fn code_first_scan_emits_tree_then_diffs_for_new_files() {
        let (_tmp, root) = sample();
        let code = Arc::new(CodeView::new(root.clone()));
        let rec = Arc::new(Rec::default());
        start(code.clone(), rec.clone(), |_| true);
        assert!(wait_until(Duration::from_secs(5), || !rec.trees.lock().unwrap().is_empty()), "mem://tree");
        let t = rec.trees.lock().unwrap()[0].clone();
        assert_eq!(t.root, root.to_string_lossy());
        assert!(has(&t.nodes, "", true) && has(&t.nodes, "src", true) && has(&t.nodes, "src/a.rs", false));
        assert_eq!(code.dto(), t, "get_tree gives the same tree");
        let json = serde_json::to_value(&t).unwrap();
        assert!(json["nodes"][0].get("isDir").is_some());

        // Churn in an ignored folder first: never reported.
        std::fs::create_dir_all(root.join("node_modules").join("pkg")).unwrap();
        std::fs::write(root.join("node_modules").join("pkg").join("x.js"), "").unwrap();
        std::fs::write(root.join("src").join("b.rs"), "").unwrap();
        let added = |rec: &Rec| rec.diffs.lock().unwrap().iter().any(|d| has(&d.added, "src/b.rs", false));
        assert!(wait_until(Duration::from_secs(5), || added(&rec)), "mem://tree-diff for the new file");
        std::fs::remove_file(root.join("src").join("a.rs")).unwrap();
        let removed = |rec: &Rec| rec.diffs.lock().unwrap().iter().any(|d| d.removed.iter().any(|r| r == "src/a.rs"));
        assert!(wait_until(Duration::from_secs(5), || removed(&rec)), "removal reported");
        let diffs = rec.diffs.lock().unwrap();
        assert!(diffs.iter().all(|d| !d.added.is_empty() || !d.removed.is_empty()), "no empty diff");
        assert!(diffs.iter().flat_map(|d| d.added.iter()).all(|n| !n.id.starts_with("node_modules")));
        assert!(has(&code.dto().nodes, "src/b.rs", false) && !has(&code.dto().nodes, "src/a.rs", false));
        assert_eq!(rec.trees.lock().unwrap().len(), 1, "mem://tree once");
    }

    #[test]
    fn code_root_missing_or_not_local_gives_an_empty_tree() {
        let (tmp, root) = sample();
        for (r, local) in [(tmp.path().join("nope"), true), (root.clone(), false)] {
            let code = Arc::new(CodeView::new(r.clone()));
            let rec = Arc::new(Rec::default());
            let h = start(code.clone(), rec.clone(), move |_| local).expect("thread");
            assert!(wait_until(Duration::from_secs(5), || h.is_finished()), "refused root: the thread ends");
            h.join().unwrap();
            assert!(rec.trees.lock().unwrap().is_empty(), "{r:?}");
            assert!(code.dto().nodes.is_empty());
        }
        assert!(check_root(&root, |_| true).is_ok());
        assert!(check_root(&root, |_| false).is_err(), "drive said not local");
        assert!(check_root(Path::new(r"\\server\share\code"), |_| true).is_err(), "UNC");
        assert!(check_root(Path::new(r"\\?\UNC\server\share\code"), |_| true).is_err(), "verbatim UNC");
        assert!(check_root(Path::new(r"Z:\mapped"), |d| d != 'Z').is_err(), "mapped drive");
        assert!(check_root(&tmp.path().join("nope"), |_| true).is_err(), "missing");
        assert!(check_root(Path::new(""), |_| true).is_err(), "no root configured");
    }

    #[test]
    fn drive_root_is_refused_as_code_root() {
        let roots: &[&str] = if cfg!(windows) { &[r"C:\", r"D:/", r"E:\"] } else { &["/"] };
        for &r in roots {
            let e = check_root(Path::new(r), |_| true).unwrap_err();
            assert!(e.contains("drive root"), "{r}: {e}");
        }
    }

    #[test]
    fn normalize_roots_drops_nested_and_duplicates() {
        let list: Vec<String> = [r"E:\Code", r"e:\code\", r"E:\Code\app", "", "rel", r"F:\Work"].map(String::from).to_vec();
        let (kept, notices) = normalize_roots(&list);
        if cfg!(windows) {
            assert_eq!(kept, vec![PathBuf::from(r"E:\Code"), PathBuf::from(r"F:\Work")]);
            assert_eq!(notices.len(), 4, "{notices:?}");
            let (k, _) = normalize_roots(&[r"  \\?\E:\Code ".to_string()]);
            assert_eq!(k, vec![PathBuf::from(r"E:\Code")]);
            for unc in [r"\\server\share\code", r"\\?\UNC\server\share\code", "//server/share/code"] {
                let (k, n) = normalize_roots(&[unc.to_string()]);
                assert!(k.is_empty(), "network share refused: {unc}");
                assert!(n.len() == 1 && n[0].contains("network share"), "{n:?}");
            }
            let (k, _) = normalize_roots(&[r"E:\Code".to_string(), r"E:\Codex".to_string()]);
            assert_eq!(k.len(), 2, "a sibling sharing a prefix is not nested");
            let (k, n) = normalize_roots(&[r"E:\Code\app".to_string(), r"E:\Code".to_string(), r"F:\".to_string(), r"E:\".to_string()]);
            assert_eq!(k, vec![PathBuf::from(r"E:\Code")], "inner listed first is still dropped; drive roots refused");
            assert_eq!(n.len(), 3, "{n:?}");
            assert!(n.iter().filter(|m| m.contains("drive root refused, pick a subfolder")).count() == 2);
        }
        assert!(normalize_roots(&[]).0.is_empty());
    }

    #[test]
    fn vet_roots_checks_new_roots_and_keeps_saved_ones() {
        let (tmp, root) = sample();
        let file = tmp.path().join("file.txt");
        std::fs::write(&file, "").unwrap();
        let gone = tmp.path().join("gone");
        let fresh = tmp.path().join("fresh");
        let saved = vec![gone.to_string_lossy().into_owned()];
        let (kept, notices) = vet_roots(vec![root.clone(), gone.clone(), fresh, file], &saved, |_| true);
        assert_eq!(kept, vec![root.clone(), gone], "a saved root is kept even if missing (the scanner skips it)");
        assert_eq!(notices.len(), 2, "{notices:?}");
        assert!(notices.iter().all(|n| n.contains("not found")), "{notices:?}");
        let (kept, notices) = vet_roots(vec![root.clone()], &[], |_| false);
        assert!(kept.is_empty(), "network drive refused");
        assert!(notices[0].contains("not a local drive"), "{notices:?}");
        if cfg!(windows) {
            let saved_upper = vec![root.to_string_lossy().to_uppercase()];
            assert_eq!(vet_roots(vec![root.clone()], &saved_upper, |_| false).0, vec![root], "saved: same key, not checked again");
        }
    }

    fn two_app_roots() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("one").join("app"), tmp.path().join("two").join("app"));
        for r in [&a, &b] {
            std::fs::create_dir_all(r.join("src")).unwrap();
            std::fs::write(r.join("src").join("a.rs"), "").unwrap();
        }
        (tmp, a, b)
    }

    #[test]
    fn codeset_prefixes_ids_and_labels() {
        let (_tmp, a, b) = two_app_roots();
        let set = CodeSet::new(Arc::new(Rec::default()), vec![a.clone(), b.clone()], |_| true);
        assert_eq!(set.dto(), TreeDto { root: String::new(), nodes: vec![] }.with_root(&a, &b), "unscanned: no node yet");
        set.scan_now();
        let t = set.dto();
        assert_eq!(t.root, format!("{}; {}", a.display(), b.display()));
        for id in ["app", "app/src", "app/src/a.rs", "app (2)", "app (2)/src", "app (2)/src/a.rs"] {
            assert!(t.nodes.iter().any(|n| n.id == id), "{id} in {:?}", t.nodes);
        }
        assert!(has(&t.nodes, "app", true) && has(&t.nodes, "app (2)/src/a.rs", false));
        assert!(t.nodes.iter().all(|n| !n.id.is_empty()), "no unprefixed root node");
        let empty = CodeSet::new(Arc::new(Rec::default()), vec![], |_| true);
        assert_eq!(empty.dto(), TreeDto { root: String::new(), nodes: vec![] });
    }

    impl TreeDto {
        fn with_root(mut self, a: &Path, b: &Path) -> TreeDto {
            self.root = format!("{}; {}", a.display(), b.display());
            self
        }
    }

    #[test]
    fn codeset_code_event_maps_into_the_right_root() {
        let (tmp, a, b) = two_app_roots();
        let set = CodeSet::new(Arc::new(Rec::default()), vec![a.clone(), b.clone()], |_| true);
        set.scan_now();
        let f2 = b.join("src").join("a.rs");
        let c = set.code_event(&ev("write", "pre", Some(&f2), Some("abcd1234"))).unwrap();
        assert_eq!((c.id.as_deref(), c.kind.as_str()), (Some("app (2)/src/a.rs"), "write"));
        let c = set.code_event(&ev("read", "pre", Some(&a.join("src").join("a.rs")), None)).unwrap();
        assert_eq!(c.id.as_deref(), Some("app/src/a.rs"));
        let c = set.code_event(&ev("read", "pre", Some(&tmp.path().join("x.rs")), None)).unwrap();
        assert_eq!((c.id, c.kind.as_str()), (None, "read"));
        assert!(set.code_event(&ev("read", "post", Some(&f2), None)).is_none());
        let empty = CodeSet::new(Arc::new(Rec::default()), vec![], |_| true);
        assert!(empty.code_event(&ev("bash", "pre", None, None)).is_none(), "no roots: nothing lit");
    }

    #[test]
    fn replace_emits_a_new_tree() {
        let (_tmp, a, b) = two_app_roots();
        let rec = Arc::new(Rec::default());
        let set = CodeSet::new(rec.clone(), vec![a.clone()], |_| true);
        set.start();
        let ok = |rec: &Rec, root: &Path, id: &str| {
            rec.trees.lock().unwrap().iter().any(|t| t.root == root.to_string_lossy() && has(&t.nodes, id, false))
        };
        assert!(wait_until(Duration::from_secs(5), || ok(&rec, &a, "app/src/a.rs")), "first root scanned");
        let old_stop = lock_entries(&set.entries)[0].stop.clone();
        set.replace(vec![b.clone()]);
        assert!(old_stop.load(Ordering::Relaxed), "old watcher told to stop");
        assert!(wait_until(Duration::from_secs(5), || ok(&rec, &b, "app/src/a.rs")), "new root's tree emitted");
        assert_eq!(set.dto().root, b.to_string_lossy());
        // The stopped root no longer reports changes.
        std::fs::write(a.join("src").join("late.rs"), "").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(rec.diffs.lock().unwrap().iter().all(|d| d.added.iter().all(|n| n.id != "app/src/late.rs")));
        // Diffs of the new root carry the prefix.
        std::fs::write(b.join("src").join("new.rs"), "").unwrap();
        let got = |rec: &Rec| rec.diffs.lock().unwrap().iter().any(|d| has(&d.added, "app/src/new.rs", false));
        assert!(wait_until(Duration::from_secs(5), || got(&rec)), "prefixed diff");
    }

    #[test]
    fn codeset_gives_each_root_a_share_of_the_node_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let (big, small) = (tmp.path().join("big"), tmp.path().join("small"));
        std::fs::create_dir_all(&big).unwrap();
        std::fs::create_dir_all(&small).unwrap();
        for i in 0..(MAX_NODES + 50) {
            std::fs::write(big.join(format!("f{i:05}.txt")), "").unwrap();
        }
        std::fs::write(small.join("s.txt"), "").unwrap();
        let set = CodeSet::new(Arc::new(Rec::default()), vec![big.clone(), small.clone()], |_| true);
        set.scan_now();
        let t = set.dto();
        assert!(t.nodes.len() <= MAX_NODES, "{}", t.nodes.len());
        assert!(has(&t.nodes, "big", true) && has(&t.nodes, "small", true) && has(&t.nodes, "small/s.txt", false));
        assert_eq!(t.nodes.iter().filter(|n| n.id.starts_with("big")).count(), MAX_NODES / 2);
        assert_eq!(set.roots(), vec![big, small]);
    }

    fn scanned() -> (tempfile::TempDir, PathBuf, CodeView) {
        let (tmp, root) = sample();
        let code = CodeView::new(root.clone());
        code.scan_now();
        (tmp, root, code)
    }

    fn ev(ty: &str, phase: &str, file: Option<&Path>, session: Option<&str>) -> Value {
        let mut v = serde_json::json!({"kind": "event", "type": ty, "phase": phase, "tool": "x"});
        if let Some(f) = file {
            v["file"] = Value::String(f.to_string_lossy().into_owned());
        }
        if let Some(s) = session {
            v["session"] = Value::String(s.into());
        }
        v
    }

    #[test]
    fn code_event_maps_brain_messages() {
        let (tmp, root, code) = scanned();
        let a = root.join("src").join("a.rs");
        let got = code.code_event(&ev("write", "pre", Some(&a), Some("abcd1234"))).unwrap();
        assert_eq!(
            got,
            CodeEventDto {
                id: Some("src/a.rs".into()),
                kind: "write".into(),
                session: Some("abcd1234".into()),
                tool: Some("x".into()),
                file: Some(a.to_string_lossy().into_owned()),
                detail: None,
            }
        );
        // Detail is kept for the live stream, cut to 160 characters.
        let mut long = ev("bash", "pre", None, None);
        long["detail"] = Value::String("y".repeat(400));
        assert_eq!(code.code_event(&long).unwrap().detail.map(|d| d.chars().count()), Some(160));
        // Other spelling, pruned file -> nearest kept ancestor.
        let spelled = PathBuf::from(root.to_string_lossy().to_uppercase().replace('\\', "/")).join("SRC").join("node_modules").join("z.js");
        assert_eq!(code.code_event(&ev("read", "pre", Some(&spelled), None)).unwrap().id.as_deref(), Some("src"));
        // Outside the root, or no file.
        let outside = tmp.path().join("elsewhere.rs");
        let o = code.code_event(&ev("read", "pre", Some(&outside), Some("s"))).unwrap();
        assert_eq!((o.id, o.kind.as_str()), (None, "read"));
        let b = code.code_event(&ev("bash", "pre", None, Some("abcd1234"))).unwrap();
        assert_eq!((b.id, b.kind.as_str()), (None, "bash"));
        let mut null_file = ev("think", "pre", None, None);
        null_file["file"] = Value::Null;
        assert_eq!(code.code_event(&null_file).unwrap().kind, "think");
        // Unknown type: `think`, as the brain does. Long session: 8 chars.
        let u = code.code_event(&ev("weird", "pre", None, Some("0123456789abcdef"))).unwrap();
        assert_eq!((u.kind.as_str(), u.session.as_deref()), ("think", Some("01234567")));
        // Not an event, or not `pre`.
        assert!(code.code_event(&ev("read", "post", Some(&a), None)).is_none());
        assert!(code.code_event(&serde_json::json!({"kind": "hello"})).is_none());
        assert!(code.code_event(&serde_json::json!({"kind": "tree", "phase": "pre"})).is_none());
        let mut no_kind = ev("read", "pre", Some(&a), None);
        no_kind.as_object_mut().unwrap().remove("kind");
        assert!(code.code_event(&no_kind).is_none());
        // Before the first scan: still emitted, unlit.
        let fresh = CodeView::new(root.clone());
        assert_eq!(fresh.code_event(&ev("read", "pre", Some(&a), None)).unwrap().id, None);
    }

    #[test]
    fn code_paths_and_rescan_give_diffs() {
        let (_tmp, root, code) = scanned();
        std::fs::write(root.join("src").join("b.rs"), "").unwrap();
        std::fs::remove_file(root.join("src").join("a.rs")).unwrap();
        let d = code.apply_paths(&BTreeSet::from([root.join("src").join("a.rs"), root.join("src").join("b.rs")]));
        assert_eq!(d.added, vec![TreeNode { id: "src/b.rs".into(), is_dir: false }]);
        assert_eq!(d.removed, vec!["src/a.rs".to_string()]);
        // Same paths again: nothing.
        let d = code.apply_paths(&BTreeSet::from([root.join("src").join("b.rs")]));
        assert!(d.added.is_empty() && d.removed.is_empty());

        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join("lib").join("c.rs"), "").unwrap();
        std::fs::remove_file(root.join("src").join("b.rs")).unwrap();
        let d = code.rescan();
        let added: Vec<&str> = d.added.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(added, vec!["lib", "lib/c.rs"]);
        assert_eq!(d.removed, vec!["src/b.rs".to_string()]);
        assert!(code.rescan().added.is_empty() && code.rescan().removed.is_empty());
    }

    #[test]
    fn code_watch_filter_drops_ignored_and_outside_paths() {
        let root = PathBuf::from(r"C:\code");
        assert!(relevant(&root.join("src").join("a.rs"), &root));
        assert!(!relevant(&root, &root), "the root itself");
        assert!(!relevant(&root.join("node_modules").join("x.js"), &root));
        assert!(!relevant(&root.join("app").join("target").join("debug").join("a.o"), &root));
        assert!(!relevant(&root.join(".git").join("index"), &root));
        assert!(!relevant(Path::new(r"C:\other\a.rs"), &root));
        let deep: PathBuf = (0..11).map(|i| format!("d{i}")).collect();
        assert!(!relevant(&root.join(&deep), &root), "beyond MAX_DEPTH");
        let ok: PathBuf = (0..10).map(|i| format!("d{i}")).collect();
        assert!(relevant(&root.join(&ok), &root));
    }

    #[test]
    fn code_batch_switches_to_rescan_when_too_big() {
        let mut b = CodeBatch::default();
        b.take(Change::Paths((0..MAX_BATCH).map(|i| PathBuf::from(format!("f{i}"))).collect()));
        assert!(!b.rescan);
        b.take(Change::Paths(vec![PathBuf::from("one-more")]));
        assert!(b.rescan && b.paths.is_empty());
        b.take(Change::Paths(vec![PathBuf::from("later")]));
        assert!(b.paths.is_empty(), "a rescan covers everything");
    }
    #[test]
    fn code_watch_keeps_only_creations_removals_renames_and_rescans() {
        use notify::event::{AccessKind, CreateKind, DataChange, EventKind, Flag, MetadataKind, ModifyKind, RemoveKind, RenameMode};
        let root = PathBuf::from(r"C:\code");
        let f = root.join("src").join("a.rs");
        let ev = |k: EventKind| Ok(notify::Event::new(k).add_path(f.clone()));
        for k in [
            EventKind::Modify(ModifyKind::Any),
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
            EventKind::Modify(ModifyKind::Metadata(MetadataKind::WriteTime)),
            EventKind::Access(AccessKind::Any),
            EventKind::Any,
            EventKind::Other,
        ] {
            assert!(classify(ev(k), &root).is_none(), "{k:?} dropped");
        }
        for k in [
            EventKind::Create(CreateKind::File),
            EventKind::Remove(RemoveKind::Any),
            EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
        ] {
            assert!(matches!(classify(ev(k), &root), Some(Change::Paths(p)) if p == vec![f.clone()]), "{k:?} kept");
        }
        let ignored = Ok(notify::Event::new(EventKind::Create(CreateKind::File)).add_path(root.join("target").join("x")));
        assert!(classify(ignored, &root).is_none());
        let overflow = Ok(notify::Event::new(EventKind::Modify(ModifyKind::Any)).set_flag(Flag::Rescan));
        assert!(matches!(classify(overflow, &root), Some(Change::Rescan)));
        assert!(matches!(classify(Err(notify::Error::generic("x")), &root), Some(Change::Rescan)));
    }

    #[test]
    fn code_rescans_are_spaced_and_coalesced() {
        let t0 = Instant::now();
        let mut g = RescanGate::default();
        assert_eq!(g.wait(t0), None);
        assert!(!g.ask(false, t0), "nothing asked");
        assert!(g.ask(true, t0), "first rescan runs at once");
        assert_eq!(g.wait(t0), None);
        let t1 = t0 + Duration::from_secs(2);
        assert!(!g.ask(true, t1), "cooling down");
        assert!(!g.ask(true, t1 + Duration::from_secs(1)), "piled up");
        assert_eq!(g.wait(t1), Some(Duration::from_secs(8)), "due at the end of the cooldown");
        assert!(!g.ask(false, t0 + Duration::from_secs(9)));
        let t2 = t0 + RESCAN_COOLDOWN;
        assert!(g.ask(false, t2), "one coalesced rescan when the cooldown ends");
        assert!(!g.ask(false, t2 + Duration::from_secs(30)), "and only one");
        assert_eq!(g.wait(t2), None);
    }
}
