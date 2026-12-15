// Compact mode (screen corner): the overview alone (code tree · mascot · spine), transparent
// background, fixed framing, 4 s event label. Projects in `hiddenProjects` (settings) lose their
// vertebra: their events only make the mascot jump. Dragging moves the window; double-click: full mode.
// All text goes through textContent.
import { createOverview } from './engine/overview.js';
import { pauseWhenHidden } from './frugal.js';
import { overviewGraph, createReplayQueue } from './scene-data.js';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const listen = (name, cb) => T.event.listen(name, (e) => cb(e.payload));
const $ = (id) => document.getElementById(id);
const norm = (p) => String(p ?? '').replace(/\\/g, '/').toLowerCase();
const PENDING_MS = 10000;

const state = {
  graph: { nodes: [], edges: [], projects: [], claudeMd: [], sessions: [], spine: [] },
  ringByNorm: new Map(),  // normalized CLAUDE.md path -> ring id
  hidden: new Set(),      // slugs hidden in compact mode
  pendingRings: [],       // CLAUDE.md files loaded before they are in the necklace
};
let ov = null;
const queue = createReplayQueue();   // events received before the scene is ready

// ------------------------------------------------------------------ graph -> scene
/** setSpine on every graph: hidden projects removed (ranks computed Rust-side over all projects). */
function pushSpine() {
  ov.setSpine(overviewGraph(state.graph, { hidden: state.hidden }));
}

function applyGraph(g) {
  state.graph = g;
  state.ringByNorm = new Map(g.claudeMd.map((p) => [norm(p), p]));
  pushSpine();
  if (!$('projects').hidden) renderProjects();
  flushPending();
}

// ------------------------------------------------------------------ live events
/** The overview routes by itself: hidden project (vertebra absent) or unknown -> the mascot alone. */
function play(item) {
  if (item.type === 'code') { ov.codeActivity(item.c); return; }
  const e = item.e;
  if (!ov.memoryEvent(e) && e.kind === 'claude_md_load' && e.path) state.pendingRings.push({ path: norm(e.path), at: Date.now() });
}
const toScene = (item) => { if (!queue.offer(item)) play(item); };

/** A never-seen CLAUDE.md joins the necklace with the next graph: replay its glow. */
function flushPending() {
  const now = Date.now();
  state.pendingRings = state.pendingRings.filter((r) => {
    if (now - r.at > PENDING_MS) return false;
    const ring = state.ringByNorm.get(r.path);
    if (!ring) return true;
    ov.memoryEvent({ kind: 'claude_md_load', path: ring });
    return false;
  });
}

// ------------------------------------------------------------------ hidden projects
function renderProjects() {
  const box = $('projects');
  const rows = state.graph.projects.map((p) => {
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.checked = !state.hidden.has(p.slug);
    input.addEventListener('change', () => setHidden(p.slug, !input.checked, input));
    const label = document.createElement('label');
    label.title = p.slug;
    const name = document.createElement('span');
    name.textContent = p.label;
    const count = document.createElement('small');
    count.textContent = String(p.count);
    label.append(input, name, count);
    return label;
  });
  const title = document.createElement('h2');
  title.textContent = 'Projects shown';
  if (!rows.length) {
    const empty = document.createElement('p');
    empty.className = 'mc-cempty';
    empty.textContent = 'no projects';
    rows.push(empty);
  }
  box.replaceChildren(title, ...rows);
}

async function setHidden(slug, hide, input) {
  const before = new Set(state.hidden);
  if (hide) state.hidden.add(slug); else state.hidden.delete(slug);
  pushSpine();
  try {
    await invoke('set_hidden_projects', { slugs: [...state.hidden] });
  } catch (_) {
    state.hidden = before;                               // not saved: roll back
    input.checked = !state.hidden.has(slug);
    pushSpine();
  }
}

function toggleProjects(open = $('projects').hidden) {
  $('projects').hidden = !open;
  $('btnProjects').setAttribute('aria-expanded', String(open));
  document.body.classList.toggle('is-open', open);
  if (open) renderProjects();
}

// ------------------------------------------------------------------ window
const toFull = () => invoke('switch_mode', { mode: 'full' }).catch(() => {});

function bindWindow() {
  const win = T.window?.getCurrentWindow?.();
  // Dragging anywhere on the map moves the window; the 2nd press of a double-click toggles.
  $('map').addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    if (!$('projects').hidden) { toggleProjects(false); return; }
    if (e.detail >= 2) { toFull(); return; }
    win?.startDragging?.().catch(() => {});
  });
  $('map').addEventListener('dblclick', toFull);
  $('btnFull').addEventListener('click', toFull);
  $('btnProjects').addEventListener('click', () => toggleProjects());
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !$('projects').hidden) toggleProjects(false); });
}

function setBrain(online) {
  $('brain').classList.toggle('is-off', !online);
  $('brain').title = online ? 'brain online' : 'brain offline';
}

// ------------------------------------------------------------------ startup
async function start() {
  const css = getComputedStyle(document.documentElement);
  const palette = {};
  for (const k of ['cyan', 'orange', 'green', 'violet', 'grey']) palette[k] = css.getPropertyValue('--' + k).trim();
  queue.hold();
  bindWindow();

  const mascot = await invoke('get_mascot').catch(() => null);   // an unreadable mascot: nothing drawn
  ov = createOverview($('gl'), { palette, transparent: true, mascot });
  await pauseWhenHidden(ov);
  const settings = await invoke('get_settings');
  state.hidden = new Set(settings.hiddenProjects ?? []);
  await listen('mem://settings', async () => ov.setMascot(await invoke('get_mascot').catch(() => null)));
  await listen('mem://graph', applyGraph);
  await listen('mem://event', (e) => toScene({ type: 'mem', e }));
  await listen('mem://code', (c) => toScene({ type: 'code', c }));
  let treeEventSeen = false;   // a mem://tree already received is newer than a get_tree still in flight
  await listen('mem://tree', (t) => { treeEventSeen = true; ov.setTree(t); });
  await listen('mem://tree-diff', (d) => ov.applyTreeDiff(d));
  await listen('mem://brain', setBrain);
  const tree = await invoke('get_tree').catch(() => null);   // empty until the first scan: mem://tree follows
  if (tree && !treeEventSeen) ov.setTree(tree);
  applyGraph(await invoke('get_graph'));
  queue.release(play);
  if (window.mockTauri) window.mockTauri.app = { state, get ov() { return ov; } };   // dev pages only
  setBrain(await invoke('brain_online'));   // mem://brain is only emitted on change
}

start().catch((e) => console.error('Memory Core (compact): incomplete startup', e));
