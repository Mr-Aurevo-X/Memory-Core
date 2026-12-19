//! DTOs sent to the webview and the Tauri commands.

use crate::live::{now_ms, Core, Emit, Live};
use memcore_core::events::{is_md_path, is_memory_path, norm_path, MemEvent, MemEventKind};
use memcore_core::graph::{build_graph, pretty_slug, EdgeTarget};
use memcore_core::health::{HealthKind, HealthReport};
use memcore_core::hooks::{self, HookState};
use memcore_core::memory::{MemType, Memory};
use memcore_core::spine::spine_order;
use memcore_core::stats::{glow, size_factor, Stat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

// ---------------------------------------------------------------- DTOs

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDto {
    pub id: String,
    pub project: String,
    pub name: String,
    pub description: String,
    pub mtype: String,
    pub color_key: String,
    pub is_index: bool,
    pub ghost: Option<String>,
    pub size: f32,
    pub glow: f32,
    pub recalls: u32,
    pub writes: u32,
    pub last_activity: Option<i64>,
    /// Ids of the memories an `ambiguous` ghost could mean; empty otherwise.
    pub candidates: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdgeDto {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectDto {
    pub slug: String,
    pub label: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphDto {
    pub nodes: Vec<NodeDto>,
    pub edges: Vec<EdgeDto>,
    pub projects: Vec<ProjectDto>,
    pub claude_md: Vec<String>,
    pub sessions: Vec<String>,
    /// Project slugs in vertebra order (`spine_order`: 30-day usage, stable for an hour).
    pub spine: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TreeNodeDto {
    /// Path relative to the code root, '/'-separated; "" = the root.
    pub id: String,
    pub is_dir: bool,
}

/// `get_tree` and `mem://tree`. `nodes` is empty until the first scan (or when the root is refused).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TreeDto {
    pub root: String,
    pub nodes: Vec<TreeNodeDto>,
}

/// `mem://tree-diff`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TreeDiffDto {
    pub added: Vec<TreeNodeDto>,
    pub removed: Vec<String>,
}

/// `mem://code`: one brain event (phase `pre`). `id` is the tree node (or its nearest kept
/// ancestor), `None` without a file or outside the code root.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodeEventDto {
    pub id: Option<String>,
    /// `read`, `write`, `bash` or `think`.
    pub kind: String,
    pub session: Option<String>,
    /// Tool name as the brain sent it (`Read`, `Bash`…), for the live action stream.
    #[serde(default)]
    pub tool: Option<String>,
    /// File as the brain sent it (absolute path), for the live action stream.
    #[serde(default)]
    pub file: Option<String>,
    /// Command, pattern or description, cut to 160 characters.
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDto {
    pub node: NodeDto,
    pub body: String,
    pub modified: Option<String>,
    pub origin_session: Option<String>,
    pub recalls: u32,
    pub writes: u32,
    pub last_recall: Option<i64>,
    pub last_write: Option<i64>,
    pub sessions: Vec<String>,
    pub links_out: Vec<String>,
    pub links_in: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthItemDto {
    /// `notRecalled`, `brokenLink`, `orphan`, `notInIndex`, `duplicate` or `missingPath`.
    pub kind: String,
    /// Node id of the memory, as in `NodeDto.id`.
    pub id: String,
    pub name: String,
    pub project: String,
    pub detail: String,
    /// Node id of the other memory (duplicates).
    pub other: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthDto {
    pub items: Vec<HealthItemDto>,
    pub coverage_days: u32,
    pub not_recalled_active: bool,
    /// Items per kind; every kind is present (0 when none).
    pub counts: HashMap<String, u32>,
}

/// Where the hooks buttons write, shown in the confirmation before acting.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HooksInfoDto {
    /// `absent`, `installed` or `stale` (entries present but out of date: "Repair hooks").
    pub state: HookState,
    pub settings: String,
    pub backups: String,
}

/// Position and size of the compact window, in physical pixels.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// `default` on the struct: every missing field takes its default, so older files load.
/// Unknown keys (e.g. the old `compactFilter`, never written by any UI) are ignored.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsDto {
    /// Project slugs hidden in compact mode; empty = everything shown.
    pub hidden_projects: Vec<String>,
    pub nicknames: HashMap<String, String>,
    pub compact_bounds: Option<Bounds>,
    pub click_through: bool,
    pub shortcut: String,
    pub autostart: bool,
    /// Roots of the code tree shown in the overview; empty = no code tree.
    pub code_roots: Vec<String>,
    /// Mascot at the base of the brain: a file path or `builtin:<name>`; `None` = nothing drawn.
    pub mascot: Option<String>,
    /// Old single-root key: read for migration only, never written.
    #[serde(skip_serializing)]
    pub code_root: Option<String>,
}

impl Default for SettingsDto {
    fn default() -> Self {
        SettingsDto {
            hidden_projects: Vec::new(),
            nicknames: HashMap::new(),
            compact_bounds: None,
            click_through: false,
            shortcut: "Ctrl+Alt+M".into(),
            autostart: false,
            code_roots: Vec::new(),
            mascot: None,
            code_root: None,
        }
    }
}

impl SettingsDto {
    fn file(data: &Path) -> PathBuf {
        data.join("settings.json")
    }

    /// Missing or unreadable file -> defaults. An invalid file is first renamed
    /// `settings.json.invalid-<ms>` so that the next save never overwrites it silently.
    pub fn load(data: &Path) -> SettingsDto {
        let file = Self::file(data);
        let Ok(bytes) = std::fs::read(&file) else { return SettingsDto::default() };
        let parsed = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|t| serde_json::from_str::<SettingsDto>(t.trim_start_matches('\u{feff}')).ok());
        if let Some(mut s) = parsed {
            if let Some(old) = s.code_root.take() {
                if s.code_roots.is_empty() && !old.trim().is_empty() {
                    s.code_roots = vec![old];
                }
            }
            return s;
        }
        let aside = data.join(format!("settings.json.invalid-{}", now_ms()));
        match std::fs::rename(&file, &aside) {
            Ok(()) => crate::live::log(&format!("invalid settings set aside: {}", aside.display())),
            Err(e) => crate::live::log(&format!("invalid settings not set aside: {e}")),
        }
        SettingsDto::default()
    }

    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = data.join("settings.json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, Self::file(data))
    }
}

/// Changes the settings in memory and on disk (`<data>/settings.json`).
pub fn update_settings(live: &Live, change: impl FnOnce(&mut SettingsDto)) -> Result<SettingsDto, String> {
    let mut core = live.lock();
    let mut next = core.settings.clone();
    change(&mut next);
    next.save(&core.paths.data).map_err(|e| format!("settings not saved: {e}"))?;
    core.settings = next.clone();
    Ok(next)
}

/// Result of a code-roots change: the roots kept and why the others were dropped.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RootsDto {
    pub roots: Vec<String>,
    pub notices: Vec<String>,
}

/// Settings changes shared by the Tauri commands and the web layer. Each one saves, then reloads.
pub mod api {
    use super::*;

    pub fn get_settings(live: &Live) -> SettingsDto {
        live.lock().settings.clone()
    }

    /// Projects hidden in compact mode (only this field changes).
    pub fn set_hidden_projects(live: &Live, slugs: Vec<String>) -> Result<(), String> {
        let mut slugs = slugs;
        slugs.sort();
        slugs.dedup();
        update_settings(live, |s| s.hidden_projects = slugs)?;
        live.reload_settings();
        Ok(())
    }

    /// Roots of the code tree: normalized (see `normalize_roots`), the new ones checked for real
    /// (`vet_roots`: existing folder on a local drive), saved, applied at once.
    pub fn set_code_roots(live: &Live, roots: Vec<String>) -> Result<RootsDto, String> {
        let (kept, mut notices) = crate::code::normalize_roots(&roots);
        let saved = live.lock().settings.code_roots.clone();
        let (kept, vet_notices) = crate::code::vet_roots(kept, &saved, crate::live::drive_is_local);
        notices.extend(vet_notices);
        let kept: Vec<String> = kept.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        update_settings(live, |s| s.code_roots = kept.clone())?;
        live.reload_settings();
        Ok(RootsDto { roots: kept, notices })
    }

    /// Mascot: `None` or empty = nothing drawn; else `builtin:<name>` or a file path, checked before saving.
    pub fn set_mascot(live: &Live, value: Option<String>) -> Result<(), String> {
        let value = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if let Some(v) = &value {
            crate::mascot::load_mascot(v, &crate::mascot::ui_dir())?;
        }
        update_settings(live, |s| s.mascot = value.clone())?;
        live.reload_settings();
        Ok(())
    }

    /// The mascot to draw; an unreadable one is an error (the map keeps working without it).
    pub fn get_mascot(live: &Live) -> Result<Option<crate::mascot::MascotDto>, String> {
        let value = live.lock().settings.mascot.clone();
        match value {
            None => Ok(None),
            Some(v) => crate::mascot::load_mascot(&v, &crate::mascot::ui_dir()).map(Some),
        }
    }

    /// Names of the bundled mascots, for the Settings picker.
    pub fn list_mascots() -> Vec<String> {
        crate::mascot::list_builtin(&crate::mascot::ui_dir())
    }

    pub fn get_memory(live: &Live, path: &str) -> Result<MemoryDto, String> {
        memory_dto(&live.lock(), path, now_ms()).ok_or_else(|| "memory not found".into())
    }

    pub fn hooks_status(live: &Live) -> Result<HookState, String> {
        let paths = live.lock().paths.clone();
        hooks::hooks_status(&paths.settings, &paths.hook_exe).map_err(|e| e.to_string())
    }

    pub fn hooks_info(live: &Live) -> Result<HooksInfoDto, String> {
        let paths = live.lock().paths.clone();
        Ok(HooksInfoDto {
            state: hooks::hooks_status(&paths.settings, &paths.hook_exe).map_err(|e| e.to_string())?,
            settings: id_of(&paths.settings),
            backups: id_of(&paths.backups()),
        })
    }

    /// Installs or repairs. Returns the backup path, or `None` when nothing had to be written.
    pub fn hooks_install(live: &Live) -> Result<Option<String>, String> {
        let paths = live.lock().paths.clone();
        if !paths.hook_exe.is_file() {
            return Err(format!("hook relay not found: {}", paths.hook_exe.display()));
        }
        hooks::install_hooks(&paths.settings, &paths.hook_exe, &paths.backups())
            .map(|b| b.as_deref().map(id_of))
            .map_err(|e| e.to_string())
    }

    /// Returns the backup path, or `None` when nothing had to be written.
    pub fn hooks_uninstall(live: &Live) -> Result<Option<String>, String> {
        let paths = live.lock().paths.clone();
        hooks::uninstall_hooks(&paths.settings, &paths.backups())
            .map(|b| b.as_deref().map(id_of))
            .map_err(|e| e.to_string())
    }

    /// Blocking: scans every body.
    pub fn search(live: &Live, query: &str) -> Vec<String> {
        search_ids(&live.lock(), query)
    }

    /// Opens a memory or a known `CLAUDE.md` with `open`; any other path is refused.
    pub fn open_in_editor(live: &Live, path: &str, open: impl FnOnce(&str) -> Result<(), String>) -> Result<(), String> {
        let allowed = {
            let core = live.lock();
            may_open(path, &core.paths.projects, &claude_md_list(&core))
        };
        if !allowed {
            return Err("open refused: not a memory nor a CLAUDE.md".into());
        }
        open(path)
    }
}

// ---------------------------------------------------------------- graph building

fn type_keys(t: MemType) -> (&'static str, &'static str) {
    match t {
        MemType::User => ("user", "green"),
        MemType::Feedback => ("feedback", "orange"),
        MemType::Project => ("project", "cyan"),
        MemType::Reference => ("reference", "violet"),
        MemType::Unknown => ("unknown", "grey"),
    }
}

fn id_of(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn node_dto(m: &Memory, stat: Option<&Stat>, mtime: Option<i64>, now: i64) -> NodeDto {
    let (mtype, color) = type_keys(m.mtype);
    let st = stat.cloned().unwrap_or_default();
    let last_activity = [st.last_recall, st.last_write, mtime].into_iter().flatten().max();
    NodeDto {
        id: id_of(&m.path),
        project: m.project.clone(),
        name: m.name.clone(),
        description: m.description.clone(),
        mtype: mtype.into(),
        color_key: color.into(),
        is_index: m.is_index,
        ghost: None,
        size: size_factor(st.recalls),
        glow: glow(last_activity, now),
        recalls: st.recalls,
        writes: st.writes,
        last_activity,
        candidates: Vec::new(),
    }
}

fn ghost_dto(project: &str, wanted: &str, kind: &str, candidates: Vec<String>) -> NodeDto {
    NodeDto {
        id: format!("ghost:{project}:{wanted}"),
        project: project.into(),
        name: wanted.into(),
        description: String::new(),
        mtype: "unknown".into(),
        color_key: "grey".into(),
        is_index: false,
        ghost: Some(kind.into()),
        size: 1.0,
        glow: 0.3,
        recalls: 0,
        writes: 0,
        last_activity: None,
        candidates,
    }
}

/// Absolute path on a local drive (`C:\…` or `\\?\C:\…`), checked lexically: no
/// filesystem access, so a UNC/device path never triggers a network (SMB) lookup.
pub fn is_local_disk_path(p: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut comps = p.components();
        let disk = matches!(
            comps.next(),
            Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        );
        disk && matches!(comps.next(), Some(Component::RootDir))
    }
    #[cfg(not(windows))]
    {
        p.is_absolute()
    }
}

/// `~/.claude/CLAUDE.md` when it exists, then every distinct local `CLAUDE.md` seen loading.
/// Journal paths that are not local-disk absolute paths are dropped and never touched.
pub fn claude_md_list(core: &Core) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let home = core.paths.home_claude_md().filter(|p| is_local_disk_path(p) && p.is_file());
    let loaded = core
        .journal
        .events()
        .iter()
        .filter(|e| e.kind == MemEventKind::ClaudeMdLoad)
        .filter_map(|e| e.path.clone())
        .filter(|p| is_local_disk_path(p));
    for p in home.into_iter().chain(loaded) {
        let s = id_of(&p);
        if seen.insert(norm_path(&s)) {
            out.push(s);
        }
    }
    out
}

