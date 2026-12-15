//! Parsing of a Claude memory file (YAML frontmatter + markdown body).

use regex::Regex;
use serde_yaml::Value;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemType {
    User,
    Feedback,
    Project,
    Reference,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Memory {
    pub path: PathBuf,
    /// Project slug.
    pub project: String,
    pub name: String,
    pub description: String,
    pub mtype: MemType,
    pub modified: Option<String>,
    pub origin_session: Option<String>,
    pub links: Vec<String>,
    pub body: String,
    pub is_index: bool,
}

fn link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\]\n]+)\]\]").unwrap())
}

/// Splits `---\n<yaml>\n---\n<body>`; returns (yaml, body) or None.
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n")?;
    if let Some(body) = rest.strip_prefix("---") {
        // empty frontmatter
        return Some(("", body.strip_prefix('\n').unwrap_or(body)));
    }
    let end = rest.find("\n---")?;
    let after = &rest[end + 4..];
    // closing fence must end its line
    if !(after.is_empty() || after.starts_with('\n')) {
        return None;
    }
    Some((&rest[..end], after.strip_prefix('\n').unwrap_or(after)))
}

fn get_str(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Null | Value::Mapping(_) | Value::Sequence(_) => None,
        other => serde_yaml::to_string(other).ok().map(|s| s.trim().to_string()),
    }
}

fn mtype_from(s: &str) -> MemType {
    match s.trim().to_ascii_lowercase().as_str() {
        "user" => MemType::User,
        "feedback" => MemType::Feedback,
        "project" => MemType::Project,
        "reference" => MemType::Reference,
        _ => MemType::Unknown,
    }
}

pub fn parse_memory(path: &Path, project: &str, text: &str) -> Memory {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let file_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let is_index = path
        .file_name()
        .map(|n| n.eq_ignore_ascii_case("MEMORY.md"))
        .unwrap_or(false);

    let (yaml, body) = match split_frontmatter(&text) {
        Some((y, b)) => (serde_yaml::from_str::<Value>(y).ok(), b.to_string()),
        None => (None, text.clone()),
    };

    let mut name = file_stem;
    let mut description = String::new();
    let mut mtype = MemType::Unknown;
    let mut modified = None;
    let mut origin_session = None;

    if let Some(fm) = yaml.filter(|v| v.is_mapping()) {
        if let Some(n) = get_str(&fm, "name").filter(|n| !n.is_empty()) {
            name = n;
        }
        description = get_str(&fm, "description").unwrap_or_default();
        let meta = fm.get("metadata").filter(|m| m.is_mapping());
        let type_str = meta
            .and_then(|m| get_str(m, "type"))
            .or_else(|| get_str(&fm, "type"));
        if let Some(t) = type_str {
            mtype = mtype_from(&t);
        }
        modified = meta.and_then(|m| get_str(m, "modified"));
        origin_session = meta.and_then(|m| get_str(m, "originSessionId"));
    }

    let mut links: Vec<String> = Vec::new();
    for c in link_re().captures_iter(&body) {
        let l = c[1].to_string();
        if !links.contains(&l) {
            links.push(l);
        }
    }

    Memory {
        path: path.to_path_buf(),
        project: project.to_string(),
        name,
        description,
        mtype,
        modified,
        origin_session,
        links,
        body,
        is_index,
    }
}
