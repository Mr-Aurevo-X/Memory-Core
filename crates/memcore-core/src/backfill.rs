//! Privacy-safe backfill of memory events from Claude Code transcripts.
//! Only paths, timestamps, session ids, tool_use ids and titles are deserialised.
use crate::events::{is_memory_path, MemEvent, MemEventKind};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use crate::lines::for_each_line;
use std::io::BufReader;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct SessionMeta {
    pub id: String,
    pub title: Option<String>,
    pub last_ts: i64,
    pub project: String,
}

// Partial line shape: every other field is ignored by serde.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    ty: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "customTitle")]
    custom_title: Option<String>,
    attachment: Option<Attachment>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Attachment {
    #[serde(rename = "type")]
    ty: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<Content>,
}

// Anything else (a plain-string user text...) is skipped by `IgnoredAny`: nothing is copied.
#[derive(Deserialize)]
#[serde(untagged)]
enum Content {
    Blocks(Vec<Block>),
    Other(#[allow(dead_code)] serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    ty: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<Input>,
}

#[derive(Deserialize)]
struct Input {
    file_path: Option<String>,
}

/// ISO-8601 UTC (`2026-12-15T01:02:03.456Z`) to ms since epoch.
fn parse_ts(s: &str) -> Option<i64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let time = time.trim_end_matches('Z');
    let time = time.split(['+', '-']).next()?; // offsets unsupported: treated as UTC
    let mut t = time.split(':');
    let h: i64 = t.next()?.parse().ok()?;
    let mi: i64 = t.next()?.parse().ok()?;
    let sec_s = t.next().unwrap_or("0");
    let (sec, frac) = sec_s.split_once('.').unwrap_or((sec_s, ""));
    let sec: i64 = sec.parse().ok()?;
    let mut ms: i64 = 0;
    for (i, c) in frac.chars().take(3).enumerate() {
        ms += c.to_digit(10)? as i64 * 10_i64.pow(2 - i as u32);
    }
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
}

pub fn backfill(projects_dir: &Path) -> (Vec<MemEvent>, Vec<SessionMeta>) {
    let mut events = Vec::new();
    let mut metas: HashMap<String, SessionMeta> = HashMap::new();
    let Ok(slugs) = std::fs::read_dir(projects_dir) else {
        return (events, Vec::new());
    };
    for slug in slugs.flatten() {
        if !slug.path().is_dir() {
            continue;
        }
        let project = slug.file_name().to_string_lossy().to_string();
        let Ok(files) = std::fs::read_dir(slug.path()) else { continue };
        for f in files.flatten() {
            let p = f.path();
            if p.is_file() && p.extension().is_some_and(|e| e == "jsonl") {
                read_file(&p, &project, projects_dir, &mut events, &mut metas);
            }
        }
    }
    events.sort_by_key(|e| e.ts_ms);
    let mut sessions: Vec<SessionMeta> = metas.into_values().collect();
    sessions.sort_by(|a, b| a.id.cmp(&b.id));
    (events, sessions)
}

fn read_file(
    path: &Path,
    project: &str,
    projects_dir: &Path,
    events: &mut Vec<MemEvent>,
    metas: &mut HashMap<String, SessionMeta>,
) {
    let Ok(file) = File::open(path) else { return };
    let file_sid = path.file_stem().map(|s| s.to_string_lossy().to_string());
    for_each_line(BufReader::new(file), |line| read_line(line, project, projects_dir, file_sid.as_deref(), events, metas));
}

fn read_line(
    line: &[u8],
    project: &str,
    projects_dir: &Path,
    file_sid: Option<&str>,
    events: &mut Vec<MemEvent>,
    metas: &mut HashMap<String, SessionMeta>,
) {
    let Ok(l) = serde_json::from_slice::<Line>(line) else { return };
    let Some(sid) = l.session_id.clone().or_else(|| file_sid.map(str::to_string)) else { return };
    let ts = l.timestamp.as_deref().and_then(parse_ts);
    let meta = metas.entry(sid.clone()).or_insert_with(|| SessionMeta {
        id: sid.clone(),
        title: None,
        last_ts: 0,
        project: project.to_string(),
    });
    if let Some(t) = ts {
        meta.last_ts = meta.last_ts.max(t);
    }
    if l.ty.as_deref() == Some("custom-title") {
        if l.custom_title.is_some() {
            meta.title = l.custom_title;
        }
        return;
    }
    let Some(ts) = ts else { return };
    let mk = |kind, path: &str, tuid: Option<String>| MemEvent {
        kind,
        path: Some(PathBuf::from(path)),
        session: Some(sid.clone()),
        ts_ms: ts,
        tool_use_id: tuid,
        detail: None,
    };
    if let Some(a) = &l.attachment {
        if a.ty.as_deref() == Some("nested_memory") {
            if let Some(p) = &a.path {
                events.push(mk(MemEventKind::ClaudeMdLoad, p, None));
            }
        }
    }
    if let Some(Message { content: Some(Content::Blocks(blocks)) }) = &l.message {
        for b in blocks {
            if b.ty.as_deref() != Some("tool_use") {
                continue;
            }
            let Some(fp) = b.input.as_ref().and_then(|i| i.file_path.as_deref()) else { continue };
            if !is_memory_path(fp, projects_dir) {
                continue;
            }
            let kind = match b.name.as_deref() {
                Some("Read") => MemEventKind::Recall,
                Some("Write" | "Edit" | "MultiEdit") => MemEventKind::Write,
                _ => continue,
            };
            events.push(mk(kind, fp, b.id.clone()));
        }
    }
}
