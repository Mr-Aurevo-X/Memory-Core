//! Code tree shown in the overview: bounded breadth-first scan of a root folder,
//! mapping of brain event paths to nodes, incremental updates.
use crate::events::norm_path;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

/// Copied from Neural Core's server.js IGNORE, plus "backups". Exact, case-sensitive segment match.
pub const IGNORE: &[&str] = &[
    "node_modules", ".git", ".svn", ".hg", ".next", ".nuxt", ".cache", "__pycache__", ".venv", "venv",
    ".pytest_cache", ".mypy_cache", ".idea", ".vs", ".gradle", "DerivedDataCache", "Intermediate",
    "$RECYCLE.BIN", "System Volume Information", "build", "dist", "out", "bin", "obj", "target",
    "Binaries", "Saved", ".turbo", ".expo", ".dart_tool", "coverage", ".parcel-cache", ".svelte-kit",
    ".angular", "Pods", "backups",
];
pub const MAX_NODES: usize = 2500;
pub const MAX_DEPTH: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeNode {
    /// Path relative to the root, '/'-separated, on-disk case; "" = root.
    pub id: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct CodeTree {
    pub root: PathBuf,
    pub nodes: Vec<TreeNode>,
    /// lowercase id -> id
    index: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TreeDiff {
    pub added: Vec<TreeNode>,
    pub removed: Vec<String>,
}

fn is_ignored(name: &str) -> bool {
    IGNORE.contains(&name)
}

/// True for symlinks and, on Windows, any reparse point (junctions, mount points).
pub fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn segments(p: &str) -> Vec<&str> {
    p.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Link,
}

/// Names and kinds only (`DirEntry::file_type` is free on Windows): no per-entry stat here.
fn list_dir(p: &Path) -> std::io::Result<Vec<(String, Kind)>> {
    Ok(fs::read_dir(p)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_ignored(&name) {
                return None;
            }
            let ft = e.file_type().ok()?;
            let kind = if ft.is_symlink() {
                Kind::Link
            } else if ft.is_dir() {
                Kind::Dir
            } else {
                Kind::File
            };
            Some((name, kind))
        })
        .collect())
}

/// Reparse-point check, only for directories we are about to keep (junctions look like dirs).
fn dir_is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| is_link(&m)).unwrap_or(true)
}

pub fn scan_tree(root: &Path) -> CodeTree {
    scan_with(root, &list_dir, &dir_is_link)
}

fn scan_with(
    root: &Path,
    list: &dyn Fn(&Path) -> std::io::Result<Vec<(String, Kind)>>,
    reparse: &dyn Fn(&Path) -> bool,
) -> CodeTree {
    let mut tree = CodeTree { root: root.to_path_buf(), nodes: Vec::new(), index: HashMap::new() };
    tree.push(TreeNode { id: String::new(), is_dir: true });
    let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), 0));
    while let Some((dir, id, depth)) = queue.pop_front() {
        if depth >= MAX_DEPTH {
            continue;
        }
        let Ok(mut entries) = list(&dir) else { continue };
        entries.retain(|(n, _)| !is_ignored(n));
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in entries {
            if tree.nodes.len() >= MAX_NODES {
                return tree;
            }
            if kind == Kind::Link {
                continue;
            }
            let path = dir.join(&name);
            if kind == Kind::Dir && reparse(&path) {
                continue;
            }
            let cid = if id.is_empty() { name } else { format!("{id}/{name}") };
            let is_dir = kind == Kind::Dir;
            tree.push(TreeNode { id: cid.clone(), is_dir });
            if is_dir {
                queue.push_back((path, cid, depth + 1));
            }
        }
    }
    tree
}

impl CodeTree {
    fn push(&mut self, n: TreeNode) {
        self.index.insert(n.id.to_lowercase(), n.id.clone());
        self.nodes.push(n);
    }

