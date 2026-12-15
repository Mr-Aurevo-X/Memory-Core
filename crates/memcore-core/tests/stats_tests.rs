use memcore_core::events::{MemEvent, MemEventKind};
use memcore_core::stats::{glow, size_factor, Journal};
use std::path::PathBuf;

fn ev(kind: MemEventKind, path: Option<&str>, session: &str, ts: i64, tuid: Option<&str>) -> MemEvent {
    MemEvent {
        kind,
        path: path.map(PathBuf::from),
        session: Some(session.to_string()),
        ts_ms: ts,
        tool_use_id: tuid.map(String::from),
        detail: None,
    }
}

#[test]
fn dedupe_by_tool_use_id() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    let e = ev(MemEventKind::Recall, Some("C:/A/m.md"), "s1", 10, Some("t1"));
    assert_eq!(j.append(&[e.clone()]).unwrap(), 1);
    assert_eq!(j.append(&[e]).unwrap(), 0);
}

#[test]
fn dedupe_fallback_triplet() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    let e = ev(MemEventKind::Recall, Some("C:\\A\\m.md"), "s1", 10, None);
    let same = ev(MemEventKind::Recall, Some("c:/a/M.md"), "s1", 10, None);
    assert_eq!(j.append(&[e]).unwrap(), 1);
    assert_eq!(j.append(&[same]).unwrap(), 0);
}

#[test]
fn survives_reopen() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    j.append(&[
        ev(MemEventKind::Recall, Some("c:/a/m.md"), "s1", 10, Some("a")),
        ev(MemEventKind::Write, Some("c:/a/m.md"), "s2", 20, Some("b")),
        ev(MemEventKind::Create, Some("c:/a/m.md"), "s2", 30, Some("c")),
        ev(MemEventKind::Delete, Some("c:/a/m.md"), "s2", 40, Some("d")),
        ev(MemEventKind::ClaudeMdLoad, Some("c:/a/CLAUDE.md"), "s3", 50, None),
        ev(MemEventKind::SessionEnd, Some("c:/a/m.md"), "s3", 60, None),
        ev(MemEventKind::SessionStart, None, "s3", 70, None),
    ])
    .unwrap();
    let before = j.aggregate();
    let m = &before["c:/a/m.md"];
    assert_eq!((m.recalls, m.writes), (1, 2));
    assert_eq!((m.last_recall, m.last_write), (Some(10), Some(30)));
    assert_eq!(m.sessions, vec!["s1", "s2"]);
    assert_eq!(before["c:/a/claude.md"].recalls, 1);
    drop(j);
    let mut j2 = Journal::open(d.path()).unwrap();
    assert_eq!(j2.aggregate(), before);
    // dedup keys reloaded
    assert_eq!(j2.append(&[ev(MemEventKind::Recall, Some("c:/a/m.md"), "s1", 10, Some("a"))]).unwrap(), 0);
}

#[test]
fn corrupt_line_skipped_and_last_five_sessions() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    let evs: Vec<_> = (1..=7)
        .map(|i| ev(MemEventKind::Recall, Some("p.md"), &format!("s{i}"), i, None))
        .collect();
    j.append(&evs).unwrap();
    drop(j);
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(d.path().join("events.jsonl")).unwrap();
    writeln!(f, "{{garbage").unwrap();
    let j = Journal::open(d.path()).unwrap();
    let s = &j.aggregate()["p.md"];
    assert_eq!(s.recalls, 7);
    assert_eq!(s.sessions, vec!["s3", "s4", "s5", "s6", "s7"]);
}

#[test]
fn size_values() {
    assert_eq!(size_factor(0), 1.0);
    assert_eq!(size_factor(1), 2.0);
    assert_eq!(size_factor(3), 3.0);
    assert_eq!(size_factor(100), 3.0);
}

#[test]
fn glow_values() {
    let day = 86_400_000i64;
    let now = 1_000 * day;
    assert_eq!(glow(Some(now), now), 1.0);
    assert_eq!(glow(Some(now - 7 * day), now), 1.0);
    assert!((glow(Some(now - (48.5 * day as f64) as i64), now) - 0.65).abs() < 0.01);
    assert!((glow(Some(now - 90 * day), now) - 0.3).abs() < 1e-6);
    assert!((glow(Some(now - 400 * day), now) - 0.3).abs() < 1e-6);
    assert_eq!(glow(None, now), 0.3);
}

#[test]
fn trailing_partial_line_repaired_on_open() {
    let d = tempfile::tempdir().unwrap();
    drop(Journal::open(d.path()).unwrap());
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(d.path().join("events.jsonl")).unwrap();
        write!(f, "{{garbage").unwrap();
    }
    let mut j = Journal::open(d.path()).unwrap();
    assert_eq!(j.append(&[ev(MemEventKind::Recall, Some("p.md"), "s1", 1, Some("x"))]).unwrap(), 1);
    drop(j);
    let j = Journal::open(d.path()).unwrap();
    assert_eq!(j.aggregate()["p.md"].recalls, 1);
}

#[test]
fn non_utf8_line_skipped_without_stopping() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    j.append(&[ev(MemEventKind::Recall, Some("p.md"), "s1", 1, Some("a"))]).unwrap();
    drop(j);
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(d.path().join("events.jsonl")).unwrap();
        f.write_all(b"\xff\xfe\xfd\n").unwrap();
    }
    let mut j = Journal::open(d.path()).unwrap();
    j.append(&[ev(MemEventKind::Recall, Some("p.md"), "s1", 2, Some("b"))]).unwrap();
    drop(j);
    let j = Journal::open(d.path()).unwrap();
    assert_eq!(j.events().len(), 2);
    assert_eq!(j.aggregate()["p.md"].recalls, 2);
}

#[test]
fn appended_events_are_on_disk_after_append_returns() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    let evs: Vec<_> = (0..50).map(|i| ev(MemEventKind::Recall, Some("p.md"), "s1", i, None)).collect();
    assert_eq!(j.append(&evs).unwrap(), 50);
    // Journal still open: the buffered writer must have been flushed by `append`.
    let raw = std::fs::read_to_string(d.path().join("events.jsonl")).unwrap();
    assert_eq!(raw.lines().count(), 50);
}

#[test]
fn full_and_short_session_ids_count_once() {
    let d = tempfile::tempdir().unwrap();
    let mut j = Journal::open(d.path()).unwrap();
    j.append(&[
        ev(MemEventKind::Recall, Some("p.md"), "0123abcd-1111-2222", 1, Some("a")),
        ev(MemEventKind::Recall, Some("p.md"), "0123abcd", 2, Some("b")),
    ])
    .unwrap();
    assert_eq!(j.aggregate()["p.md"].sessions, vec!["0123abcd"]);
    // The journal keeps what it was given.
    assert_eq!(j.events()[0].session.as_deref(), Some("0123abcd-1111-2222"));
}
