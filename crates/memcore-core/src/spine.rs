//! Order of the vertebrae on the spine: by 30-day usage, stable for an hour.
use std::collections::{HashMap, HashSet};

const REORDER_MS: i64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineOrder {
    pub slugs: Vec<String>,
    pub decided_ms: i64,
}

fn by_usage(slugs: &mut [String], usage: &HashMap<String, u32>) {
    slugs.sort_by(|a, b| {
        let (ua, ub) = (usage.get(a).copied().unwrap_or(0), usage.get(b).copied().unwrap_or(0));
        ub.cmp(&ua).then_with(|| a.cmp(b))
    });
}

/// Descending usage, ties by slug. `prev` order is kept for an hour; new projects are
/// appended and vanished ones removed immediately.
pub fn spine_order(
    projects: &[String],
    usage: &HashMap<String, u32>,
    now_ms: i64,
    prev: Option<&SpineOrder>,
) -> SpineOrder {
    let mut seen = HashSet::new();
    let mut current: Vec<String> = projects.iter().filter(|p| seen.insert((*p).clone())).cloned().collect();
    let fresh = |mut v: Vec<String>| {
        by_usage(&mut v, usage);
        SpineOrder { slugs: v, decided_ms: now_ms }
    };
    let Some(prev) = prev else { return fresh(current) };
    if now_ms - prev.decided_ms >= REORDER_MS {
        return fresh(current);
    }
    let have: HashSet<&String> = prev.slugs.iter().collect();
    let mut slugs: Vec<String> = prev.slugs.iter().filter(|s| seen.contains(*s)).cloned().collect();
    current.retain(|p| !have.contains(p));
    by_usage(&mut current, usage);
    slugs.extend(current);
    SpineOrder { slugs, decided_ms: prev.decided_ms }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    fn u(v: &[(&str, u32)]) -> HashMap<String, u32> {
        v.iter().map(|(k, n)| (k.to_string(), *n)).collect()
    }

    #[test]
    fn sorts_by_usage_then_slug() {
        let o = spine_order(&s(&["b", "a", "c"]), &u(&[("c", 9), ("a", 1), ("b", 1)]), 100, None);
        assert_eq!(o.slugs, s(&["c", "a", "b"]));
        assert_eq!(o.decided_ms, 100);
    }

    #[test]
    fn keeps_order_within_the_hour() {
        let prev = SpineOrder { slugs: s(&["a", "b"]), decided_ms: 0 };
        let o = spine_order(&s(&["a", "b"]), &u(&[("b", 50)]), 3_599_999, Some(&prev));
        assert_eq!(o.slugs, s(&["a", "b"]));
        assert_eq!(o.decided_ms, 0);
    }

    #[test]
    fn reorders_after_an_hour() {
        let prev = SpineOrder { slugs: s(&["a", "b"]), decided_ms: 0 };
        let o = spine_order(&s(&["a", "b"]), &u(&[("b", 50)]), 3_600_000, Some(&prev));
        assert_eq!(o.slugs, s(&["b", "a"]));
        assert_eq!(o.decided_ms, 3_600_000);
    }

    #[test]
    fn appends_new_and_drops_vanished_immediately() {
        let prev = SpineOrder { slugs: s(&["a", "b", "c"]), decided_ms: 10 };
        let o = spine_order(&s(&["c", "a", "z", "y"]), &u(&[("y", 5)]), 20, Some(&prev));
        assert_eq!(o.slugs, s(&["a", "c", "y", "z"]));
        assert_eq!(o.decided_ms, 10);
    }

    #[test]
    fn duplicates_and_empty() {
        let o = spine_order(&s(&["a", "a"]), &HashMap::new(), 1, None);
        assert_eq!(o.slugs, s(&["a"]));
        assert!(spine_order(&[], &HashMap::new(), 1, None).slugs.is_empty());
    }
}