/// Adds a ghost once (same project + name = same ghost) and returns its id.
fn push_ghost(nodes: &mut Vec<NodeDto>, seen: &mut BTreeSet<String>, ghost: NodeDto) -> String {
    let id = ghost.id.clone();
    if seen.insert(id.clone()) {
        nodes.push(ghost);
    }
    id
}

pub fn graph_dto(core: &Core, now: i64) -> GraphDto {
    let g = build_graph(core.cache.memories());
    let stats = core.journal.aggregate();
    let mut nodes: Vec<NodeDto> = g
        .nodes
        .iter()
        .map(|m| {
            let id = id_of(&m.path);
            let mtime = core.cache.get(&id).and_then(|c| c.mtime_ms);
            node_dto(m, stats.get(&norm_path(&id)), mtime, now)
        })
        .collect();
    let project_of: HashMap<String, String> =
        g.nodes.iter().map(|m| (norm_path(&id_of(&m.path)), m.project.clone())).collect();

    let mut ghosts = BTreeSet::new();
    let mut seen_edges = BTreeSet::new();
    let mut edges = Vec::new();
    for e in &g.edges {
        let from = id_of(&e.from);
        let project = project_of.get(&norm_path(&from)).cloned().unwrap_or_default();
        let to = match &e.to {
            EdgeTarget::Node(p) => id_of(p),
            EdgeTarget::Missing(w) => push_ghost(&mut nodes, &mut ghosts, ghost_dto(&project, w, "missing", Vec::new())),
            EdgeTarget::Ambiguous(w, cands) => {
                let ids = cands.iter().map(|p| id_of(p)).collect();
                push_ghost(&mut nodes, &mut ghosts, ghost_dto(&project, w, "ambiguous", ids))
            }
        };
        let edge = EdgeDto { from, to };
        if seen_edges.insert(edge.clone()) {
            edges.push(edge);
        }
    }

    let projects = g
        .projects
        .iter()
        .map(|slug| ProjectDto {
            slug: slug.clone(),
            label: pretty_slug(slug, &core.settings.nicknames),
            count: g.nodes.iter().filter(|m| &m.project == slug && !m.is_index).count(),
        })
        .collect();

    let spine = spine_slugs(core, &g.projects, now);
    GraphDto { nodes, edges, projects, claude_md: claude_md_list(core), sessions: core.sessions.active(now), spine }
}

