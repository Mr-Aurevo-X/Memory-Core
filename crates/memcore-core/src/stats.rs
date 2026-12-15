//! Append-only event journal (`events.jsonl`) and usage statistics.
use crate::events::{norm_path, MemEvent, MemEventKind};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use crate::lines::for_each_line;
use crate::sessions::short_id;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const DAY_MS: f64 = 86_400_000.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stat {
    pub recalls: u32,
    pub writes: u32,
    pub last_recall: Option<i64>,
    pub last_write: Option<i64>,
    /// Last 5 distinct session ids (`short_id`), most recent last.
    pub sessions: Vec<String>,
}

pub struct Journal {
    /// Buffered: a batch is one write, flushed at the end of `append`.
    file: BufWriter<File>,
    events: Vec<MemEvent>,
    keys: HashSet<String>,
}

fn dedup_key(e: &MemEvent) -> String {
    match &e.tool_use_id {
        Some(t) => format!("t:{t}"),
        None => {
            let p = e.path.as_ref().map(|p| norm_path(&p.to_string_lossy())).unwrap_or_default();
            format!("k:{}|{}|{}", e.session.as_deref().unwrap_or(""), e.ts_ms, p)
        }
    }
}

/// True if the file is non-empty and its last byte is not a newline.
fn needs_newline(path: &Path) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    if len == 0 {
        return Ok(false);
    }
    f.seek(SeekFrom::Start(len - 1))?;
    let mut b = [0u8; 1];
    f.read_exact(&mut b)?;
    Ok(b[0] != b'\n')
}

impl Journal {
    pub fn open(dir: &Path) -> io::Result<Journal> {
        fs::create_dir_all(dir)?;
        let path = dir.join("events.jsonl");
        let mut events = Vec::new();
        let mut keys = HashSet::new();
        if path.exists() {
            for_each_line(BufReader::new(File::open(&path)?), |line| {
                if let Ok(e) = serde_json::from_slice::<MemEvent>(line) {
                    keys.insert(dedup_key(&e));
                    events.push(e);
                }
            });
        }
        let mut file = BufWriter::new(OpenOptions::new().create(true).append(true).open(&path)?);
        // Make sure a trailing corrupt/partial line cannot swallow our next record.
        if needs_newline(&path)? {
            file.write_all(b"\n")?;
            file.flush()?;
        }
        Ok(Journal { file, events, keys })
    }

    /// Appends new events; returns how many were actually added.
    pub fn append(&mut self, evs: &[MemEvent]) -> io::Result<usize> {
        let mut added = 0;
        let written = (|| -> io::Result<()> {
            for e in evs {
                let key = dedup_key(e);
                if self.keys.contains(&key) {
                    continue;
                }
                let mut line = serde_json::to_string(e).map_err(io::Error::other)?;
                line.push('\n');
                self.file.write_all(line.as_bytes())?;
                self.keys.insert(key);
                self.events.push(e.clone());
                added += 1;
            }
            Ok(())
        })();
        // Always flush what was buffered, even after an error mid-batch.
        let flushed = self.file.flush();
        written?;
        flushed?;
        Ok(added)
    }

    /// Every event in the journal, oldest first.
    pub fn events(&self) -> &[MemEvent] {
        &self.events
    }

    pub fn aggregate(&self) -> HashMap<String, Stat> {
        let mut map: HashMap<String, Stat> = HashMap::new();
        for e in &self.events {
            let Some(p) = &e.path else { continue };
            let is_write = match e.kind {
                MemEventKind::Write | MemEventKind::Create => true,
                MemEventKind::Recall | MemEventKind::ClaudeMdLoad | MemEventKind::SessionStart => false,
                MemEventKind::Delete | MemEventKind::SessionEnd => continue,
            };
            let s = map.entry(norm_path(&p.to_string_lossy())).or_default();
            if is_write {
                s.writes += 1;
                s.last_write = Some(s.last_write.map_or(e.ts_ms, |t| t.max(e.ts_ms)));
            } else {
                s.recalls += 1;
                s.last_recall = Some(s.last_recall.map_or(e.ts_ms, |t| t.max(e.ts_ms)));
            }
            if let Some(sid) = e.session.as_deref().map(short_id) {
                s.sessions.retain(|x| x != sid);
                s.sessions.push(sid.to_string());
                if s.sessions.len() > 5 {
                    s.sessions.remove(0);
                }
            }
        }
        map
    }
}

/// `min(3, 1 + log2(1 + recalls))`
pub fn size_factor(recalls: u32) -> f32 {
    (1.0 + (1.0 + recalls as f32).log2()).min(3.0)
}

/// 1.0 within 7 days, linear down to 0.3 at 90 days, 0.3 beyond or without activity.
pub fn glow(last_activity_ms: Option<i64>, now_ms: i64) -> f32 {
    let Some(t) = last_activity_ms else { return 0.3 };
    let days = (now_ms - t) as f64 / DAY_MS;
    if days <= 7.0 {
        1.0
    } else if days >= 90.0 {
        0.3
    } else {
        (1.0 - 0.7 * (days - 7.0) / 83.0) as f32
    }
}
