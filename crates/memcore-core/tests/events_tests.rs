use memcore_core::events::*;
use serde_json::json;
use std::path::{Path, PathBuf};

fn pd() -> PathBuf {
    PathBuf::from("C:\\Users\\demo\\.claude\\projects")
}

const MEM: &str = "C:\\Users\\demo\\.claude\\projects\\C--Projects\\memory\\cleanup-rule.md";

fn brain(ty: &str, phase: &str, file: &str) -> serde_json::Value {
    json!({"kind":"event","type":ty,"phase":phase,"tool":"Read","file":file,"id":"1",
           "detail":"d","timestamp":1234567,"session":"abcd1234","tuid":"tu_1"})
}

#[test]
fn brain_read_pre_is_recall() {
    let e = classify_brain(&brain("read", "pre", MEM), &pd()).unwrap();
    assert_eq!(e.kind, MemEventKind::Recall);
    assert_eq!(e.ts_ms, 1234567);
    assert_eq!(e.session.as_deref(), Some("abcd1234"));
}

#[test]
fn brain_read_post_ignored() {
    assert!(classify_brain(&brain("read", "post", MEM), &pd()).is_none());
}

#[test]
fn brain_write_post_is_write() {
    let e = classify_brain(&brain("write", "post", MEM), &pd()).unwrap();
    assert_eq!(e.kind, MemEventKind::Write);
    assert_eq!(e.tool_use_id.as_deref(), Some("tu_1"));
}

#[test]
fn case_and_slashes() {
    assert!(is_memory_path("c:/users/DEMO/.claude/projects/c--projects/memory/X.md", &pd()));
    assert!(is_memory_path("C:\\Users\\demo\\.claude\\projects\\C--Projects\\memory\\MEMORY.md", &pd()));
    assert!(!is_memory_path("C:\\Users\\demo\\.claude\\projects\\C--Projects\\memory\\sub\\x.md", &pd()));
    assert!(!is_memory_path("C:\\Users\\demo\\.claude\\projects\\C--Projects\\memory\\x.txt", &pd()));
    assert!(!is_memory_path("C:\\Users\\demo\\.claude\\projects\\memory\\x.md", &pd()));
    assert_eq!(norm_path("C:\\A\\b"), "c:/a/b");
    let _ = Path::new("");
}

#[test]
fn non_memory_ignored() {
    assert!(classify_brain(&brain("read", "pre", "C:\\Projects\\README.md"), &pd()).is_none());
}

#[test]
fn brain_claude_md_load() {
    let e = classify_brain(&brain("read", "pre", "C:\\Projects\\claude.md"), &pd()).unwrap();
    assert_eq!(e.kind, MemEventKind::ClaudeMdLoad);
}

#[test]
fn hook_instructions_loaded() {
    let v = json!({"hook_event_name":"InstructionsLoaded","file_path":"C:\\Projects\\CLAUDE.md",
        "load_reason":"session_start","session_id":"abc"});
    let e = classify_hook(&v).unwrap();
    assert_eq!(e.kind, MemEventKind::ClaudeMdLoad);
    assert_eq!(e.detail.as_deref(), Some("session_start"));
    assert_eq!(e.session.as_deref(), Some("abc"));
}

#[test]
fn hook_session_start_and_end() {
    let s = classify_hook(&json!({"hook_event_name":"SessionStart","session_id":"s","cwd":"C:\\Projects","source":"startup"})).unwrap();
    assert_eq!(s.kind, MemEventKind::SessionStart);
    assert_eq!(s.detail.as_deref(), Some("startup"));
    assert_eq!(s.path, Some(PathBuf::from("C:\\Projects")));
    let e = classify_hook(&json!({"hook_event_name":"SessionEnd","session_id":"s"})).unwrap();
    assert_eq!(e.kind, MemEventKind::SessionEnd);
    assert!(classify_hook(&json!({"hook_event_name":"Other"})).is_none());
}

#[test]
fn serde_snake_case() {
    assert_eq!(serde_json::to_string(&MemEventKind::ClaudeMdLoad).unwrap(), "\"claude_md_load\"");
}

#[test]
fn instructions_loaded_only_for_md_files() {
    let load = |p: &str| classify_hook(&json!({"hook_event_name":"InstructionsLoaded","file_path":p,"session_id":"abc"}));
    assert!(load("C:\\Projects\\CLAUDE.md").is_some());
    assert!(load("C:\\Projects\\rules\\CODE.MD").is_some());
    assert!(load("C:\\Projects\\run.exe").is_none());
    assert!(load("C:\\Projects\\CLAUDE.md.bak").is_none());
    assert!(classify_hook(&json!({"hook_event_name":"InstructionsLoaded","session_id":"abc"})).is_none());
}