/// Recalls + writes of the last 30 days per project slug (keys as in `projects`), from the journal.
pub fn project_usage(core: &Core, projects: &[String], now: i64) -> HashMap<String, u32> {
    let by_lower: HashMap<String, &String> = projects.iter().map(|p| (p.to_lowercase(), p)).collect();
    let since = now - USAGE_WINDOW_MS;
    let mut usage: HashMap<String, u32> = HashMap::new();
    for e in core.journal.events() {
        if e.ts_ms < since || !matches!(e.kind, MemEventKind::Recall | MemEventKind::Write | MemEventKind::Create) {
            continue;
        }
        let Some(p) = &e.path else { continue };
        let ps = p.to_string_lossy();
        if !is_memory_path(&ps, &core.paths.projects) {
            continue;
        }
        // `<projects>/<slug>/memory/<file>.md`: the slug is the third segment from the end.
        let n = norm_path(&ps);
        let Some(slug) = n.rsplit('/').nth(2) else { continue };
        if let Some(key) = by_lower.get(slug) {
            *usage.entry((*key).clone()).or_default() += 1;
        }
    }
    usage
}

const USAGE_WINDOW_MS: i64 = 30 * 86_400_000;

/// Vertebra order; the previous order is kept in `Core::spine` (stable for an hour).
fn spine_slugs(core: &Core, projects: &[String], now: i64) -> Vec<String> {
    let usage = project_usage(core, projects, now);
    let mut prev = core.spine.lock().unwrap_or_else(|p| p.into_inner());
    let order = spine_order(projects, &usage, now, prev.as_ref());
    let slugs = order.slugs.clone();
    *prev = Some(order);
    slugs
}

