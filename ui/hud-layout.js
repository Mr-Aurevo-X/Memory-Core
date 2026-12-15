// Neural Core-style panels of full mode: pure logic (layout, bounds, persistence, feed).
// No DOM here: tested by tests/js/hud-layout.test.mjs.

/** Panels, in the order of the Settings tab. `x`/`y`: default top-left corner; `right` = anchored to the right. */
export const HUD_PANELS = [
  { id: 'head', label: 'Header', x: 12, y: 32, w: 300, fit: true },
  { id: 'feed', label: 'Action feed', x: 12, y: 104, w: 300 },
  { id: 'tel', label: 'Telemetry', x: 12, y: 32, w: 250, right: true },
  { id: 'scan', label: 'Code and memory', x: 12, y: 316, w: 250, right: true },
  { id: 'hot', label: 'Heat map', x: 12, y: 660, w: 250, right: true },
];
export const HUD_KEY = 'memcore.hud.v1';
export const FILTER_KEY = 'memcore.filters.v1';
const MIN_VISIBLE = 40;
export const NARROW_MAP = 760;   // below this, the right column starts folded   // a panel always keeps at least 40 px (and its title bar) inside the map

/**
 * Default layout for a map of width `mapW`. `x` counts from the left edge, or from the
 * right edge when `right` is true (the panel then follows that edge when the window is resized).
 */
export function defaultLayout(mapW) {
  const out = {};
  for (const p of HUD_PANELS) {
    out[p.id] = { x: p.x, y: p.y, right: !!p.right, auto: true, folded: !!p.right && mapW < NARROW_MAP, hidden: false };
  }
  return out;
}

/** Left edge in pixels of a layout entry. */
export function leftOf(entry, w, mapW) {
  return entry.right ? mapW - w - entry.x : entry.x;
}

/** Entry after a drag to left position `left`: anchored to the edge closest to the panel's center. */
export function anchorAt(left, top, w, mapW) {
  const right = left + w / 2 > mapW / 2;
  return { x: Math.round(right ? mapW - w - left : left), y: Math.round(top), right, auto: false };
}

/**
 * Merges a saved layout (possibly corrupted or from another version) with the default
 * layout: unknown fields ignored, invalid numbers replaced, new panels added.
 */
export function mergeLayout(saved, mapW) {
  const base = defaultLayout(mapW);
  if (!saved || typeof saved !== 'object') return base;
  for (const id of Object.keys(base)) {
    const s = saved[id];
    if (!s || typeof s !== 'object') continue;
    const b = base[id];
    if (Number.isFinite(s.x)) b.x = s.x;
    if (Number.isFinite(s.y)) b.y = s.y;
    if (typeof s.right === 'boolean') b.right = s.right;
    if (typeof s.auto === 'boolean') b.auto = s.auto;
    b.folded = s.folded === true;
    b.hidden = s.hidden === true;
    if (Number.isFinite(s.w)) b.w = s.w;
    if (Number.isFinite(s.h)) b.h = s.h;
  }
  return base;
}

/**
 * Panels never moved (`auto`): stacked top to bottom on their side, 10 px apart, in the order of
 * HUD_PANELS; the first on each side keeps its default `y`. `heights`: id -> displayed height
 * (0 for a hidden panel). Returns id -> y.
 */
export function stackAuto(layout, heights) {
  const out = {};
  const next = { left: null, right: null };
  for (const p of HUD_PANELS) {
    const l = layout[p.id];
    if (!l?.auto || l.hidden) continue;
    const side = l.right ? 'right' : 'left';
    out[p.id] = next[side] ?? p.y;
    next[side] = out[p.id] + (heights[p.id] ?? 0) + 10;
  }
  return out;
}

/** Keeps the panel (width `w`) inside the `mapW` × `mapH` map: the title bar stays grabbable. */
export function clampPos(x, y, w, mapW, mapH) {
  const cx = Math.min(Math.max(x, MIN_VISIBLE - w), Math.max(0, mapW - MIN_VISIBLE));
  const cy = Math.min(Math.max(y, 0), Math.max(0, mapH - 28));
  return { x: Math.round(cx), y: Math.round(cy) };
}

