//! Memory galaxy: scanning of projects and resolution of `[[name]]` links.

use crate::memory::{parse_memory, Memory};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdgeTarget {
    Node(PathBuf),
    Missing(String),
    Ambiguous(String, Vec<PathBuf>),
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub from: PathBuf,
    pub to: EdgeTarget,
}

#[derive(Debug, Clone)]
pub struct Graph {
    pub nodes: Vec<Memory>,
    pub edges: Vec<Edge>,
    pub projects: Vec<String>,
}

/// Scans `projects_dir/*/memory/*.md`. Projects with no memory other than
/// `MEMORY.md` are skipped; unreadable files are ignored.
pub fn scan_projects(projects_dir: &Path) -> Vec<Memory> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(projects_dir) else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let slug = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(files) = std::fs::read_dir(dir.join("memory")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = files
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
            .collect();
        files.sort();
        let mems: Vec<Memory> = files
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok().map(|t| parse_memory(p, &slug, &t)))
            .collect();
        if mems.iter().any(|m| !m.is_index) {
            out.extend(mems);
        }
    }
    out
}

/// A nickname wins; otherwise the last non-empty `-`-separated segment.
pub fn pretty_slug(slug: &str, nicknames: &HashMap<String, String>) -> String {
    if let Some(n) = nicknames.get(slug) {
        return n.clone();
    }
    slug.split('-').rev().find(|s| !s.is_empty()).unwrap_or(slug).to_string()
}

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn names_match(m: &Memory, wanted: &str) -> bool {
    let stem = m.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    m.name.trim().eq_ignore_ascii_case(wanted) || stem.eq_ignore_ascii_case(wanted)
}

pub fn build_graph(mems: Vec<Memory>) -> Graph {
    // Defensive: drop projects holding only index files, dedup nodes by path.
    let live: BTreeSet<String> = mems.iter().filter(|m| !m.is_index).map(|m| m.project.clone()).collect();
    let mut seen = BTreeSet::new();
    let mut nodes: Vec<Memory> = mems
        .into_iter()
        .filter(|m| live.contains(&m.project) && seen.insert(key(&m.path)))
        .collect();
    nodes.sort_by_key(|m| (m.project.clone(), key(&m.path)));

    let mut edges = Vec::new();
    for m in nodes.iter().filter(|m| !m.is_index) {
        for link in &m.links {
            let wanted = link.trim();
            let cands: Vec<&Memory> = nodes.iter().filter(|c| !c.is_index && names_match(c, wanted)).collect();
            let same: Vec<&&Memory> = cands.iter().filter(|c| c.project == m.project).collect();
            let to = match same.len() {
                1 => EdgeTarget::Node(same[0].path.clone()),
                n if n > 1 => EdgeTarget::Ambiguous(wanted.to_string(), same.iter().map(|c| c.path.clone()).collect()),
                _ => {
                    let others: Vec<&Memory> = cands.into_iter().filter(|c| c.project != m.project).collect();
                    match others.len() {
                        0 => EdgeTarget::Missing(wanted.to_string()),
                        1 => EdgeTarget::Node(others[0].path.clone()),
                        _ => EdgeTarget::Ambiguous(wanted.to_string(), others.iter().map(|c| c.path.clone()).collect()),
                    }
                }
            };
            edges.push(Edge { from: m.path.clone(), to });
        }
    }
    Graph { nodes, edges, projects: live.into_iter().collect() }
}