pub const HEALTH_KINDS: [HealthKind; 6] = [
    HealthKind::NotRecalled,
    HealthKind::BrokenLink,
    HealthKind::Orphan,
    HealthKind::NotInIndex,
    HealthKind::Duplicate,
    HealthKind::MissingPath,
];

pub fn health_kind_key(k: HealthKind) -> &'static str {
    match k {
        HealthKind::NotRecalled => "notRecalled",
        HealthKind::BrokenLink => "brokenLink",
        HealthKind::Orphan => "orphan",
        HealthKind::NotInIndex => "notInIndex",
        HealthKind::Duplicate => "duplicate",
        HealthKind::MissingPath => "missingPath",
    }
}

/// Shapes a report; `nodes` (the graph's memories) give each item its name and project.
pub fn health_dto(report: &HealthReport, nodes: &[Memory]) -> HealthDto {
    let by_path: HashMap<String, &Memory> = nodes.iter().map(|m| (norm_path(&id_of(&m.path)), m)).collect();
    let items: Vec<HealthItemDto> = report
        .items
        .iter()
        .map(|i| {
            let id = id_of(&i.memory);
            let m = by_path.get(&norm_path(&id));
            HealthItemDto {
                kind: health_kind_key(i.kind).into(),
                name: m.map(|m| m.name.clone()).unwrap_or_default(),
                project: m.map(|m| m.project.clone()).unwrap_or_default(),
                id,
                detail: i.detail.clone(),
                other: i.other.as_deref().map(id_of),
            }
        })
        .collect();
    let mut counts: HashMap<String, u32> = HEALTH_KINDS.iter().map(|k| (health_kind_key(*k).to_string(), 0)).collect();
    for i in &report.items {
        *counts.entry(health_kind_key(i.kind).to_string()).or_default() += 1;
    }
    HealthDto { items, coverage_days: report.coverage_days, not_recalled_active: report.not_recalled_active, counts }
}

pub fn memory_dto(core: &Core, path: &str, now: i64) -> Option<MemoryDto> {
    let cached = core.cache.get(path)?;
    let g = graph_dto(core, now);
    let id = id_of(&cached.mem.path);
    let node = g.nodes.into_iter().find(|n| n.id == id)?;
    let st = core.journal.aggregate().remove(&norm_path(&id)).unwrap_or_default();
    Some(MemoryDto {
        body: cached.mem.body.clone(),
        modified: cached.mem.modified.clone(),
        origin_session: cached.mem.origin_session.clone(),
        recalls: st.recalls,
        writes: st.writes,
        last_recall: st.last_recall,
        last_write: st.last_write,
        sessions: st.sessions,
        links_out: g.edges.iter().filter(|e| e.from == id).map(|e| e.to.clone()).collect(),
        links_in: g.edges.iter().filter(|e| e.to == id).map(|e| e.from.clone()).collect(),
        node,
    })
}

/// Ids of the memories whose name, description or body contains `query`, ignoring case.
/// An empty query matches nothing.
pub fn search_ids(core: &Core, query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = core
        .cache
        .memories()
        .iter()
        .filter(|m| [&m.name, &m.description, &m.body].iter().any(|s| s.to_lowercase().contains(&q)))
        .map(|m| id_of(&m.path))
        .collect();
    out.sort();
    out
}

/// Memory files, or a `CLAUDE.md` from `claude_md` (the graph's list). Local-disk
/// absolute `.md` paths only, no `..`; all lexical checks run before any filesystem access.
pub fn may_open(path: &str, projects: &Path, claude_md: &[String]) -> bool {
    let p = Path::new(path);
    if !is_md_path(path) || !is_local_disk_path(p) || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let known_claude_md = claude_md.iter().any(|c| norm_path(c) == norm_path(path));
    (known_claude_md || is_memory_path(path, projects)) && p.is_file()
}

// ---------------------------------------------------------------- emission

pub struct TauriEmit(pub AppHandle);

impl Emit for TauriEmit {
    fn graph(&self, g: &GraphDto) {
        let _ = self.0.emit("mem://graph", g);
    }
    fn event(&self, e: &MemEvent) {
        let _ = self.0.emit("mem://event", e);
    }
    fn brain(&self, online: bool) {
        let _ = self.0.emit("mem://brain", online);
    }
    fn health(&self, h: &HealthDto) {
        let _ = self.0.emit("mem://health", h);
    }
    fn tree(&self, t: &TreeDto) {
        let _ = self.0.emit("mem://tree", t);
    }
    fn tree_diff(&self, d: &TreeDiffDto) {
        let _ = self.0.emit("mem://tree-diff", d);
    }
    fn code(&self, c: &CodeEventDto) {
        let _ = self.0.emit("mem://code", c);
    }
    fn scan(&self, s: &memcore_core::codescan::CodeScan) {
        let _ = self.0.emit("mem://scan", s);
    }
    fn settings(&self, s: &SettingsDto) {
        let _ = self.0.emit("mem://settings", s);
    }
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub fn get_graph(live: State<'_, Live>) -> GraphDto {
    live.graph()
}

/// Off the main thread: the "missing paths" check touches the (local) disk.
#[tauri::command]
pub async fn get_health(live: State<'_, Live>) -> Result<HealthDto, String> {
    let l = live.inner().clone();
    tauri::async_runtime::spawn_blocking(move || l.health())
        .await
        .map_err(|e| format!("health check interrupted: {e}"))
}

#[tauri::command]
pub fn get_memory(live: State<'_, Live>, path: String) -> Result<MemoryDto, String> {
    api::get_memory(&live, &path)
}

#[tauri::command]
pub async fn run_backfill(live: State<'_, Live>) -> Result<usize, String> {
    let l = live.inner().clone();
    tauri::async_runtime::spawn_blocking(move || l.backfill_now())
        .await
        .map_err(|e| format!("catch-up interrupted: {e}"))
}

#[tauri::command]
pub fn hooks_status(live: State<'_, Live>) -> Result<HookState, String> {
    api::hooks_status(&live)
}

#[tauri::command]
pub fn hooks_info(live: State<'_, Live>) -> Result<HooksInfoDto, String> {
    api::hooks_info(&live)
}

#[tauri::command]
pub fn hooks_install(live: State<'_, Live>) -> Result<Option<String>, String> {
    api::hooks_install(&live)
}

#[tauri::command]
pub fn hooks_uninstall(live: State<'_, Live>) -> Result<Option<String>, String> {
    api::hooks_uninstall(&live)
}

/// Off the main thread: the search scans every body.
#[tauri::command]
pub async fn search(live: State<'_, Live>, query: String) -> Result<Vec<String>, String> {
    let l = live.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api::search(&l, &query))
        .await
        .map_err(|e| format!("search interrupted: {e}"))
}