    /// Segments of `abs` below the root (original case), or None if outside / not under root.
    fn rel_segments<'a>(&self, abs: &'a str) -> Option<Vec<&'a str>> {
        let root_n = norm_path(&self.root.to_string_lossy());
        let root_segs = segments(&root_n);
        let segs = segments(abs);
        if segs.len() < root_segs.len() {
            return None;
        }
        for (a, b) in segs.iter().zip(root_segs.iter()) {
            if a.to_lowercase() != *b {
                return None;
            }
        }
        Some(segs[root_segs.len()..].to_vec())
    }

    /// Node for `abs`, or its nearest kept ancestor; None when outside the root.
    pub fn locate(&self, abs: &str) -> Option<String> {
        let rel = self.rel_segments(abs)?;
        for n in (0..=rel.len()).rev() {
            let key = rel[..n].join("/").to_lowercase();
            if let Some(id) = self.index.get(&key) {
                return Some(id.clone());
            }
        }
        None
    }

    pub fn apply(&mut self, created: &[PathBuf], removed: &[PathBuf]) -> TreeDiff {
        let mut diff = TreeDiff::default();
        let created_set: HashSet<&PathBuf> = created.iter().collect();
        for p in removed {
            // in both lists: the last state on disk wins
            if created_set.contains(p) && fs::symlink_metadata(p).is_ok() {
                continue;
            }
            let abs = p.to_string_lossy().into_owned();
            let Some(rel) = self.rel_segments(&abs) else { continue };
            if rel.is_empty() {
                continue;
            }
            let Some(id) = self.index.get(&rel.join("/").to_lowercase()).cloned() else { continue };
            let prefix = format!("{id}/");
            let gone: Vec<String> =
                self.nodes.iter().filter(|n| n.id == id || n.id.starts_with(&prefix)).map(|n| n.id.clone()).collect();
            self.nodes.retain(|n| !(n.id == id || n.id.starts_with(&prefix)));
            for g in &gone {
                self.index.remove(&g.to_lowercase());
            }
            diff.removed.extend(gone);
        }
        for p in created {
            let abs = p.to_string_lossy().into_owned();
            let Some(rel) = self.rel_segments(&abs) else { continue };
            if rel.is_empty() || rel.len() > MAX_DEPTH || rel.iter().any(|s| is_ignored(s)) {
                continue;
            }
            // add missing ancestors then the node itself, checking each on disk
            let mut disk = self.root.clone();
            let mut id = String::new();
            for seg in &rel {
                disk.push(seg);
                let next = if id.is_empty() { (*seg).to_string() } else { format!("{id}/{seg}") };
                if let Some(existing) = self.index.get(&next.to_lowercase()) {
                    id = existing.clone();
                    continue;
                }
                if self.nodes.len() >= MAX_NODES {
                    break;
                }
                let Ok(meta) = fs::symlink_metadata(&disk) else { break };
                if is_link(&meta) {
                    break;
                }
                let node = TreeNode { id: next.clone(), is_dir: meta.is_dir() };
                self.push(node.clone());
                diff.added.push(node);
                id = next;
            }
        }
        diff
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn ids(t: &CodeTree) -> Vec<&str> {
        t.nodes.iter().map(|n| n.id.as_str()).collect()
    }

    #[test]
    fn ignore_list_is_verbatim_plus_backups() {
        assert_eq!(IGNORE.len(), 36);
        assert!(IGNORE.contains(&"$RECYCLE.BIN") && IGNORE.contains(&"backups") && IGNORE.contains(&"Pods"));
    }

    #[test]
    fn skips_ignored_names_and_includes_root() {
        let d = tempdir().unwrap();
        for p in ["src", "node_modules/x", "target/debug", "backups"] {
            fs::create_dir_all(d.path().join(p)).unwrap();
        }
        fs::write(d.path().join("src/a.rs"), "").unwrap();
        let t = scan_tree(d.path());
        let v = ids(&t);
        assert!(v.contains(&"") && v.contains(&"src") && v.contains(&"src/a.rs"));
        assert!(!v.iter().any(|i| i.starts_with("node_modules") || i.starts_with("target") || i.starts_with("backups")));
        assert!(t.nodes[0].is_dir && t.nodes[0].id.is_empty());
    }

    #[test]
    fn depth_is_capped() {
        let d = tempdir().unwrap();
        let deep: PathBuf = (0..14).map(|i| format!("d{i}")).collect();
        fs::create_dir_all(d.path().join(&deep)).unwrap();
        let t = scan_tree(d.path());
        let max = t.nodes.iter().map(|n| if n.id.is_empty() { 0 } else { n.id.split('/').count() }).max().unwrap();
        assert_eq!(max, MAX_DEPTH);
    }

    #[test]
    fn node_cap_is_exactly_2500() {
        let d = tempdir().unwrap();
        for i in 0..2600 {
            fs::write(d.path().join(format!("f{i:04}.txt")), "").unwrap();
        }
        assert_eq!(scan_tree(d.path()).nodes.len(), MAX_NODES);
    }

    #[test]
    fn unreadable_dir_is_skipped() {
        let d = tempdir().unwrap();
        fs::create_dir_all(d.path().join("ok")).unwrap();
        fs::create_dir_all(d.path().join("locked")).unwrap();
        fs::write(d.path().join("ok/a"), "").unwrap();
        let t = scan_with(
            d.path(),
            &|p| {
                if p.ends_with("locked") {
                    return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                }
                list_dir(p)
            },
            &dir_is_link,
        );
        let v = ids(&t);
        assert!(v.contains(&"locked") && v.contains(&"ok/a"));
    }

    #[test]
    fn vanished_root_gives_root_only() {
        let t = scan_tree(Path::new("Z:/definitely/not/here-xyz"));
        assert_eq!(t.nodes.len(), 1);
    }

    #[test]
    fn junction_or_symlink_not_followed() {
        let d = tempdir().unwrap();
        let target = d.path().join("target_dir");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("secret.txt"), "").unwrap();
        let root = d.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let link = root.join("lnk");
        let made = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        } else {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target, &link).is_ok()
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        if made {
            let t = scan_tree(&root);
            assert_eq!(ids(&t), vec![""], "link must be skipped entirely");
            assert!(is_link(&fs::symlink_metadata(&link).unwrap()));
        } else {
            eprintln!("link creation not allowed here: testing predicate on plain dir only");
        }
        assert!(!is_link(&fs::symlink_metadata(&target).unwrap()));
    }

    fn sample() -> (tempfile::TempDir, CodeTree) {
        let d = tempdir().unwrap();
        fs::create_dir_all(d.path().join("Src/Deep")).unwrap();
        fs::write(d.path().join("Src/Deep/Main.rs"), "").unwrap();
        let t = scan_tree(d.path());
        (d, t)
    }

    #[test]
    fn locate_handles_backslashes_and_case() {
        let (d, t) = sample();
        let abs = format!("{}\\SRC\\deep\\main.RS", d.path().to_string_lossy().replace('/', "\\").to_uppercase());
        assert_eq!(t.locate(&abs).as_deref(), Some("Src/Deep/Main.rs"));
        assert_eq!(t.locate(&d.path().to_string_lossy()).as_deref(), Some(""));
    }

    #[test]
    fn locate_pruned_file_gives_kept_ancestor_and_outside_is_none() {
        let (d, t) = sample();
        let base = d.path().to_string_lossy().replace('\\', "/");
        assert_eq!(t.locate(&format!("{base}/Src/node_modules/x/y.js")).as_deref(), Some("Src"));
        assert_eq!(t.locate(&format!("{base}/Src/Deep/new.rs")).as_deref(), Some("Src/Deep"));
        assert_eq!(t.locate(&format!("{base}-other/Src")), None);
        assert_eq!(t.locate("C:/elsewhere/file.txt"), None);
        assert_eq!(t.locate(""), None);
    }

    #[test]
    fn apply_add_and_remove() {
        let (d, mut t) = sample();
        fs::write(d.path().join("Src/Deep/new.rs"), "").unwrap();
        fs::create_dir_all(d.path().join("fresh")).unwrap();
        fs::write(d.path().join("fresh/z.txt"), "").unwrap();
        let ign = d.path().join("node_modules");
        fs::create_dir_all(&ign).unwrap();
        let diff = t.apply(
            &[d.path().join("Src/Deep/new.rs"), d.path().join("fresh/z.txt"), ign.clone(), d.path().join("ghost.txt")],
            &[],
        );
        let added: Vec<&str> = diff.added.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(added, vec!["Src/Deep/new.rs", "fresh", "fresh/z.txt"]);
        assert!(diff.added[1].is_dir && !diff.added[2].is_dir);
        // repeat is a no-op
        assert!(t.apply(&[d.path().join("fresh/z.txt")], &[]).added.is_empty());
        let diff = t.apply(&[], &[d.path().join("Src"), d.path().join("nothing")]);
        let mut r = diff.removed.clone();
        r.sort();
        assert_eq!(r, vec!["Src", "Src/Deep", "Src/Deep/Main.rs", "Src/Deep/new.rs"]);
        assert!(t.locate(&d.path().join("Src/Deep").to_string_lossy()).as_deref() == Some(""));
    }

    #[test]
    fn apply_respects_cap() {
        let d = tempdir().unwrap();
        for i in 0..MAX_NODES - 1 {
            fs::write(d.path().join(format!("f{i:04}")), "").unwrap();
        }
        let mut t = scan_tree(d.path());
        assert_eq!(t.nodes.len(), MAX_NODES);
        fs::write(d.path().join("extra"), "").unwrap();
        let diff = t.apply(&[d.path().join("extra")], &[]);
        assert!(diff.added.is_empty());
        assert_eq!(t.nodes.len(), MAX_NODES);
    }

    #[test]
    fn cap_bounds_the_work_in_one_huge_directory() {
        use std::cell::Cell;
        let stats = Cell::new(0usize);
        let t = scan_with(
            Path::new("fake-root"),
            &|_| Ok((0..10_000).map(|i| (format!("d{i:05}"), Kind::Dir)).collect()),
            &|_| {
                stats.set(stats.get() + 1);
                false
            },
        );
        assert_eq!(t.nodes.len(), MAX_NODES);
        assert!(stats.get() <= MAX_NODES + 4, "stat calls: {}", stats.get());
    }

    #[test]
    fn created_and_removed_last_disk_state_wins() {
        let (d, mut t) = sample();
        let still = d.path().join("Src/Deep/Main.rs");
        let diff = t.apply(&[still.clone()], &[still.clone()]);
        assert!(diff.added.is_empty() && diff.removed.is_empty());
        fs::remove_file(&still).unwrap();
        let diff = t.apply(&[still.clone()], &[still]);
        assert_eq!(diff.removed, vec!["Src/Deep/Main.rs"]);
        assert!(diff.added.is_empty());
    }
}
