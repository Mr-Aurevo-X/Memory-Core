//! Code scan figures for the "Code & memory" panel: folders, files, disk size, lines of code and
//! languages of the whole code root, counted with the same rules as the Neural Core brain
//! (its `computeStats` in `server.js`), so both show the same numbers. When the brain is
//! online its own figures (`pstats`) are used as they are (`from_brain`). Read only.
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Files bigger than this count for their size, never for their lines (bundles, dumps).
pub const MAX_READ: u64 = 2 * 1024 * 1024;

/// Folders skipped by the brain (deps, builds, caches, VCS): counted for disk size only.
pub const IGNORE: &[&str] = &[
    "node_modules", ".git", ".svn", ".hg", ".next", ".nuxt", ".cache", "__pycache__",
    ".venv", "venv", ".pytest_cache", ".mypy_cache", ".idea", ".vs", ".gradle",
    "DerivedDataCache", "Intermediate", "$RECYCLE.BIN", "System Volume Information",
    "build", "dist", "out", "bin", "obj", "target", "Binaries", "Saved", ".turbo", ".expo",
    ".dart_tool", "coverage", ".parcel-cache", ".svelte-kit", ".angular", "Pods",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LangStat {
    pub name: String,
    pub files: u64,
    pub lines: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeScan {
    pub root: String,
    pub dirs: u64,
    pub files: u64,
    /// Size of the scanned files, in bytes (ignored folders excluded).
    pub bytes: u64,
    /// Size of the ignored folders (deps, builds, .git…), in bytes.
    pub ign_bytes: u64,
    pub code_files: u64,
    pub lines: u64,
    /// Distinct file extensions.
    pub exts: u64,
    /// By lines, descending (ties by name).
    pub langs: Vec<LangStat>,
    /// Duration of the scan, in milliseconds.
    pub ms: u64,
    /// `brain` (Neural Core figures) or `local` (this app's own walk).
    pub source: String,
}

/// Language of a file name by extension, as the brain names them; `None` for non-code.
pub fn language(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "js" | "mjs" | "cjs" | "jsx" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "py" => "Python",
        "cs" => "C#",
        "cpp" | "cc" | "cxx" => "C++",
        "c" => "C",
        "h" | "hpp" => "C/C++ header",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "go" => "Go",
        "rs" => "Rust",
        "rb" => "Ruby",
        "php" => "PHP",
        "lua" => "Lua",
        "swift" => "Swift",
        "dart" => "Dart",
        "ps1" | "psm1" => "PowerShell",
        "sh" | "bash" => "Shell",
        "bat" | "cmd" => "Batch",
        "html" | "htm" => "HTML",
        "css" | "scss" | "less" => "CSS",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "sql" => "SQL",
        "gd" => "GDScript",
        "glsl" | "hlsl" | "usf" | "ush" => "Shader",
        "xaml" => "XAML",
        _ => return None,
    })
}

/// Lines as the brain counts them: newlines, plus a last line without one.
pub fn count_lines(bytes: &[u8]) -> u64 {
    let n = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
    n + u64::from(bytes.last().is_some_and(|&b| b != b'\n'))
}

/// Walks the whole `root` (ignored folders for their size only). `cancel` is polled between folders.
pub fn scan_root(root: &Path, cancel: &dyn Fn() -> bool) -> Option<CodeScan> {
    let t0 = Instant::now();
    let mut out = CodeScan { root: root.to_string_lossy().into_owned(), source: "local".into(), ..CodeScan::default() };
    let mut langs: HashMap<&'static str, LangStat> = HashMap::new();
    let mut exts: BTreeSet<String> = BTreeSet::new();
    let mut ignored: Vec<PathBuf> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel() {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if IGNORE.contains(&name.as_str()) {
                if ft.is_dir() {
                    ignored.push(e.path());
                }
                continue;
            }
            if ft.is_dir() {
                out.dirs += 1;
                stack.push(e.path());
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            out.files += 1;
            if let Some((_, ext)) = name.rsplit_once('.') {
                exts.insert(ext.to_ascii_lowercase());
            }
            let Ok(meta) = e.metadata() else { continue };
            out.bytes += meta.len();
            let Some(lang) = language(&name) else { continue };
            if meta.len() > MAX_READ {
                continue;
            }
            if let Ok(bytes) = std::fs::read(e.path()) {
                let n = count_lines(&bytes);
                out.lines += n;
                out.code_files += 1;
                let l = langs.entry(lang).or_insert_with(|| LangStat { name: lang.into(), ..LangStat::default() });
                l.files += 1;
                l.lines += n;
            }
        }
    }
    while let Some(dir) = ignored.pop() {
        if cancel() {
            return None;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                ignored.push(e.path());
            } else if ft.is_file() {
                out.ign_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    out.exts = exts.len() as u64;
    out.langs = sorted(langs.into_values().collect());
    out.ms = t0.elapsed().as_millis() as u64;
    Some(out)
}

fn sorted(mut v: Vec<LangStat>) -> Vec<LangStat> {
    v.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.name.cmp(&b.name)));
    v
}