#[tauri::command]
pub fn open_in_editor(app: AppHandle, live: State<'_, Live>, path: String) -> Result<(), String> {
    api::open_in_editor(&live, &path, |p| {
        app.opener().open_path(p, None::<&str>).map_err(|e| format!("cannot open: {e}"))
    })
}

#[tauri::command]
pub fn get_settings(live: State<'_, Live>) -> SettingsDto {
    api::get_settings(&live)
}

/// Projects hidden in compact mode (only this field changes).
#[tauri::command]
pub fn set_hidden_projects(live: State<'_, Live>, slugs: Vec<String>) -> Result<(), String> {
    api::set_hidden_projects(&live, slugs)
}

/// Code tree roots (several allowed); returns the kept roots and the notices for the dropped ones.
#[tauri::command]
pub fn set_code_roots(live: State<'_, Live>, roots: Vec<String>) -> Result<RootsDto, String> {
    api::set_code_roots(&live, roots)
}

/// Mascot setting: `null`, `builtin:<name>` or a file path (validated before saving).
#[tauri::command]
pub fn set_mascot(live: State<'_, Live>, value: Option<String>) -> Result<(), String> {
    api::set_mascot(&live, value)
}

#[tauri::command]
pub fn get_mascot(live: State<'_, Live>) -> Result<Option<crate::mascot::MascotDto>, String> {
    api::get_mascot(&live)
}

#[tauri::command]
pub fn list_mascots() -> Vec<String> {
    api::list_mascots()
}

/// `"full"` or `"compact"`: shows that mode's window and hides the other.
#[tauri::command]
pub fn switch_mode(app: AppHandle, mode: String) -> Result<(), String> {
    let mode = crate::tray::Mode::parse(&mode).ok_or_else(|| format!("unknown mode: {mode}"))?;
    crate::tray::show_mode(&app, mode);
    Ok(())
}

/// Code tree of the overview (empty `nodes` until the first scan, which runs on its own thread).
#[tauri::command]
pub fn get_tree(live: State<'_, Live>) -> TreeDto {
    live.tree()
}