export const MIN_W = 180;
export const MIN_H = 60;

/**
 * Size after a resize from the bottom-right grip: at least MIN_W × MIN_H (and the default width for
 * a panel that fits its content), at most the map. Returns whole pixels.
 */
export function clampSize(w, h, def, mapW, mapH) {
  const minW = def?.fit ? def.w : MIN_W;
  const cw = Math.min(Math.max(w, minW), Math.max(minW, mapW));
  const ch = Math.min(Math.max(h, MIN_H), Math.max(MIN_H, mapH));
  return { w: Math.round(cw), h: Math.round(ch) };
}

export function parseJson(text) {
  try { return JSON.parse(text); } catch (_) { return null; }
}

/** Persisted memory filters: string lists only. */
export function parseFilters(text) {
  const v = parseJson(text);
  const list = (a) => (Array.isArray(a) ? a.filter((x) => typeof x === 'string') : []);
  return { types: list(v?.types), projects: list(v?.projects) };
}

// ------------------------------------------------------------------ action feed
/** Label and color of a code action (`mem://code`) or memory action (`mem://event`). */
export const FEED_STYLE = {
  read: ['READ', 'cyan'], write: ['WRITE', 'orange'], create: ['CREATE', 'green'], bash: ['EXEC', 'violet'],
  think: ['THINK', 'white'], recall: ['RECALL', 'green'], mwrite: ['MEMORY', 'orange'], mcreate: ['MEMORY+', 'green'],
  mdelete: ['FORGET', 'grey'], claude_md_load: ['CLAUDE.MD', 'cyan'], session_start: ['SESSION', 'yellow'],
  session_end: ['END', 'grey'],
};

/** Shortens a path for a feed line: `…/folder/file`. */
export function shortPath(p, keep = 2) {
  const parts = String(p ?? '').split(/[\\/]/).filter(Boolean);
  if (parts.length <= keep) return parts.join('/');
  return '…/' + parts.slice(-keep).join('/');
}

/** Feed line for a `mem://code`: { kind, tag, color, text }. */
export function codeLine(c) {
  let kind = ['read', 'write', 'bash', 'think'].includes(c?.kind) ? c.kind : 'think';
  if (kind === 'write' && /create/i.test(c?.detail ?? '')) kind = 'create';
  const [tag, color] = FEED_STYLE[kind];
  let text;
  if (kind === 'bash') text = c.detail ? `$ ${c.detail}` : (c.tool ?? 'Bash');
  else if (c?.file) text = shortPath(c.file, 3);
  else if (c?.id) text = c.id;
  else text = [c?.tool, c?.detail].filter(Boolean).join(' · ') || '—';
  return { kind, tag, color, text: String(text).replace(/\s+/g, ' ') };
}

/** Feed line for a `mem://event` (memory). */
export function memoryLine(e) {
  const k = e?.kind;
  const kind = k === 'write' ? 'mwrite' : k === 'create' ? 'mcreate' : k === 'delete' ? 'mdelete' : k;
  const st = FEED_STYLE[kind];
  if (!st) return null;
  const text = e.path ? shortPath(e.path, 2) : e.session ? String(e.session).slice(0, 8) : '—';
  return { kind, tag: st[0], color: st[1], text };
}

/** Operations-per-minute counter: keeps the timestamps of the last 60 seconds. */
export function createRate() {
  const times = [];
  return {
    hit(now) { times.push(now); this.count(now); },
    count(now) { while (times.length && now - times[0] > 60000) times.shift(); return times.length; },
  };
}

/** Heat map: most-written files, hottest to coldest (at most `n`). */
export function topHot(map, n = 6) {
  return [...map.entries()].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).slice(0, n);
}

/** Footer of the "Code & memory" panel before any scan result: no code folder, or a scan to come. */
export function scanPendingLabel(rootCount) {
  return rootCount > 0 ? 'SCAN PENDING…' : 'NO CODE FOLDER';
}