/// Several roots as one scan: counts and bytes summed (`exts` too: an upper bound, the extension
/// sets are not kept), languages merged by name and re-sorted, roots joined with `"; "`, `ms` = the
/// longest. `source` is `brain` only when every scan is the brain's.
pub fn merge_scans(scans: &[CodeScan]) -> CodeScan {
    let mut out = CodeScan::default();
    let mut langs: HashMap<String, LangStat> = HashMap::new();
    for s in scans {
        out.dirs += s.dirs;
        out.files += s.files;
        out.bytes += s.bytes;
        out.ign_bytes += s.ign_bytes;
        out.code_files += s.code_files;
        out.lines += s.lines;
        out.exts += s.exts;
        out.ms = out.ms.max(s.ms);
        for l in &s.langs {
            let e = langs.entry(l.name.clone()).or_insert_with(|| LangStat { name: l.name.clone(), ..LangStat::default() });
            e.files += l.files;
            e.lines += l.lines;
        }
    }
    out.root = scans.iter().map(|s| s.root.as_str()).collect::<Vec<_>>().join("; ");
    out.langs = sorted(langs.into_values().collect());
    out.source = if !scans.is_empty() && scans.iter().all(|s| s.source == "brain") { "brain" } else { "local" }.into();
    out
}

/// The brain's `pstats` (from a `pstats` or `hello` message), once its scan is complete; `None` otherwise.
pub fn from_brain(p: &Value) -> Option<CodeScan> {
    if p.get("done").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let n = |k: &str| p.get(k).and_then(Value::as_f64).filter(|x| x.is_finite() && *x >= 0.0).unwrap_or(0.0) as u64;
    let langs = p
        .get("langs")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(name, l)| LangStat {
                    name: name.chars().take(40).collect(),
                    files: l.get("files").and_then(Value::as_u64).unwrap_or(0),
                    lines: l.get("loc").and_then(Value::as_u64).unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CodeScan {
        root: p.get("root").and_then(Value::as_str).unwrap_or("").chars().take(260).collect(),
        dirs: n("dirs"),
        files: n("files"),
        bytes: n("bytes"),
        ign_bytes: n("ignBytes"),
        code_files: n("codeFiles"),
        lines: n("loc"),
        exts: n("exts"),
        langs: sorted(langs),
        ms: n("ms"),
        source: "brain".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_by_extension() {
        assert_eq!(language("a.RS"), Some("Rust"));
        assert_eq!(language("x.test.mjs"), Some("JavaScript"));
        assert_eq!(language("a.hpp"), Some("C/C++ header"));
        assert_eq!(language("photo.png"), None);
        assert_eq!(language("Makefile"), None);
    }

    #[test]
    fn counts_lines_like_the_brain() {
        assert_eq!(count_lines(b"a\n\n  \nb\r\nc"), 5);
        assert_eq!(count_lines(b"a\n"), 1);
        assert_eq!(count_lines(b""), 0);
    }

    #[test]
    fn walks_the_root_and_sizes_ignored_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        std::fs::create_dir_all(r.join("src")).unwrap();
        std::fs::create_dir_all(r.join("node_modules/pkg")).unwrap();
        std::fs::write(r.join("src/a.rs"), "fn a() {}\n\nfn b() {}\n").unwrap();
        std::fs::write(r.join("src/b.js"), "x\n").unwrap();
        std::fs::write(r.join("logo.png"), [0u8; 10]).unwrap();
        std::fs::write(r.join("node_modules/pkg/i.js"), "y\n".repeat(50)).unwrap();
        let s = scan_root(r, &|| false).unwrap();
        assert_eq!((s.dirs, s.files, s.code_files, s.lines), (1, 3, 2, 4));
        assert_eq!(s.bytes, 21 + 2 + 10);
        assert_eq!(s.ign_bytes, 100);
        assert_eq!(s.exts, 3);
        assert_eq!(s.langs.iter().map(|l| (l.name.as_str(), l.lines)).collect::<Vec<_>>(), vec![("Rust", 3), ("JavaScript", 1)]);
        assert!(scan_root(r, &|| true).is_none(), "cancelled");
    }

    #[test]
    fn merge_scans_sums_and_merges_langs() {
        let l = |n: &str, files, lines| LangStat { name: n.into(), files, lines };
        let a = CodeScan { root: "A".into(), dirs: 1, files: 2, bytes: 10, ign_bytes: 5, code_files: 2, lines: 30, exts: 2,
            langs: vec![l("Rust", 1, 20), l("Lua", 1, 10)], ms: 5, source: "local".into() };
        let b = CodeScan { root: "B".into(), dirs: 3, files: 4, bytes: 20, ign_bytes: 1, code_files: 3, lines: 120, exts: 3,
            langs: vec![l("Lua", 2, 100), l("Go", 1, 20)], ms: 9, source: "brain".into() };
        let m = merge_scans(&[a.clone(), b]);
        assert_eq!((m.dirs, m.files, m.bytes, m.ign_bytes, m.code_files, m.lines, m.ms), (4, 6, 30, 6, 5, 150, 9));
        assert_eq!(m.root, "A; B");
        assert_eq!(m.langs, vec![l("Lua", 3, 110), l("Go", 1, 20), l("Rust", 1, 20)], "merged by name, re-sorted");
        assert_eq!(merge_scans(&[a.clone()]).lines, 30);
        assert_eq!(merge_scans(&[]).files, 0);
    }

    #[test]
    fn reads_brain_pstats() {
        let v = serde_json::json!({"root": "C:\\Projects", "dirs": 10400, "files": 94400, "bytes": 5.0e9, "ignBytes": 4.0e10,
            "loc": 8170000, "codeFiles": 45500, "exts": 120, "langs": {"Lua": {"loc": 10, "files": 1}, "C#": {"loc": 30, "files": 2}},
            "done": true, "ms": 12900});
        let s = from_brain(&v).unwrap();
        assert_eq!((s.files, s.lines, s.bytes, s.source.as_str()), (94400, 8170000, 5_000_000_000, "brain"));
        assert_eq!(s.langs[0].name, "C#");
        assert!(from_brain(&serde_json::json!({"done": false})).is_none());
        assert!(from_brain(&Value::Null).is_none());
    }
}
