// Data for the two scenes (overview, project galaxy) and the event queue
// during an engine swap. Pure logic (no DOM, no three.js), tested by tests/js/scene-data.test.mjs.

/**
 * Graph given to `overview.setSpine`: without hidden projects (their vertebrae disappear) and,
 * if `keep` is provided, without the memories it rejects (full-mode type filters).
 */
export function overviewGraph(graph, { hidden = new Set(), keep = null } = {}) {
  const g = graph || {};
  const shown = (slug) => !hidden.has(slug);
  return {
    ...g,
    projects: (g.projects || []).filter((p) => shown(p.slug)),
    spine: (g.spine || []).filter(shown),
    nodes: (g.nodes || []).filter((n) => shown(n.project) && (!keep || n.isIndex || keep(n))),
    edges: [],
  };
}

/** Nodes and links of a single project for the galaxy; `keep` = panel filters (type, project). */
export function galaxyGraph(graph, slug, keep = () => true) {
  const g = graph || {};
  const nodes = (g.nodes || []).filter((n) => n.project === slug && keep(n));
  const ids = new Set(nodes.map((n) => n.id));
  const edges = (g.edges || []).filter((e) => ids.has(e.from) && ids.has(e.to));
  return { nodes, edges };
}

/**
 * Queue of events received while no engine can play them (startup, engine swap).
 * `hold()` opens the queue, `offer(item)` returns true if the item is kept, `release(play)` replays in
 * order then closes the queue. Items older than `maxAgeMs` or beyond `max` are dropped.
 */
export function createReplayQueue({ max = 200, maxAgeMs = 10000, now = () => Date.now() } = {}) {
  let held = false;
  let items = [];
  return {
    get held() { return held; },
    get size() { return items.length; },
    hold() { held = true; },
    offer(item) {
      if (!held) return false;
      items.push({ item, at: now() });
      if (items.length > max) items.splice(0, items.length - max);
      return true;
    },
    release(play) {
      const t = now(), list = items;
      items = []; held = false;
      for (const { item, at } of list) if (t - at <= maxAgeMs) play(item);
    },
  };
}
