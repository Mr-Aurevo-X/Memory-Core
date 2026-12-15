//! Safe install/uninstall of the app's Claude Code hooks into a `settings.json`.
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Substring identifying our own hook commands.
pub const MARKER: &str = "memcore-hook";
const EVENTS: [&str; 3] = ["InstructionsLoaded", "SessionStart", "SessionEnd"];

#[derive(Debug)]
pub enum HookError {
    InvalidJson,
    Io(io::Error),
}

impl From<io::Error> for HookError {
    fn from(e: io::Error) -> Self {
        HookError::Io(e)
    }
}

impl std::fmt::Display for HookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HookError::InvalidJson => write!(f, "settings.json is not valid JSON: no changes made"),
            HookError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for HookError {}

/// Reads the settings; returns (root object value, original text if the file existed).
fn load(settings: &Path) -> Result<(Value, Option<String>), HookError> {
    match fs::read_to_string(settings) {
        Ok(text) => {
            let t = text.trim_start_matches('\u{feff}');
            let v: Value = serde_json::from_str(t).map_err(|_| HookError::InvalidJson)?;
            if !v.is_object() {
                return Err(HookError::InvalidJson);
            }
            Ok((v, Some(text)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((json!({}), None)),
        Err(e) => Err(e.into()),
    }
}

fn write_atomic(settings: &Path, value: &Value, trailing_newline: bool) -> Result<(), HookError> {
    let mut text = serde_json::to_string_pretty(value).map_err(|_| HookError::InvalidJson)?;
    if trailing_newline {
        text.push('\n');
    }
    let mut tmp = settings.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text)?;
    if let Err(e) = fs::rename(&tmp, settings) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Where our hooks stand in a `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HookState {
    /// No memcore-hook entry at all.
    Absent,
    /// The 3 entries are there, call the current relay, and the relay exists.
    Installed,
    /// Some of our entries exist but one is missing, calls another path, or the relay is gone:
    /// installing again repairs it.
    Stale,
}

/// The command written in `settings.json`: the relay path, quoted, with forward slashes
/// (works under cmd and Git Bash).
pub fn hook_command(hook_exe: &Path) -> String {
    format!("\"{}\"", hook_exe.to_string_lossy().replace('\\', "/"))
}

fn is_ours(hook: &Value) -> bool {
    hook.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(MARKER))
}

fn entry_is_ours(entry: &Value) -> bool {
    entry.get("hooks").and_then(Value::as_array).is_some_and(|h| h.iter().any(is_ours))
}

/// Our hook objects (`{type, command, ...}`) under one event.
fn our_hooks<'a>(v: &'a Value, ev: &str) -> Vec<&'a Value> {
    v.get("hooks")
        .and_then(|h| h.get(ev))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter(|h| is_ours(h))
        .collect()
}

pub fn hooks_status(settings: &Path, hook_exe: &Path) -> Result<HookState, HookError> {
    let (v, _) = load(settings)?;
    let wanted = hook_command(hook_exe);
    let per_event: Vec<Vec<&Value>> = EVENTS.iter().map(|ev| our_hooks(&v, ev)).collect();
    if per_event.iter().all(Vec::is_empty) {
        return Ok(HookState::Absent);
    }
    let complete = per_event.iter().all(|h| !h.is_empty());
    let current = per_event
        .iter()
        .flatten()
        .all(|h| h.get("command").and_then(Value::as_str) == Some(wanted.as_str()));
    Ok(if complete && current && hook_exe.is_file() { HookState::Installed } else { HookState::Stale })
}

fn make_backup(backup_dir: &Path, original: Option<&str>) -> Result<PathBuf, HookError> {
    fs::create_dir_all(backup_dir)?;
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let backup = backup_dir.join(format!("settings.json.memcore-backup-{ms}"));
    fs::write(&backup, original.unwrap_or("{}"))?;
    Ok(backup)
}

/// Installs our hooks, or repairs them: an entry of ours calling another path is rewritten
/// in place. `Ok(None)` = already up to date, nothing written (no backup either).
pub fn install_hooks(settings: &Path, hook_exe: &Path, backup_dir: &Path) -> Result<Option<PathBuf>, HookError> {
    let (before, original) = load(settings)?;
    let mut v = before.clone();

    let command = hook_command(hook_exe);
    let root = v.as_object_mut().expect("checked object");
    let hooks = root.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().ok_or(HookError::InvalidJson)?;
    for ev in EVENTS {
        let arr = hooks.entry(ev).or_insert_with(|| Value::Array(Vec::new()));
        let arr = arr.as_array_mut().ok_or(HookError::InvalidJson)?;
        if arr.iter().any(entry_is_ours) {
            for h in arr.iter_mut().filter_map(|e| e.get_mut("hooks").and_then(Value::as_array_mut)).flatten() {
                if is_ours(h) && h.get("command").and_then(Value::as_str) != Some(command.as_str()) {
                    if let Some(obj) = h.as_object_mut() {
                        obj.insert("command".into(), Value::String(command.clone()));
                    }
                }
            }
        } else {
            arr.push(json!({
                "matcher": "*",
                "hooks": [{ "type": "command", "command": command, "timeout": 2 }]
            }));
        }
    }
    if v == before && original.is_some() {
        return Ok(None);
    }

    let backup = make_backup(backup_dir, original.as_deref())?;
    let nl = original.as_deref().is_some_and(|t| t.ends_with('\n'));
    write_atomic(settings, &v, nl)?;
    Ok(Some(backup))
}

/// Removes only our entries. `Ok(None)` = nothing to remove, nothing written.
/// Otherwise backs up first and returns the backup path.
pub fn uninstall_hooks(settings: &Path, backup_dir: &Path) -> Result<Option<PathBuf>, HookError> {
    let (before, original) = load(settings)?;
    let Some(original) = original else { return Ok(None) };
    let mut v = before.clone();

    let root = v.as_object_mut().expect("checked object");
    let mut drop_hooks = false;
    if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        let mut removed_any = false;
        for ev in EVENTS {
            let Some(arr) = hooks.get_mut(ev).and_then(Value::as_array_mut) else { continue };
            let was_nonempty = !arr.is_empty();
            let len_before = arr.len();
            let mut changed = false;
            arr.retain_mut(|entry| {
                if !entry_is_ours(entry) {
                    return true;
                }
                changed = true;
                if let Some(h) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                    h.retain(|x| !is_ours(x));
                    return !h.is_empty();
                }
                true
            });
            if changed || arr.len() != len_before {
                removed_any = true;
            }
            if was_nonempty && arr.is_empty() {
                hooks.shift_remove(ev);
            }
        }
        drop_hooks = removed_any && hooks.is_empty();
    }
    if drop_hooks {
        root.shift_remove("hooks");
    }
    if v == before {
        return Ok(None);
    }

    let backup = make_backup(backup_dir, Some(&original))?;
    write_atomic(settings, &v, original.ends_with('\n'))?;
    Ok(Some(backup))
}
