//! Memory health checks (pure): stale, broken, orphaned, unindexed, duplicate, vanished paths.

use crate::events::norm_path;
use crate::graph::{EdgeTarget, Graph};
use crate::memory::Memory;
use crate::stats::Stat;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DAY_MS: i64 = 86_400_000;
const STALE_DAYS: i64 = 30;
const MAX_PATHS_PER_MEMORY: usize = 20;
/// Total path checks per report (filesystem calls), whatever the number of memories.
const MAX_PATH_CHECKS: usize = 2_000;
const DUPLICATE_THRESHOLD: f64 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthKind {
    NotRecalled,
    BrokenLink,
    Orphan,
    NotInIndex,
    Duplicate,
    MissingPath,
}

#[derive(Debug, Clone)]
pub struct HealthItem {
    pub kind: HealthKind,
    pub memory: PathBuf,
    pub detail: String,
    pub other: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct HealthReport {
    pub items: Vec<HealthItem>,
    pub coverage_days: u32,
    pub not_recalled_active: bool,
}

/// `X:\...` everywhere; on Unix also `/a/b...` (two segments at least, so a slash command such as
/// `/loop` is not taken for a path).
fn path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let re = if cfg!(unix) {
            r#"(?:[A-Za-z]:\\|/[^\s/<>"|?*`»\]]+/)[^\s<>"|?*`»\]]+"#
        } else {
            r#"[A-Za-z]:\\[^\s<>"|?*`»\]]+"#
        };
        Regex::new(re).unwrap()
    })
}

fn starts_with_drive(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    drive || (cfg!(unix) && b.len() > 3 && b[0] == b'/' && b[1] != b'/')
}

fn is_abbreviated(s: &str) -> bool {
    s.contains("...") || s.contains('\u{2026}')
}

fn push_unique(out: &mut Vec<PathBuf>, t: &str) {
    if t.len() <= 3 || is_abbreviated(t) {
        return;
    }
    let p = PathBuf::from(t);
    if !out.contains(&p) {
        out.push(p);
    }
}

/// Bare (not backticked) paths in a piece of text. A match that stops at a space followed by more text,
/// with no file extension, may be a longer path with spaces: it is ambiguous and skipped.
fn bare_paths(text: &str, out: &mut Vec<PathBuf>) {
    const TRIM: [char; 8] = ['.', ',', ';', ':', ')', '\u{bb}', '"', '\''];
    for m in path_re().find_iter(text) {
        // The drive letter must not be the tail of a longer word; a Unix path must not be the tail
        // of a URL (`https://host/a/b`), a relative path (`./a/b`, `~/a/b`) or a word (`and/or/not`).
        let unix = m.as_str().starts_with('/');
        if text[..m.start()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || (unix && matches!(c, ':' | '/' | '.' | '~' | '-' | '_')))
        {
            continue;
        }
        let raw = m.as_str();
        if is_abbreviated(raw) {
            continue;
        }
        let t = raw.trim_end_matches(TRIM);
        let sentence_end = t.len() != raw.len();
        let last = t.rsplit(['\\', '/']).next().unwrap_or("");
        let cut_at_space = text[m.end()..].strip_prefix(' ').is_some_and(|r| r.chars().next().is_some_and(|c| !c.is_whitespace()));
        if !sentence_end && cut_at_space && !last.contains('.') {
            continue;
        }
        push_unique(out, t);
    }
}

/// Absolute `X:\...` paths in a body, outside fenced code blocks, trailing punctuation trimmed.
/// Inside backticks the whole span is the path (spaces allowed); abbreviated paths are skipped.
pub fn local_paths_in(body: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let parts: Vec<&str> = line.split('`').collect();
        let closed_until = if parts.len() % 2 == 1 { parts.len() } else { parts.len() - 1 };
        for (i, part) in parts.iter().enumerate() {
            let is_span = i % 2 == 1 && i < closed_until;
            if is_span {
                let c = part.trim();
                if starts_with_drive(c) && !c.contains(['<', '>', '"', '|', '?', '*']) {
                    push_unique(&mut out, c.trim_end_matches(['.', ',', ';', ':', ')', '\u{bb}', '"', '\'']));
                    continue;
                }
            }
            bare_paths(part, &mut out);
        }
    }
    out
}

