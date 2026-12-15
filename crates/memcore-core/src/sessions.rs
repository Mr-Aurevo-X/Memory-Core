//! Live Claude sessions: a session is active until `SessionEnd` or 30 minutes without events.
use std::collections::HashMap;

/// 30 minutes.
pub const SESSION_TTL_MS: i64 = 1_800_000;
/// The brain sends session ids truncated to 8 characters.
pub const SHORT_ID_CHARS: usize = 8;

/// First 8 characters of a session id: the key shared by the brain, the hooks and the backfill.
pub fn short_id(id: &str) -> &str {
    match id.char_indices().nth(SHORT_ID_CHARS) {
        Some((i, _)) => &id[..i],
        None => id,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Sessions {
    last_seen: HashMap<String, i64>,
}

impl Sessions {
    /// Records activity; an older timestamp never ages the session. Keyed by `short_id`.
    pub fn touch(&mut self, id: &str, ts_ms: i64) {
        let t = self.last_seen.entry(short_id(id).to_string()).or_insert(ts_ms);
        *t = (*t).max(ts_ms);
    }

    pub fn end(&mut self, id: &str) {
        self.last_seen.remove(short_id(id));
    }

    /// Active session ids (`short_id`), sorted.
    pub fn active(&self, now_ms: i64) -> Vec<String> {
        let mut v: Vec<String> = self
            .last_seen
            .iter()
            .filter(|(_, &t)| now_ms - t <= SESSION_TTL_MS)
            .map(|(id, _)| id.clone())
            .collect();
        v.sort();
        v
    }
}
