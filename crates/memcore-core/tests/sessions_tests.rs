use memcore_core::sessions::Sessions;

const MIN: i64 = 60_000;

#[test]
fn sessions_expire_after_30_min() {
    let mut s = Sessions::default();
    s.touch("s1", 0);
    assert_eq!(s.active(29 * MIN), vec!["s1".to_string()]);
    assert!(s.active(31 * MIN).is_empty());

    s.touch("s1", 40 * MIN);
    assert_eq!(s.active(41 * MIN), vec!["s1".to_string()]);
    s.end("s1");
    assert!(s.active(41 * MIN).is_empty());
}

#[test]
fn touch_keeps_latest_timestamp_and_active_is_sorted() {
    let mut s = Sessions::default();
    s.touch("b", 10 * MIN);
    s.touch("a", 10 * MIN);
    s.touch("b", 0); // late, older event must not age the session
    assert_eq!(s.active(39 * MIN), vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn full_id_and_its_first_8_chars_are_one_session() {
    // Hooks and backfill carry the full id; the brain sends only its first 8 characters.
    let mut s = Sessions::default();
    s.touch("0123abcd-1111-2222-3333-444455556666", 0);
    s.touch("0123abcd", MIN);
    assert_eq!(s.active(2 * MIN), vec!["0123abcd".to_string()]);
    s.end("0123abcd-1111-2222-3333-444455556666");
    assert!(s.active(2 * MIN).is_empty());
}

#[test]
fn short_id_keeps_short_and_non_ascii_ids_intact() {
    use memcore_core::sessions::short_id;
    assert_eq!(short_id("abc"), "abc");
    assert_eq!(short_id("0123abcd-ffff"), "0123abcd");
    assert_eq!(short_id("ééééééééé"), "éééééééé");
}