/// True for a plain `X:\...` path whose drive is local. UNC and verbatim paths are rejected.
/// On Unix an absolute `/...` path (not `//...`) counts as the drive `/`: `drive_is_local('/')` decides.
pub fn is_local_disk(p: &Path, drive_is_local: impl Fn(char) -> bool) -> bool {
    let s = p.to_string_lossy();
    if cfg!(unix) && s.starts_with('/') {
        return !s.starts_with("//") && drive_is_local('/');
    }
    let mut it = s.chars();
    let (Some(d), Some(':')) = (it.next(), it.next()) else {
        return false;
    };
    if !d.is_ascii_alphabetic() {
        return false;
    }
    if !matches!(it.next(), None | Some('\\') | Some('/')) {
        return false;
    }
    drive_is_local(d.to_ascii_uppercase())
}

fn words(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect()
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    inter / ((a.len() + b.len()) as f64 - inter)
}

/// True when `name` occurs in `text` not preceded by `[A-Za-z0-9_-]`.
fn mentions_token(text: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    text.match_indices(name).any(|(i, _)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn health(
    graph: &Graph,
    stats: &HashMap<String, Stat>,
    journal_start_ms: Option<i64>,
    now_ms: i64,
    mtime_ms: impl Fn(&Path) -> Option<i64>,
    path_exists: impl Fn(&Path) -> Option<bool>,
) -> HealthReport {
    let coverage_days = journal_start_ms
        .map(|s| ((now_ms - s).max(0) / DAY_MS) as u32)
        .unwrap_or(0);
    let not_recalled_active = coverage_days as i64 >= STALE_DAYS;
    let mut items = Vec::new();
    let mut path_checks = 0usize;
    let item = |kind, m: &Memory, detail: String, other: Option<PathBuf>| HealthItem {
        kind,
        memory: m.path.clone(),
        detail,
        other,
    };

    // Broken links (index nodes included).
    for e in &graph.edges {
        if let EdgeTarget::Missing(name) = &e.to {
            items.push(HealthItem {
                kind: HealthKind::BrokenLink,
                memory: e.from.clone(),
                detail: name.clone(),
                other: None,
            });
        }
    }

    // Linked nodes (either end).
    let mut linked: HashSet<&Path> = HashSet::new();
    for e in &graph.edges {
        linked.insert(e.from.as_path());
        match &e.to {
            EdgeTarget::Node(t) => {
                linked.insert(t.as_path());
            }
            EdgeTarget::Ambiguous(_, ts) => {
                for t in ts {
                    linked.insert(t.as_path());
                }
            }
            EdgeTarget::Missing(_) => {}
        }
    }

    let indexes: HashMap<&str, &Memory> = graph
        .nodes
        .iter()
        .filter(|m| m.is_index)
        .map(|m| (m.project.as_str(), m))
        .collect();

    let plain: Vec<&Memory> = graph.nodes.iter().filter(|m| !m.is_index).collect();

    for m in &plain {
        if !linked.contains(m.path.as_path()) {
            items.push(item(HealthKind::Orphan, m, String::new(), None));
        }
        if let Some(idx) = indexes.get(m.project.as_str()) {
            let fname = file_name(&m.path).to_lowercase();
            if !mentions_token(&idx.body.to_lowercase(), &fname) {
                items.push(item(HealthKind::NotInIndex, m, fname, None));
            }
        }
        if not_recalled_active {
            let old = mtime_ms(&m.path).is_some_and(|t| now_ms - t >= STALE_DAYS * DAY_MS);
            let recent_recall = stats
                .get(&norm_path(&m.path.to_string_lossy()))
                .and_then(|s| s.last_recall)
                .is_some_and(|t| now_ms - t < STALE_DAYS * DAY_MS);
            if old && !recent_recall {
                items.push(item(HealthKind::NotRecalled, m, String::new(), None));
            }
        }
        for p in local_paths_in(&m.body).into_iter().take(MAX_PATHS_PER_MEMORY) {
            if path_checks >= MAX_PATH_CHECKS {
                break;
            }
            path_checks += 1;
            if path_exists(&p) == Some(false) {
                items.push(item(HealthKind::MissingPath, m, p.to_string_lossy().into_owned(), None));
            }
        }
    }

    // Duplicates: once per pair, within one project.
    let sets: Vec<HashSet<String>> = plain.iter().map(|m| words(&m.description)).collect();
    for i in 0..plain.len() {
        for j in (i + 1)..plain.len() {
            if plain[i].project == plain[j].project && jaccard(&sets[i], &sets[j]) >= DUPLICATE_THRESHOLD {
                items.push(item(
                    HealthKind::Duplicate,
                    plain[i],
                    plain[j].name.clone(),
                    Some(plain[j].path.clone()),
                ));
            }
        }
    }

    HealthReport { items, coverage_days, not_recalled_active }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::build_graph;
    use crate::memory::parse_memory;

    const NOW: i64 = 100 * DAY_MS;

    fn mem(project: &str, file: &str, desc: &str, body: &str) -> Memory {
        let text = format!("---\nname: {}\ndescription: {}\n---\n{}", file.trim_end_matches(".md"), desc, body);
        parse_memory(Path::new(&format!("T:/fx/{project}/memory/{file}")), project, &text)
    }
    fn index(project: &str, body: &str) -> Memory {
        parse_memory(Path::new(&format!("T:/fx/{project}/memory/MEMORY.md")), project, body)
    }
    fn run(mems: Vec<Memory>, cov: Option<i64>, mtime: i64, exists: Option<bool>) -> HealthReport {
        let g = build_graph(mems);
        health(&g, &HashMap::new(), cov, NOW, |_| Some(mtime), |_| exists)
    }
    fn count(r: &HealthReport, k: HealthKind) -> usize {
        r.items.iter().filter(|i| i.kind == k).count()
    }
    fn one_mem() -> Vec<Memory> {
        vec![mem("p", "a.md", "alpha topic", "text"), index("p", "- a.md")]
    }

    #[test]
    fn short_history_disables_not_recalled() {
        let r = run(one_mem(), Some(NOW - 10 * DAY_MS), 0, None);
        assert!(!r.not_recalled_active);
        assert_eq!(r.coverage_days, 10);
        assert_eq!(count(&r, HealthKind::NotRecalled), 0);
    }

    #[test]
    fn old_unrecalled_memory_reported_once() {
        let r = run(one_mem(), Some(NOW - 40 * DAY_MS), 0, None);
        assert!(r.not_recalled_active);
        assert_eq!(count(&r, HealthKind::NotRecalled), 1);
    }

    #[test]
    fn recent_memory_or_recent_recall_not_reported() {
        let r = run(one_mem(), Some(NOW - 40 * DAY_MS), NOW - DAY_MS, None);
        assert_eq!(count(&r, HealthKind::NotRecalled), 0);
        let g = build_graph(one_mem());
        let mut st = HashMap::new();
        let key = norm_path(&g.nodes.iter().find(|m| !m.is_index).unwrap().path.to_string_lossy());
        st.insert(key, Stat { last_recall: Some(NOW - 2 * DAY_MS), ..Default::default() });
        let r = health(&g, &st, Some(NOW - 40 * DAY_MS), NOW, |_| Some(0), |_| None);
        assert_eq!(count(&r, HealthKind::NotRecalled), 0);
    }

    #[test]
    fn index_never_reported_as_not_recalled() {
        let r = run(one_mem(), Some(NOW - 40 * DAY_MS), 0, None);
        assert!(r.items.iter().all(|i| !i.memory.ends_with("MEMORY.md")));
    }

    #[test]
    fn broken_link() {
        let r = run(vec![mem("p", "a.md", "x", "see [[nope]]"), index("p", "- a.md")], None, 0, None);
        assert_eq!(count(&r, HealthKind::BrokenLink), 1);
    }

    #[test]
    fn orphan_and_linked() {
        let r = run(
            vec![
                mem("p", "a.md", "alpha", "to [[b]]"),
                mem("p", "b.md", "beta", ""),
                mem("p", "c.md", "gamma", ""),
                index("p", "a.md b.md c.md"),
            ],
            None,
            0,
            None,
        );
        let orphans: Vec<_> = r.items.iter().filter(|i| i.kind == HealthKind::Orphan).collect();
        assert_eq!(orphans.len(), 1);
        assert!(orphans[0].memory.ends_with("c.md"));
    }

    #[test]
    fn not_in_index() {
        let r = run(vec![mem("p", "a.md", "x", ""), mem("p", "b.md", "y", ""), index("p", "- a.md")], None, 0, None);
        let v: Vec<_> = r.items.iter().filter(|i| i.kind == HealthKind::NotInIndex).collect();
        assert_eq!(v.len(), 1);
        assert!(v[0].memory.ends_with("b.md"));
    }

    #[test]
    fn duplicate_once_per_pair() {
        let d = "Rules for building the release installer carefully";
        let r = run(
            vec![mem("p", "a.md", d, ""), mem("p", "b.md", d, ""), mem("p", "c.md", "totally different words here", ""), index("p", "a.md b.md c.md")],
            None,
            0,
            None,
        );
        assert_eq!(count(&r, HealthKind::Duplicate), 1);
        let dup = r.items.iter().find(|i| i.kind == HealthKind::Duplicate).unwrap();
        assert!(dup.other.is_some());
    }

    #[test]
    fn duplicates_do_not_cross_projects() {
        let d = "Rules for building the release installer carefully";
        let r = run(vec![mem("p", "a.md", d, ""), mem("q", "a.md", d, ""), index("p", "a.md"), index("q", "a.md")], None, 0, None);
        assert_eq!(count(&r, HealthKind::Duplicate), 0);
    }

    #[test]
    fn local_paths_extraction() {
        let body = "see C:\\Projects\\x.md and D:\\a. ok\n```\nE:\\code\\block\n```\nunc \\\\server\\share\\f and (F:\\z\\w.txt), `G:\\q`";
        let v = local_paths_in(body);
        assert!(v.contains(&PathBuf::from("C:\\Projects\\x.md")));
        assert!(v.contains(&PathBuf::from("D:\\a")));
        assert!(v.contains(&PathBuf::from("F:\\z\\w.txt")));
        assert!(v.contains(&PathBuf::from("G:\\q")));
        assert!(!v.iter().any(|p| p.to_string_lossy().starts_with("E:")));
        assert!(!v.iter().any(|p| p.to_string_lossy().contains("server")));
    }

    #[cfg(unix)]
    #[test]
    fn unix_paths_are_found_in_text() {
        let body = "Code in /home/me/app/src/main.rs, see `/home/me/My Projects/x.md`.\n\
                    Not paths: /loop, https://example.com/a/b, ./rel/x, ~/a/b, and/or/not.";
        assert_eq!(
            local_paths_in(body),
            vec![PathBuf::from("/home/me/app/src/main.rs"), PathBuf::from("/home/me/My Projects/x.md")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_absolute_paths_ask_about_root() {
        assert!(is_local_disk(Path::new("/home/me/code"), |d| d == '/'));
        assert!(!is_local_disk(Path::new("/home/me/code"), |_| false));
        assert!(!is_local_disk(Path::new("//server/share"), |_| true));
        assert!(!is_local_disk(Path::new("home/me"), |_| true));
    }

    #[test]
    fn local_disk_rules() {
        let ok = |c: char| c != 'Z';
        assert!(is_local_disk(Path::new("D:\\x"), ok));
        assert!(!is_local_disk(Path::new("Z:\\x"), ok));
        assert!(!is_local_disk(Path::new("\\\\server\\share"), |_| true));
        assert!(!is_local_disk(Path::new("\\\\?\\UNC\\server\\share"), |_| true));
        assert!(!is_local_disk(Path::new("\\\\?\\C:\\x"), |_| true));
        assert!(!is_local_disk(Path::new("rel\\x"), |_| true));
    }

    #[test]
    fn missing_path_only_on_some_false() {
        let body = "a T:\\nowhere\\f.md";
        let mk = || vec![mem("p", "a.md", "x", body), index("p", "a.md")];
        assert_eq!(count(&run(mk(), None, 0, Some(false)), HealthKind::MissingPath), 1);
        assert_eq!(count(&run(mk(), None, 0, Some(true)), HealthKind::MissingPath), 0);
        assert_eq!(count(&run(mk(), None, 0, None), HealthKind::MissingPath), 0);
    }

    #[test]
    fn at_most_20_paths_checked() {
        let body: String = (0..30).map(|i| format!("T:\\n\\f{i}.md\n")).collect();
        let r = run(vec![mem("p", "a.md", "x", &body), index("p", "a.md")], None, 0, Some(false));
        assert_eq!(count(&r, HealthKind::MissingPath), 20);
    }

    #[test]
    fn ambiguous_link_is_not_orphan_and_missing_not_orphan() {
        let r = run(
            vec![
                mem("p", "a.md", "x", ""),
                mem("p", "d1.md", "y", ""),
                mem("p", "d2.md", "z", ""),
                mem("p", "m.md", "w", "to [[nope]]"),
                index("p", "a.md d1.md d2.md m.md"),
            ],
            None,
            0,
            None,
        );
        // Make `dup` ambiguous by hand.
        let mut g = build_graph(vec![mem("p", "a.md", "x", ""), mem("p", "d1.md", "y", ""), index("p", "a.md d1.md")]);
        let a = g.nodes.iter().find(|m| m.path.ends_with("a.md")).unwrap().path.clone();
        let d1 = g.nodes.iter().find(|m| m.path.ends_with("d1.md")).unwrap().path.clone();
        g.edges.push(crate::graph::Edge { from: a, to: EdgeTarget::Ambiguous("dup".into(), vec![d1]) });
        let rep = health(&g, &HashMap::new(), None, NOW, |_| None, |_| None);
        assert_eq!(count(&rep, HealthKind::Orphan), 0);
        assert_eq!(count(&r, HealthKind::BrokenLink), 1);
        assert!(!r.items.iter().any(|i| i.kind == HealthKind::Orphan && i.memory.ends_with("m.md")));
    }

    #[test]
    fn index_match_is_whole_token() {
        let r = run(vec![mem("p", "a.md", "x", ""), index("p", "- data.md")], None, 0, None);
        assert_eq!(count(&r, HealthKind::NotInIndex), 1);
        let r = run(vec![mem("p", "a.md", "x", ""), index("p", "- [A](a.md)\n(a.md)")], None, 0, None);
        assert_eq!(count(&r, HealthKind::NotInIndex), 0);
    }

    fn spaced_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("memcore-health-{}-{tag}", std::process::id())).join("My Projects")
    }
    fn real_exists(p: &Path) -> Option<bool> {
        p.try_exists().ok()
    }

    #[test]
    fn backticked_path_with_spaces_is_one_path_and_exists() {
        let dir = spaced_dir("ok");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.md");
        std::fs::write(&file, "t").unwrap();
        let body = format!("voir `{}` ici", file.display());
        assert_eq!(local_paths_in(&body), vec![file.clone()]);
        let g = build_graph(vec![mem("p", "a.md", "x", &body), index("p", "a.md")]);
        let r = health(&g, &HashMap::new(), None, NOW, |_| None, real_exists);
        assert_eq!(count(&r, HealthKind::MissingPath), 0);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn backticked_path_with_spaces_missing_is_reported_whole() {
        let dir = spaced_dir("missing");
        let file = dir.join("gone.md");
        let body = format!("voir `{}` ici", file.display());
        let g = build_graph(vec![mem("p", "a.md", "x", &body), index("p", "a.md")]);
        let r = health(&g, &HashMap::new(), None, NOW, |_| None, real_exists);
        let it: Vec<_> = r.items.iter().filter(|i| i.kind == HealthKind::MissingPath).collect();
        assert_eq!(it.len(), 1);
        assert_eq!(it[0].detail, file.to_string_lossy());
    }

    #[test]
    fn bare_path_cut_at_space_is_ambiguous_and_skipped() {
        assert!(local_paths_in("in C:\\Projects\\My Projects\\x you see").is_empty());
        assert!(local_paths_in("jeu F:\\Steam\\common\\Legend of Foo").is_empty());
        // Unambiguous bare paths are still found.
        assert_eq!(local_paths_in("fin C:\\Projects\\x.md"), vec![PathBuf::from("C:\\Projects\\x.md")]);
        assert_eq!(local_paths_in("voir D:\\a. Puis"), vec![PathBuf::from("D:\\a")]);
    }

    #[test]
    fn abbreviated_paths_are_skipped() {
        assert!(local_paths_in("`C:\\Projects\\...\\UI`").is_empty());
        assert!(local_paths_in("C:\\Projects\\…\\UI").is_empty());
        assert!(local_paths_in("C:\\Projects\\Foo...").is_empty());
    }

    #[test]
    fn global_cap_on_path_checks() {
        let calls = std::cell::Cell::new(0usize);
        let mems: Vec<Memory> = (0..150)
            .map(|m| {
                let body: String = (0..20).map(|i| format!("T:\\n\\m{m}f{i}.md\n")).collect();
                mem("p", &format!("m{m}.md"), &format!("d{m}"), &body)
            })
            .collect();
        let g = build_graph(mems);
        let r = health(&g, &HashMap::new(), None, NOW, |_| None, |_| {
            calls.set(calls.get() + 1);
            Some(false)
        });
        assert!(calls.get() <= MAX_PATH_CHECKS);
        assert_eq!(count(&r, HealthKind::MissingPath), calls.get());
    }

    #[test]
    fn bracketed_path_excludes_bracket() {
        assert_eq!(local_paths_in("[D:\\a\\b]"), vec![PathBuf::from("D:\\a\\b")]);
    }

    #[test]
    fn coverage_boundaries() {
        assert!(run(one_mem(), Some(NOW - 30 * DAY_MS), 0, None).not_recalled_active);
        assert!(!run(one_mem(), Some(NOW - 29 * DAY_MS), 0, None).not_recalled_active);
        assert_eq!(run(one_mem(), None, 0, None).coverage_days, 0);
    }
}
