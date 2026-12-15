use memcore_core::backfill::backfill;
use memcore_core::events::{MemEvent, MemEventKind};
use memcore_core::stats::Journal;
use std::path::Path;

fn setup() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("projects");
    let slug = proj.join("C--Projects");
    std::fs::create_dir_all(&slug).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/transcripts/C--Projects/s1.jsonl");
    let txt = std::fs::read_to_string(src)
        .unwrap()
        .replace("@@PROJ@@", &proj.to_string_lossy().replace('\\', "/"));
    std::fs::write(slug.join("s1.jsonl"), txt).unwrap();
    tmp
}

fn run(tmp: &tempfile::TempDir) -> (Vec<MemEvent>, Vec<memcore_core::backfill::SessionMeta>) {
    backfill(&tmp.path().join("projects"))
}

#[test]
fn counts_recalls_and_writes() {
    let tmp = setup();
    let (evs, _) = run(&tmp);
    assert_eq!(evs.iter().filter(|e| e.kind == MemEventKind::Recall).count(), 2);
    assert_eq!(evs.iter().filter(|e| e.kind == MemEventKind::Write).count(), 1);
    let r = evs.iter().find(|e| e.tool_use_id.as_deref() == Some("toolu_r1")).unwrap();
    assert_eq!(r.session.as_deref(), Some("sess-1"));
    assert_eq!(r.ts_ms, 1_797_296_401_500); // 2026-12-15T01:00:01.500Z
}

#[test]
fn nested_memory_is_claude_md() {
    let tmp = setup();
    let (evs, _) = run(&tmp);
    let c: Vec<_> = evs.iter().filter(|e| e.kind == MemEventKind::ClaudeMdLoad).collect();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].path.as_deref(), Some(Path::new("C:\\Projects\\CLAUDE.md")));
}

#[test]
fn no_content_leaks() {
    let tmp = setup();
    let res = run(&tmp);
    assert!(!format!("{:?}", res).contains("SECRET-CANARY-42"));
    let jdir = tmp.path().join("journal");
    let mut j = Journal::open(&jdir).unwrap();
    j.append(&res.0).unwrap();
    let raw = std::fs::read_to_string(jdir.join("events.jsonl")).unwrap();
    assert!(!raw.is_empty());
    assert!(!raw.contains("SECRET-CANARY-42"));
}

#[test]
fn bad_lines_skipped() {
    let tmp = setup();
    let (evs, _) = run(&tmp);
    // events after the `{oops` line are still read
    assert!(evs.iter().any(|e| e.kind == MemEventKind::Write));
}

#[test]
fn session_title() {
    let tmp = setup();
    let (_, sessions) = run(&tmp);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("Test title"));
    assert_eq!(sessions[0].project, "C--Projects");
    assert_eq!(sessions[0].id, "sess-1");
    assert_eq!(sessions[0].last_ts, 1_797_296_406_000);
}

#[test]
fn non_utf8_transcript_line_skipped_without_stopping() {
    let tmp = setup();
    let f = tmp.path().join("projects").join("C--Projects").join("s1.jsonl");
    let mut bytes = b"\xff\xfe garbage\n".to_vec();
    bytes.extend(std::fs::read(&f).unwrap());
    std::fs::write(&f, bytes).unwrap();
    let (evs, _) = run(&tmp);
    assert!(evs.iter().any(|e| e.kind == MemEventKind::Write));
    assert!(evs.iter().any(|e| e.kind == MemEventKind::Recall));
}