/// Figures of the "Code & memory" panel for the whole code root: the brain's own scan when it has one,
/// otherwise this app's walk (same rules). Reads the disk, so it runs off the main thread.
#[tauri::command]
pub async fn get_code_scan(live: State<'_, Live>) -> Result<Option<memcore_core::codescan::CodeScan>, String> {
    let l = live.inner().clone();
    tauri::async_runtime::spawn_blocking(move || l.code_scan()).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn brain_online(live: State<'_, Live>) -> bool {
    live.lock().brain_online
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const DRIVE_ROOT: &str = if cfg!(windows) { r"C:\" } else { "/" };
    const SHARE: &str = if cfg!(windows) { r"\\server\share\code" } else { "//server/share/code" };

    #[test]
    fn may_open_only_memories_and_claude_md() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join("projects");
        let mem_dir = projects.join("P").join("memory");
        std::fs::create_dir_all(&mem_dir).unwrap();
        let mem = mem_dir.join("a.md");
        let claude = tmp.path().join("CLAUDE.md");
        let other = tmp.path().join("evil.md");
        for f in [&mem, &claude, &other] {
            std::fs::write(f, "x").unwrap();
        }
        let other_claude = tmp.path().join("sub").join("CLAUDE.md");
        std::fs::create_dir_all(other_claude.parent().unwrap()).unwrap();
        std::fs::write(&other_claude, "x").unwrap();
        let known = vec![claude.to_string_lossy().into_owned()];
        assert!(may_open(&mem.to_string_lossy(), &projects, &known));
        assert!(may_open(&claude.to_string_lossy(), &projects, &known));
        assert!(!may_open(&other_claude.to_string_lossy(), &projects, &known), "CLAUDE.md not in the list");
        assert!(!may_open(&other.to_string_lossy(), &projects, &known));
        assert!(!may_open(&mem_dir.join("missing.md").to_string_lossy(), &projects, &known));
        let sneaky = projects.join("..").join("memory").join("a.md");
        assert!(!may_open(&sneaky.to_string_lossy(), &projects, &known));
        assert!(!may_open("memory/a.md", &projects, &known), "relative path");
        // A listed path that is not a `.md` file is never opened (e.g. an executable).
        let exe = tmp.path().join("run.exe");
        std::fs::write(&exe, "x").unwrap();
        let listed = vec![exe.to_string_lossy().into_owned()];
        assert!(!may_open(&exe.to_string_lossy(), &projects, &listed), "not .md");
    }

    #[cfg(windows)]
    #[test]
    fn unc_and_device_paths_are_never_local() {
        for p in [
            r"\\evil.example\s\CLAUDE.md",
            r"\\?\UNC\evil.example\s\CLAUDE.md",
            r"\\.\pipe\CLAUDE.md",
            r"C:CLAUDE.md",
            r"\CLAUDE.md",
        ] {
            assert!(!is_local_disk_path(Path::new(p)), "{p}");
            let unc_list = vec![p.to_string()];
            assert!(!may_open(p, Path::new(r"C:\x\projects"), &unc_list), "{p}");
        }
        assert!(is_local_disk_path(Path::new(r"C:\Users\x\CLAUDE.md")));
        assert!(is_local_disk_path(Path::new(r"\\?\C:\Users\x\CLAUDE.md")));
    }

    #[test]
    fn graph_dto_shapes_nodes_ghosts_projects_and_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join(".claude").join("projects");
        let dir = projects.join("C--Projects").join("memory");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(tmp.path().join(".claude").join("CLAUDE.md"), "x").unwrap();
        std::fs::write(dir.join("MEMORY.md"), "- [[a]]\n").unwrap();
        std::fs::write(dir.join("a.md"), "---\nname: a\nmetadata:\n  type: feedback\n---\nsee [[b]] and [[nowhere]]\n").unwrap();
        std::fs::write(dir.join("b.md"), "---\nname: b\ntype: user\n---\nbody b\n").unwrap();
        let paths = crate::live::Paths {
            projects: projects.clone(),
            settings: tmp.path().join("settings.json"),
            data: tmp.path().join("data"),
            hook_exe: tmp.path().join("memcore-hook.exe"),
            port: 0,
        };
        let (mut core, needs_backfill) = Core::open(paths).unwrap();
        assert!(needs_backfill);
        core.settings.nicknames.insert("C--Projects".into(), "Projects".into());
        let b = dir.join("b.md");
        let now = now_ms();
        core.ingest(vec![MemEvent {
            kind: MemEventKind::Recall,
            path: Some(b.clone()),
            session: Some("s1".into()),
            ts_ms: now,
            tool_use_id: Some("t1".into()),
            detail: None,
        }]);

        let g = graph_dto(&core, now);
        assert_eq!(g.nodes.len(), 4, "MEMORY.md, a, b, ghost");
        let a = g.nodes.iter().find(|n| n.name == "a").unwrap();
        assert_eq!((a.mtype.as_str(), a.color_key.as_str()), ("feedback", "orange"));
        let bn = g.nodes.iter().find(|n| n.name == "b").unwrap();
        assert_eq!((bn.color_key.as_str(), bn.recalls), ("green", 1));
        assert_eq!(bn.size, 2.0);
        assert_eq!(bn.glow, 1.0);
        let ghost = g.nodes.iter().find(|n| n.ghost.is_some()).unwrap();
        assert_eq!(ghost.id, "ghost:C--Projects:nowhere");
        assert_eq!((ghost.ghost.as_deref(), ghost.color_key.as_str()), (Some("missing"), "grey"));
        assert!(g.edges.contains(&EdgeDto { from: a.id.clone(), to: bn.id.clone() }));
        assert!(g.edges.contains(&EdgeDto { from: a.id.clone(), to: ghost.id.clone() }));
        assert_eq!(g.projects.len(), 1);
        assert_eq!((g.projects[0].label.as_str(), g.projects[0].count), ("Projects", 2));
        assert_eq!(g.claude_md.len(), 1);
        if cfg!(windows) {
            core.ingest(vec![MemEvent {
                kind: MemEventKind::ClaudeMdLoad,
                path: Some(PathBuf::from(r"\\evil.example\s\CLAUDE.md")),
                session: Some("s1".into()),
                ts_ms: now,
                tool_use_id: None,
                detail: None,
            }]);
            assert_eq!(graph_dto(&core, now).claude_md.len(), 1, "UNC CLAUDE.md dropped");
        }
        assert_eq!(g.sessions, vec!["s1".to_string()]);

        let json = serde_json::to_value(&g).unwrap();
        assert!(json.get("claudeMd").is_some());
        assert!(json["nodes"][0].get("colorKey").is_some() && json["nodes"][0].get("lastActivity").is_some());

        let m = memory_dto(&core, &b.to_string_lossy(), now).unwrap();
        assert_eq!(m.body, "body b\n");
        assert_eq!(m.links_in, vec![a.id.clone()]);
        assert!(m.links_out.is_empty());
        assert_eq!(m.sessions, vec!["s1".to_string()]);
        assert!(memory_dto(&core, "nope.md", now).is_none());
    }

    fn core_with(files: &[(&str, &str, &str)]) -> (tempfile::TempDir, Core) {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join(".claude").join("projects");
        for (slug, file, text) in files {
            let dir = projects.join(slug).join("memory");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), text).unwrap();
        }
        let paths = crate::live::Paths {
            projects,
            settings: tmp.path().join("settings.json"),
            data: tmp.path().join("data"),
            hook_exe: tmp.path().join("memcore-hook.exe"),
            port: 0,
        };
        let (core, _) = Core::open(paths).unwrap();
        (tmp, core)
    }

    #[test]
    fn ambiguous_ghost_lists_its_candidates() {
        let (_tmp, core) = core_with(&[
            ("P1", "a.md", "---\nname: a\ntype: user\n---\nsee [[dup]]\n"),
            ("P2", "dup.md", "---\nname: dup\ntype: user\n---\none\n"),
            ("P3", "dup.md", "---\nname: dup\ntype: user\n---\ntwo\n"),
        ]);
        let g = graph_dto(&core, now_ms());
        let ghost = g.nodes.iter().find(|n| n.ghost.as_deref() == Some("ambiguous")).unwrap();
        assert_eq!(ghost.id, "ghost:P1:dup");
        let dups: Vec<&String> = g.nodes.iter().filter(|n| n.name == "dup" && n.ghost.is_none()).map(|n| &n.id).collect();
        assert_eq!(dups.len(), 2);
        let mut cands: Vec<&String> = ghost.candidates.iter().collect();
        cands.sort();
        let mut want = dups.clone();
        want.sort();
        assert_eq!(cands, want);
        assert!(g.nodes.iter().filter(|n| n.ghost.is_none()).all(|n| n.candidates.is_empty()));
        let json = serde_json::to_value(ghost).unwrap();
        assert_eq!(json["candidates"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn search_matches_name_description_and_body_ignoring_case() {
        let (_tmp, core) = core_with(&[
            ("P1", "codesign-rule.md", "---\nname: codesign-rule\ndescription: no signing\ntype: feedback\n---\nnothing\n"),
            ("P1", "desc.md", "---\nname: desc\ndescription: CODESIGN signature refused\ntype: user\n---\nx\n"),
            ("P1", "body.md", "---\nname: body\ntype: user\n---\nWe do not sign (CodeSign).\n"),
            ("P1", "other.md", "---\nname: other\ntype: user\n---\nunrelated\n"),
        ]);
        let hits = search_ids(&core, "  codesign ");
        let names: Vec<String> = hits
            .iter()
            .map(|id| Path::new(id).file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 3, "{names:?}");
        for n in ["codesign-rule", "desc", "body"] {
            assert!(names.iter().any(|x| x == n), "{n} in {names:?}");
        }
        assert!(search_ids(&core, "").is_empty());
        assert!(search_ids(&core, "   ").is_empty());
        assert!(search_ids(&core, "missing-xyz").is_empty());
    }

    #[test]
    fn settings_defaults_and_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let d = SettingsDto::load(tmp.path());
        assert_eq!(d.shortcut, "Ctrl+Alt+M");
        assert!(d.hidden_projects.is_empty() && !d.click_through && !d.autostart && d.compact_bounds.is_none());
        let mut s = d.clone();
        s.nicknames.insert("C--Projects".into(), "Projects".into());
        s.hidden_projects.push("C--Projects".into());
        s.compact_bounds = Some(Bounds { x: -1200, y: 40, width: 360, height: 380 });
        s.save(tmp.path()).unwrap();
        assert_eq!(SettingsDto::load(tmp.path()), s);
        let json = serde_json::to_value(&s).unwrap();
        for k in ["hiddenProjects", "compactBounds", "clickThrough", "shortcut", "autostart", "nicknames"] {
            assert!(json.get(k).is_some(), "{k}");
        }
        assert_eq!(json["compactBounds"]["width"], 360);
        assert!(json.get("compactFilter").is_none());
    }

    #[test]
    fn old_settings_file_loads_and_drops_compact_filter() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("settings.json"),
            "\u{feff}{\"compactFilter\":[\"P1\"],\"clickThrough\":true,\"nicknames\":{\"C--Projects\":\"Projects\"},\"shortcut\":\"Ctrl+Alt+K\"}",
        )
        .unwrap();
        let s = SettingsDto::load(tmp.path());
        assert!(s.click_through);
        assert_eq!(s.shortcut, "Ctrl+Alt+K");
        assert_eq!(s.nicknames.get("C--Projects").map(String::as_str), Some("Projects"));
        assert!(s.hidden_projects.is_empty(), "compactFilter ignored, nothing hidden");
        assert!(!s.autostart && s.compact_bounds.is_none());
    }

    #[test]
    fn invalid_settings_file_is_set_aside_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        std::fs::write(&file, "{\"nicknames\": {\"C--Projects\": \"Projects\"},, oops").unwrap();
        let s = SettingsDto::load(tmp.path());
        assert_eq!(s, SettingsDto::default());
        assert!(!file.exists(), "invalid file moved away");
        let aside: Vec<PathBuf> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("settings.json.invalid-"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), "{\"nicknames\": {\"C--Projects\": \"Projects\"},, oops");
        // A later save does not touch the set-aside copy.
        s.save(tmp.path()).unwrap();
        assert!(aside[0].exists());
        // Missing file: defaults, nothing set aside.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(SettingsDto::load(empty.path()), SettingsDto::default());
        assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
    }

    #[test]
    fn update_settings_changes_one_field_and_persists() {
        let (_tmp, core) = core_with(&[("P1", "a.md", "---\nname: a\ntype: user\n---\nx\n")]);
        let data = core.paths.data.clone();
        let live = Live::new(core, Arc::new(NoEmit));
        update_settings(&live, |s| s.shortcut = "Ctrl+Alt+K".into()).unwrap();
        let out = update_settings(&live, |s| s.hidden_projects = vec!["P1".into()]).unwrap();
        assert_eq!((out.shortcut.as_str(), out.hidden_projects.len()), ("Ctrl+Alt+K", 1));
        assert_eq!(SettingsDto::load(&data), out);
        assert_eq!(live.lock().settings, out);
    }

    #[test]
    fn api_mascot_set_get_and_refusal() {
        let (_tmp, core) = core_with(&[("P1", "a.md", "---\nname: a\ntype: user\n---\nx\n")]);
        let data = core.paths.data.clone();
        let live = Live::new(core, Arc::new(NoEmit));
        assert_eq!(api::get_mascot(&live).unwrap(), None);
        api::set_mascot(&live, Some("builtin:robot".into())).unwrap();
        assert_eq!(SettingsDto::load(&data).mascot.as_deref(), Some("builtin:robot"));
        assert_eq!(api::get_mascot(&live).unwrap().unwrap().kind, "sprite");
        // A refused value leaves the settings unchanged.
        assert!(api::set_mascot(&live, Some("Z:/no/such/file.png".into())).is_err());
        assert!(api::set_mascot(&live, Some("builtin:nope".into())).is_err());
        assert_eq!(live.lock().settings.mascot.as_deref(), Some("builtin:robot"));
        assert_eq!(SettingsDto::load(&data).mascot.as_deref(), Some("builtin:robot"));
        // Empty or blank clears it.
        api::set_mascot(&live, Some("  ".into())).unwrap();
        assert_eq!(live.lock().settings.mascot, None);
        api::set_mascot(&live, Some("builtin:robot".into())).unwrap();
        api::set_mascot(&live, None).unwrap();
        assert_eq!(SettingsDto::load(&data).mascot, None);
        assert_eq!(api::get_mascot(&live).unwrap(), None);
    }

    #[test]
    fn api_get_mascot_reports_an_unreadable_file() {
        let (_tmp, core) = core_with(&[("P1", "a.md", "---\nname: a\ntype: user\n---\nx\n")]);
        let live = Live::new(core, Arc::new(NoEmit));
        update_settings(&live, |s| s.mascot = Some("Z:/gone.png".into())).unwrap();
        assert!(api::get_mascot(&live).is_err());
    }

    #[test]
    fn api_set_code_roots_saves_and_returns_notices() {
        let (_tmp, core) = core_with(&[("P1", "a.md", "---\nname: a\ntype: user\n---\nx\n")]);
        let data = core.paths.data.clone();
        let live = Live::new(core, Arc::new(NoEmit));
        let code_dir = tempfile::tempdir().unwrap();
        let dir = |d: &str| {
            let p = code_dir.path().join(d);
            std::fs::create_dir_all(&p).unwrap();
            p.to_string_lossy().into_owned()
        };
        let (a, inner, b) = (dir("A"), dir("A/inner"), dir("B"));
        let missing = code_dir.path().join("missing").to_string_lossy().into_owned();
        let out = api::set_code_roots(
            &live,
            vec![a.clone(), inner, DRIVE_ROOT.into(), b.clone(), missing.clone(), SHARE.into()],
        )
        .unwrap();
        assert_eq!(out.roots, vec![a.clone(), b.clone()]);
        assert_eq!(out.notices.len(), 4, "{:?}", out.notices);
        assert!(out.notices.iter().any(|n| n.contains("inside")) && out.notices.iter().any(|n| n.contains("drive root")));
        assert!(out.notices.iter().any(|n| n.contains("not found") && n.contains(&missing)), "{:?}", out.notices);
        assert!(out.notices.iter().any(|n| n.contains("network share")), "{:?}", out.notices);
        assert_eq!(SettingsDto::load(&data).code_roots, out.roots);
        assert_eq!(live.lock().settings.code_roots, out.roots);
        let applied: Vec<String> = live.code.roots().iter().map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(applied, out.roots, "the code set uses the new roots");
        std::fs::remove_dir_all(&b).unwrap();
        let again = api::set_code_roots(&live, vec![a.clone(), b.clone()]).unwrap();
        assert_eq!((again.roots, again.notices.len()), (vec![a, b], 0), "a saved root that went away stays listed");
        assert_eq!(api::set_code_roots(&live, vec![]).unwrap().roots, Vec::<String>::new());
        assert!(live.code.roots().is_empty());
    }

    struct NoEmit;
    impl Emit for NoEmit {
        fn graph(&self, _: &GraphDto) {}
        fn event(&self, _: &MemEvent) {}
        fn brain(&self, _: bool) {}
        fn health(&self, _: &HealthDto) {}
        fn tree(&self, _: &TreeDto) {}
        fn tree_diff(&self, _: &TreeDiffDto) {}
        fn code(&self, _: &CodeEventDto) {}
    }

    fn recall_at(path: PathBuf, ts_ms: i64, tuid: &str) -> MemEvent {
        MemEvent { kind: MemEventKind::Recall, path: Some(path), session: Some("s1".into()), ts_ms, tool_use_id: Some(tuid.into()), detail: None }
    }

    #[test]
    fn graph_spine_follows_30_day_usage_for_the_code_overview() {
        let (_tmp, mut core) = core_with(&[
            ("Alpha", "a.md", "---\nname: a\ntype: user\n---\nx\n"),
            ("Beta", "b.md", "---\nname: b\ntype: user\n---\nx\n"),
            ("Gamma", "c.md", "---\nname: c\ntype: user\n---\nx\n"),
        ]);
        let now = now_ms();
        let day = 86_400_000;
        let mem = |slug: &str, f: &str| core.paths.projects.join(slug).join("memory").join(f);
        let (a, b, c) = (mem("Alpha", "a.md"), mem("Beta", "b.md"), mem("Gamma", "c.md"));
        let mut evs = vec![
            recall_at(b.clone(), now - day, "b1"),
            recall_at(b.clone(), now - 2 * day, "b2"),
            // Gamma: lots of use, but older than 30 days.
            recall_at(c.clone(), now - 40 * day, "c1"),
            recall_at(c.clone(), now - 41 * day, "c2"),
            recall_at(c.clone(), now - 42 * day, "c3"),
            recall_at(a.clone(), now - 3 * day, "a1"),
        ];
        // A write counts too; the path spelling (case, slashes) does not matter.
        let spelled = PathBuf::from(b.to_string_lossy().to_uppercase().replace('\\', "/"));
        evs.push(MemEvent { kind: MemEventKind::Write, tool_use_id: Some("bw".into()), ..recall_at(spelled, now, "bw") });
        core.ingest(evs);
        let usage = project_usage(&core, &["Alpha".into(), "Beta".into(), "Gamma".into()], now);
        assert_eq!(usage.get("Beta").copied(), Some(3));
        assert_eq!(usage.get("Alpha").copied(), Some(1));
        assert_eq!(usage.get("Gamma").copied().unwrap_or(0), 0);
        let g = graph_dto(&core, now);
        assert_eq!(g.spine, vec!["Beta".to_string(), "Alpha".into(), "Gamma".into()]);
        assert!(core.spine.lock().unwrap().is_some(), "previous order kept in Core");
        // Within the hour, more usage of Alpha does not reorder.
        for i in 0..5 {
            core.ingest(vec![recall_at(a.clone(), now, &format!("a-more{i}"))]);
        }
        assert_eq!(graph_dto(&core, now + 1000).spine[0], "Beta");
        assert_eq!(graph_dto(&core, now + 3_600_000).spine[0], "Alpha", "reordered after an hour");
        let json = serde_json::to_value(&g).unwrap();
        assert!(json.get("spine").is_some());
    }

    #[test]
    fn defaults_have_no_root_and_no_mascot() {
        let d = SettingsDto::default();
        assert!(d.code_roots.is_empty());
        assert!(d.mascot.is_none());
        assert!(d.code_root.is_none());
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("settings.json"), "{\"shortcut\":\"Ctrl+Alt+K\"}").unwrap();
        let s = SettingsDto::load(tmp.path());
        assert!(s.code_roots.is_empty() && s.mascot.is_none(), "old file: no root, no mascot");
    }

    #[test]
    fn old_code_root_migrates() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("settings.json"), "{\"codeRoot\":\"E:\\\\Code\"}").unwrap();
        let s = SettingsDto::load(tmp.path());
        assert_eq!(s.code_roots, vec![r"E:\Code".to_string()]);
        s.save(tmp.path()).unwrap();
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(tmp.path().join("settings.json")).unwrap()).unwrap();
        assert_eq!(json["codeRoots"][0], r"E:\Code");
        assert!(json.get("codeRoot").is_none(), "codeRoot is never written");
        assert_eq!(SettingsDto::load(tmp.path()), s);
        // A blank old root migrates to nothing; an existing list wins over the old key.
        std::fs::write(tmp.path().join("settings.json"), "{\"codeRoot\":\"  \"}").unwrap();
        assert!(SettingsDto::load(tmp.path()).code_roots.is_empty());
        std::fs::write(tmp.path().join("settings.json"), "{\"codeRoot\":\"E:\\\\A\",\"codeRoots\":[\"F:\\\\B\"]}").unwrap();
        assert_eq!(SettingsDto::load(tmp.path()).code_roots, vec![r"F:\B".to_string()]);
    }
}
