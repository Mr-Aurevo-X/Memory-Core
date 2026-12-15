// Full mode (verification): the map on the left, the panel on the right (search, filters,
// read-only card, journal), the top bar (brain, hooks, catch-up, compact).
// The map opens on the overview (code tree · mascot · spine); a click on a
// vertebra dives into that project's galaxy, Esc or "← Overview" goes back up. Only one WebGL
// engine lives at a time: the other is destroyed and its context released (fresh canvas on every swap).
// Double-click on the map background: compact mode.
// All dynamic text goes through textContent; the markdown body is rendered by markdown.js
// (raw HTML escaped, no outgoing links) then filtered through an allowlist before entering the DOM.
import { createEngine } from './engine/engine.js';
import { createOverview } from './engine/overview.js';
import { overviewGraph, galaxyGraph, createReplayQueue } from './scene-data.js';
import { renderMarkdown, sanitizeHtml } from './markdown.js';
import { pauseWhenHidden } from './frugal.js';
import { createHealthPanel } from './health-panel.js';
import { createHud } from './hud.js';
import { FILTER_KEY, parseFilters } from './hud-layout.js';
import { rootsView, cleanPathInput, mascotChoice, mascotValueFor, EMPTY_HINT } from './settings-view.js';

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const listen = (name, cb) => T.event.listen(name, (e) => cb(e.payload));
const $ = (id) => document.getElementById(id);

const JOURNAL_MAX = 50;
const TOAST_MS = 6000;
const TYPES = ['project', 'feedback', 'user', 'reference', 'unknown'];
const TYPE_LABEL = { project: 'project', feedback: 'feedback', user: 'user', reference: 'reference', unknown: 'unknown' };
const KIND_LABEL = {
  recall: 'recall', write: 'write', create: 'create', delete: 'delete',
  claude_md_load: 'CLAUDE.md loaded', session_start: 'session opened', session_end: 'session closed',
};
const KIND_COLOR = { recall: 'cyan', write: 'orange', create: 'green', delete: 'grey', claude_md_load: 'cyan', session_start: 'violet', session_end: 'grey' };
const PULSE_KINDS = new Set(['recall', 'write', 'create', 'delete']);
const SWAP_FLY_MAX_MS = 1500;     // the flight to the vertebra lasts ~0.6 s; window paused: do not wait longer

// ------------------------------------------------------------------ small helpers
const norm = (p) => String(p ?? '').replace(/\\/g, '/').toLowerCase();
const baseName = (p) => String(p ?? '').split(/[\\/]/).pop();
const stem = (p) => baseName(p).replace(/\.md$/i, '');
const shortSession = (s) => (s ? String(s).slice(0, 8) : '—');
/** Satellite key: the first 8 characters (the brain only sends those, the hooks send the full id). */
const sessionKey = (s) => (s ? String(s).slice(0, 8) : null);
function fmtDate(v) {
  if (v == null || v === '') return '—';
  const d = new Date(v);
  return Number.isNaN(d.getTime()) ? String(v) : d.toLocaleString('en-US');
}
const fmtTime = (ms) => new Date(ms).toLocaleTimeString('en-US');

/** Creates an element; `on` = handlers (never an on* attribute). */
function el(tag, opts = {}, ...children) {
  const e = document.createElement(tag);
  if (opts.cls) e.className = opts.cls;
  if (opts.text != null) e.textContent = opts.text;
  if (opts.title) e.title = opts.title;
  if (opts.attrs) for (const [k, v] of Object.entries(opts.attrs)) e.setAttribute(k, v);
  if (opts.style) for (const [k, v] of Object.entries(opts.style)) e.style.setProperty(k, v);
  if (opts.on) for (const [k, v] of Object.entries(opts.on)) e.addEventListener(k, v);
  for (const c of children) if (c != null) e.append(c);
  return e;
}

// ------------------------------------------------------------------ state
const state = {
  graph: { nodes: [], edges: [], projects: [], claudeMd: [], sessions: [] },
  byId: new Map(),        // id -> NodeDto
  byNorm: new Map(),      // normalized path -> id
  ringByNorm: new Map(),  // normalized CLAUDE.md path -> ring id
  sessions: new Set(),
  hiddenTypes: new Set(),
  hiddenProjects: new Set(),
  query: '',
  hits: null,             // Set of ids, or null with no search
  selected: null,
  memory: null,           // MemoryDto shown
  journal: [],
  pending: [],            // pulses waiting for a node not yet in the graph
  pendingRings: [],       // CLAUDE.md files loaded before they are in the ring
  hooks: null,            // HooksInfoDto
  view: 'overview',       // 'overview' | 'galaxy'
  project: null,          // slug of the galaxy shown
  tree: { root: '', nodes: new Map() },   // code tree: id -> isDir (kept to recreate the overview)
};
let engine = null;        // project galaxy (createEngine)
let appSettings = null;   // SettingsDto (code folders, mascot), reloaded on mem://settings
let builtinMascots = [];
let mascot = null;        // MascotDto of the setting (null = nothing drawn)
let ov = null;            // overview (createOverview); never both at once
let palette = null;
let fpsMode = 'auto';     // last pauseWhenHidden state, applied to every new engine
let healthPanel = null;
let hud = null;           // Neural Core-style panels over the map
let lastPick;             // null: the last click hit nothing (double-click -> compact)
const queue = createReplayQueue();   // events received during an engine swap
let swapSeq = 0;
let swapInFlight = false;            // a dive is waiting for its flight to end (the only case cancelSwap cancels)

// ------------------------------------------------------------------ window
const currentWindow = () => T.window?.getCurrentWindow?.() ?? null;
async function winCall(method) {
  try { await currentWindow()?.[method]?.(); } catch (_) { /* best effort */ }
}
async function switchTo(mode) {
  try {
    await invoke('switch_mode', { mode });
  } catch (e) {
    toast(`Cannot switch mode: ${e?.message ?? e}`, true);
  }
}

// ------------------------------------------------------------------ toast and confirmation
let toastTimer = 0;
function toast(text, isError = false) {
  const t = $('toast');
  t.textContent = text;
  t.classList.toggle('is-error', isError);
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, TOAST_MS);
}

function confirmDialog(title, lines, okText) {
  return new Promise((resolve) => {
    const modal = $('modal');
    $('modalTitle').textContent = title;
    $('modalBody').replaceChildren(...lines.map(([label, value]) =>
      el('p', {}, el('span', { cls: 'mc-muted', text: label }), value != null ? el('code', { text: value }) : null)));
    $('modalOk').textContent = okText;
    modal.hidden = false;
    $('modalCancel').focus();   // default: change nothing
    const done = (ok) => {
      modal.hidden = true;
      $('modalOk').removeEventListener('click', onOk);
      $('modalCancel').removeEventListener('click', onCancel);
      document.removeEventListener('keydown', onKey);
      resolve(ok);
    };
    const onOk = () => done(true);
    const onCancel = () => done(false);
    const onKey = (e) => { if (e.key === 'Escape') done(false); };
    $('modalOk').addEventListener('click', onOk);
    $('modalCancel').addEventListener('click', onCancel);
    document.addEventListener('keydown', onKey);
  });
}

// ------------------------------------------------------------------ top bar
function setBrain(online) {
  hud?.setBrain(online);
  $('brainState').classList.toggle('is-off', !online);
  $('brainText').textContent = online ? 'brain online' : 'brain offline';
}

const HOOKS_BUTTON = { absent: 'Install hooks', installed: 'Remove hooks', stale: 'Repair hooks' };

async function refreshHooks() {
  try {
    state.hooks = await invoke('hooks_info');
    $('btnHooks').textContent = HOOKS_BUTTON[state.hooks.state] ?? 'Install hooks';
    $('btnHooks').title = state.hooks.state === 'stale'
      ? 'memcore-hook entries exist but point to a different path, are incomplete, or the relay cannot be found.'
      : '';
    $('btnHooks').disabled = false;
  } catch (e) {
    state.hooks = null;
    $('btnHooks').textContent = 'Hooks unavailable';
    $('btnHooks').disabled = true;
    $('btnHooks').title = String(e);
  }
}

let hooksBusy = false;
async function onHooks() {
  const info = state.hooks;
  if (!info || hooksBusy) return;
  hooksBusy = true;
  try { await hooksFlow(info); } finally { hooksBusy = false; }
}

/** Requested from the taskbar: same confirmation as the button. */
async function onAskHooks() {
  if (hooksBusy) return;
  await refreshHooks();
  if (state.hooks) await onHooks();
  else toast(`Hooks unavailable: ${$('btnHooks').title}`, true);
}

async function hooksFlow(info) {
  // absent -> install; stale -> repair (same command: rewrites the path); installed -> remove
  const action = info.state === 'installed' ? 'remove' : info.state === 'stale' ? 'repair' : 'install';
  const TEXT = {
    install: ['Install Memory Core hooks', 'Adds 3 memcore-hook entries; other hooks stay untouched.', 'Install', 'Hooks installed'],
    repair: ['Repair Memory Core hooks', 'Rewrites the path of the memcore-hook entries (and adds missing ones); other hooks stay untouched.', 'Repair', 'Hooks repaired'],
    remove: ['Remove Memory Core hooks', 'Removes only the memcore-hook entries; the rest of the file is left as is.', 'Remove', 'Hooks removed'],
  }[action];
  const ok = await confirmDialog(
    TEXT[0],
    [
      ['File modified: ', info.settings],
      ['Backup first saved to: ', info.backups],
      [TEXT[1], null],
    ],
    TEXT[2],
  );
  if (!ok) return;
  $('btnHooks').disabled = true;
  try {
    const backup = await invoke(action === 'remove' ? 'hooks_uninstall' : 'hooks_install');
    toast(backup ? `${TEXT[3]}. Backup: ${backup}` : `${TEXT[3]}: nothing to change, file untouched.`);
  } catch (e) {
    toast(`Failed: ${e}`, true);
  }
  await refreshHooks();
}

async function onBackfill() {
  const b = $('btnBackfill');
  b.disabled = true;
  b.textContent = 'Catching up…';
  try {
    const n = await invoke('run_backfill');
    toast(`Catch-up complete: ${n} event${n > 1 ? 's' : ''} added.`);
  } catch (e) {
    toast(`Catch-up failed: ${e}`, true);
  } finally {
    b.disabled = false;
    b.textContent = 'Re-run catch-up';
  }
}

// ------------------------------------------------------------------ graph -> engine
const nodeLabel = (n) => n.name || stem(n.id);
const isVisible = (n) => !state.hiddenTypes.has(n.mtype) && !state.hiddenProjects.has(n.project);

function applyGraph(g) {
  state.graph = g;
  state.byId = new Map(g.nodes.map((n) => [n.id, n]));
  state.byNorm = new Map(g.nodes.filter((n) => !n.ghost).map((n) => [norm(n.id), n.id]));
  state.ringByNorm = new Map(g.claudeMd.map((p) => [norm(p), p]));
  state.sessions = new Set(g.sessions.map(sessionKey).filter(Boolean));   // same keys as the events (8 characters)
  for (const slug of [...state.hiddenProjects]) if (!g.projects.some((p) => p.slug === slug)) state.hiddenProjects.delete(slug);
  if (state.view === 'galaxy' && !g.projects.some((p) => p.slug === state.project)) {
    toast(`Project ${state.project} has no memory left: back to the overview.`);
    if (state.selected && !state.byId.has(state.selected)) select(null);
    leaveGalaxy();
  } else {
    pushToEngine();                    // overview: setSpine on every graph (also cleans up satellites)
    if (engine) {
      engine.setRing(g.claudeMd.map((p) => ({ id: p, label: shortClaudeMd(p) })));
      pushSatellites();
    }
  }
  renderFilters();
  flushPending();
  if (state.query) runSearch();
  if (state.selected) refreshCardSoon();
}

function shortClaudeMd(p) {
  const parts = String(p).split(/[\\/]/).filter(Boolean);
  return parts.length > 1 ? `${parts[parts.length - 2]}\\${parts[parts.length - 1]}` : String(p);
}

/** Overview graph: the panel filters (hidden projects, types) apply to it too. */
// Sessions come from the live state (mem://event), not from the last graph: when returning from a galaxy,
// satellites opened or closed since that graph must be right.
const overviewData = () => ({
  ...overviewGraph(state.graph, { hidden: state.hiddenProjects, keep: (n) => !state.hiddenTypes.has(n.mtype) }),
  sessions: [...state.sessions],
});

/** Pushes the graph to the live engine: spine, or the galaxy of the single open project. */
function pushToEngine() {
  updateStats();
  if (ov) { ov.setSpine(overviewData()); return; }
  if (!engine) return;
  const p = state.graph.projects.find((x) => x.slug === state.project);
  const { nodes, edges } = galaxyGraph(state.graph, state.project, isVisible);
  engine.setGraph({
    nodes: nodes.map((n) => ({ id: n.id, group: n.project, label: nodeLabel(n), colorKey: n.colorKey, size: n.size, glow: n.glow, ghost: n.ghost ?? undefined })),
    edges,
    groups: p ? [{ id: p.slug, label: p.label, rank: 0 }] : [],
  });
  if (state.selected) engine.highlight(state.selected);
}

function updateStats() {
  const g = state.graph, s = state.sessions.size;
  const sessions = `${s} active session${s > 1 ? 's' : ''}`;
  if (state.view === 'galaxy') {
    const p = g.projects.find((x) => x.slug === state.project);
    const n = p?.count ?? 0;
    $('mapStats').textContent = `${p?.label ?? state.project} · ${n} ${n > 1 ? 'memories' : 'memory'} · ${sessions}`;
    return;
  }
  const mems = g.nodes.filter((n) => !n.ghost && !n.isIndex).length;
  hud?.setStats({ mems, projects: g.projects.length, sessions: s });
  $('mapStats').textContent = `${mems} ${mems > 1 ? 'memories' : 'memory'} · ${g.projects.length} project${g.projects.length > 1 ? 's' : ''} · ${sessions}`;
}

function pushSatellites() {
  engine?.setSatellites([...state.sessions].map((id) => ({ id })));
}

// ------------------------------------------------------------------ overview <-> galaxy
/** Loses the WebGL context of a canvas whose engine was just destroyed (Chrome limits their number). */
function loseContext(canvas) {
  for (const type of ['webgl2', 'webgl']) {
    const gl = canvas.getContext(type);   // returns the existing context (null if the other type was created)
    if (gl) { gl.getExtension('WEBGL_lose_context')?.loseContext(); return; }
  }
}

/** Canvas for a new engine: the page's own the first time, a fresh one afterwards. */
function takeCanvas() {
  let c = $('gl');
  if (c.dataset.used) {
    const fresh = document.createElement('canvas');
    fresh.id = 'gl';
    c.replaceWith(fresh);
    c = fresh;
  }
  c.dataset.used = '1';
  // Double-click on the background (nothing hit): compact mode. `lastPick` is null when the engine's
  // last click hit nothing; undefined while no click is resolved.
  c.addEventListener('pointerdown', () => { lastPick = undefined; });
  c.addEventListener('dblclick', () => { if (lastPick === null) switchTo('compact'); });
  return c;
}

/** Destroys the live engine and releases its context. */
function unmount() {
  const c = $('gl');
  if (ov) { ov.destroy(); ov = null; loseContext(c); }
  if (engine) { engine.destroy(); engine = null; loseContext(c); }
}

// Window hidden for SLEEP_MS (screen corner shown): no engine or WebGL context stays alive here, to keep
// the compact mode RAM budget. The same view is recreated when the window returns.
const SLEEP_MS = 10000;
let asleep = false, sleepTimer = 0;
function onWindowFps(mode) {
  fpsMode = mode; (ov ?? engine)?.setFps(mode);
  clearTimeout(sleepTimer);
  if (mode === 'paused') sleepTimer = setTimeout(goToSleep, SLEEP_MS);
  else if (asleep) wakeUp();
}
function goToSleep() {
  if (swapInFlight) { sleepTimer = setTimeout(goToSleep, SLEEP_MS); return; }
  asleep = true; unmount();
}
function wakeUp() {
  asleep = false;
  queue.hold();
  try {
    if (state.view === 'galaxy' && state.graph.projects.some((p) => p.slug === state.project)) mountGalaxy(state.project);
    else mountOverview();
  } catch (e) { toast(`Cannot recreate the view: ${e?.message ?? e}`, true); }
  finally { queue.release(playItem); }
}

function mountOverview() {
  unmount();
  state.view = 'overview'; state.project = null;
  if (asleep) return;                 // recreated when the window returns
  ov = createOverview(takeCanvas(), { palette, mascot });
  ov.onPick((id) => { lastPick = id; select(id); if (id) showTab('card'); });
  ov.onVertebra((slug) => { lastPick = slug; enterGalaxy(slug).catch(swapFailed); });
  ov.setFps(fpsMode);
  ov.setTree(treeDto());
  pushToEngine();
  updateViewUi();
  flushPending();
}

function mountGalaxy(slug) {
  unmount();
  state.view = 'galaxy'; state.project = slug;
  if (asleep) return;
  engine = createEngine(takeCanvas(), { palette, mascot });
  engine.onPick((id) => { lastPick = id; selectAndFly(id); });
  engine.setHoverLabels(true);
  engine.setLabels($('labelsAll').checked ? 'all' : 'event');
  engine.setFps(fpsMode);
  pushToEngine();
  engine.setRing(state.graph.claudeMd.map((p) => ({ id: p, label: shortClaudeMd(p) })));
  pushSatellites();
  engine.frameGroup(slug);           // the project's constellation is not centered: frame it
  updateViewUi();
  flushPending();
}

function updateViewUi() {
  const galaxy = state.view === 'galaxy';
  $('btnOverview').hidden = !galaxy;
  $('labelsAllWrap').hidden = !galaxy;
  $('mapHint').hidden = galaxy;
  $('btnEmptyAdd').hidden = !rootsView(appSettings).empty;
  $('mapSection').setAttribute('aria-label', galaxy
    ? `Galaxy of project ${projectLabel(state.project)} (Esc: overview; double-click the background: compact mode)`
    : "Overview: code tree, Claude, memory spine (double-click the background: compact mode)");
  updateStats();
}

const delay = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * Dives into a project's galaxy: flight to its vertebra (overview), then engine swap.
 * Events received in the meantime are held then replayed in the new engine. `after` runs
 * once the galaxy is ready (flight to a memory, for example).
 */
async function enterGalaxy(slug, after) {
  if (!state.graph.projects.some((p) => p.slug === slug)) return;
  if (engine && state.project === slug) { after?.(); return; }
  const seq = ++swapSeq;
  swapInFlight = true;
  queue.hold();
  let mounted = false;
  try {
    if (state.hiddenProjects.has(slug)) { state.hiddenProjects.delete(slug); onFiltersChanged(); }
    if (ov) {
      const arrived = await Promise.race([ov.flyToVertebra(slug), delay(SWAP_FLY_MAX_MS)]);
      if (seq !== swapSeq) return;                 // another swap (or Esc) took over
      if (arrived === false) return;               // flight interrupted by a gesture: stay
    }
    if (!state.graph.projects.some((p) => p.slug === slug)) return;   // gone during the flight
    mountGalaxy(slug);
    mounted = true;
  } catch (e) {
    if (seq === swapSeq) {
      toast(`Cannot open the galaxy of project ${slug}: ${e?.message ?? e}`, true);
      try { mountOverview(); } catch (e2) { toast(`Cannot recreate the overview: ${e2?.message ?? e2}`, true); }
    }
  } finally {
    // the most recent swap (or cancelSwap) releases the queue; a superseded swap touches nothing
    if (seq === swapSeq) { swapInFlight = false; queue.release(playItem); }
  }
  if (mounted) after?.();
}
const swapFailed = (e) => toast(`Cannot change view: ${e?.message ?? e}`, true);

/** Back to the overview (button, Esc, project gone). */
function leaveGalaxy() {
  swapSeq++;
  swapInFlight = false;
  queue.hold();
  try { mountOverview(); } catch (e) { toast(`Cannot recreate the overview: ${e?.message ?? e}`, true); }
  finally { queue.release(playItem); }
}

/** Cancels a dive in flight (Esc, Recenter); held events go to the overview. */
function cancelSwap() {
  if (!swapInFlight) return;            // nothing in flight: the queue (at startup, for example) stays with whoever holds it
  swapSeq++;
  swapInFlight = false;
  queue.release(playItem);
}

/** Opens (or frames) a project's galaxy. */
function openProject(slug) {
  if (engine && state.project === slug) engine.frameGroup(slug);
  else enterGalaxy(slug).catch(swapFailed);
}

// ------------------------------------------------------------------ code tree
let scanTimer = 0, scanBusy = false, scanLast = 0;
/** Re-runs the code scan (lines, size, languages): 3 s after the last change, at most once a minute. */
function scheduleCodeScan() {
  clearTimeout(scanTimer);
  const wait = Math.max(3000, 60000 - (Date.now() - scanLast));
  scanTimer = setTimeout(async () => {
    if (scanBusy || !state.tree.nodes.size) return;
    scanBusy = true;
    hud?.setScan(null);
    try { const s = await invoke('get_code_scan'); if (s) hud?.setScan(s); } catch (_) { /* stays "in progress" until the next one */ }
    scanBusy = false;
    scanLast = Date.now();
  }, scanLast ? wait : 500);
}
function setTreeState(t) {
  state.tree = { root: String(t?.root ?? ''), nodes: new Map((t?.nodes ?? []).map((n) => [n.id, !!n.isDir])) };
  hud?.setTree(state.tree.root, state.tree.nodes);
  scheduleCodeScan();
}
function treeDto() {
  return { root: state.tree.root, nodes: [...state.tree.nodes].map(([id, isDir]) => ({ id, isDir })) };
}
let treeEventSeen = false;   // a mem://tree already received is newer than a get_tree still in flight
function onTree(t) { treeEventSeen = true; setTreeState(t); ov?.setTree(treeDto()); }
function onTreeDiff(d) {
  const nodes = state.tree.nodes;
  for (const id of d?.removed ?? []) {
    nodes.delete(id);
    const prefix = id + '/';
    for (const k of [...nodes.keys()]) if (k.startsWith(prefix)) nodes.delete(k);
  }
  for (const n of d?.added ?? []) if (n && typeof n.id === 'string') nodes.set(n.id, !!n.isDir);
  ov?.applyTreeDiff(d);
  hud?.setTree(state.tree.root, nodes);
  scheduleCodeScan();
}

// ------------------------------------------------------------------ filters
function chip(label, active, color, onToggle, title) {
  return el('button', {
    cls: 'mc-chip' + (active ? ' is-on' : ''), text: label, title,
    attrs: { type: 'button', 'aria-pressed': String(active) },
    style: color ? { '--chip': `var(--${color})` } : undefined,
    on: { click: onToggle },
  });
}

function renderFilters() {
  const count = (t) => state.graph.nodes.filter((n) => n.mtype === t).length;
  $('typeFilters').replaceChildren(...TYPES.map((t) => chip(
    `${TYPE_LABEL[t]} ${count(t)}`, !state.hiddenTypes.has(t), t === 'unknown' ? 'grey' : colorKeyOfType(t),
    () => { toggle(state.hiddenTypes, t); onFiltersChanged(); }, `Show or hide the "${TYPE_LABEL[t]}" type`)));
  $('projectFilters').replaceChildren(...state.graph.projects.map(projectChip));
  renderSettings();
}
/** Project chip: click on the name = frame the constellation (shows it again if hidden); the eye = hide/show. */
function projectChip(p) {
  const on = !state.hiddenProjects.has(p.slug);
  return el('span', { cls: 'mc-chip mc-pchip' + (on ? ' is-on' : '') },
    el('button', {
      cls: 'mc-pchip-name', text: `${p.label} ${p.count}`, title: `Open the galaxy of project ${p.slug}`,
      attrs: { type: 'button' },
      on: { click: () => {
        if (state.hiddenProjects.has(p.slug)) { state.hiddenProjects.delete(p.slug); onFiltersChanged(); }
        openProject(p.slug);
      } },
    }),
    el('button', {
      cls: 'mc-pchip-eye', text: on ? '◉' : '○', title: on ? 'Hide this project' : 'Show this project',
      attrs: { type: 'button', 'aria-pressed': String(on), 'aria-label': `${on ? 'Hide' : 'Show'} project ${p.label}` },
      on: { click: () => { toggle(state.hiddenProjects, p.slug); onFiltersChanged(); } },
    }));
}
function colorKeyOfType(t) { return { project: 'cyan', feedback: 'orange', user: 'green', reference: 'violet' }[t] ?? 'grey'; }
function toggle(set, v) { if (set.has(v)) set.delete(v); else set.add(v); }
function onFiltersChanged() { saveFilters(); renderFilters(); pushToEngine(); renderResults(); }

// ------------------------------------------------------------------ side panel (open / closed)
const SIDE_KEY = 'memcore.side.v1';
function setSide(open, persist = true) {
  document.querySelector('.mc-shell').classList.toggle('is-side-closed', !open);
  $('sidePanel').inert = !open;
  const b = $('btnSide');
  b.textContent = open ? '›' : '‹';
  b.title = open ? 'Close the side panel (P key)' : 'Open the side panel (P key)';
  b.setAttribute('aria-expanded', String(open));
  if (persist) try { localStorage.setItem(SIDE_KEY, open ? 'open' : 'closed'); } catch (_) { /* never mind */ }
}
const sideOpen = () => !document.querySelector('.mc-shell').classList.contains('is-side-closed');

// ------------------------------------------------------------------ settings (panels, memories shown)
function loadFilters() {
  let f = { types: [], projects: [] };
  try { f = parseFilters(localStorage.getItem(FILTER_KEY) ?? 'null'); } catch (_) { /* storage unavailable */ }
  state.hiddenTypes = new Set(f.types.filter((t) => TYPES.includes(t)));
  state.hiddenProjects = new Set(f.projects);
}
function saveFilters() {
  try {
    localStorage.setItem(FILTER_KEY, JSON.stringify({ types: [...state.hiddenTypes], projects: [...state.hiddenProjects] }));
  } catch (_) { /* never mind */ }
}
function checkRow(label, checked, onChange, color) {
  const box = el('input', { attrs: { type: 'checkbox' } });
  box.checked = checked;
  box.addEventListener('change', () => onChange(box.checked));
  const row = el('label', { cls: 'mc-set-row' }, box, el('span', { text: label }));
  if (color) row.style.setProperty('--chip', `var(--${color})`);
  return row;
}
function renderSettings() {
  if (!$('setPanels')) return;
  $('setPanels').replaceChildren(...(hud?.panels() ?? []).map((p) => checkRow(p.label, p.visible, (v) => hud.setVisible(p.id, v))));
  const count = (t) => state.graph.nodes.filter((n) => n.mtype === t).length;
  $('setTypes').replaceChildren(...TYPES.map((t) => checkRow(`${TYPE_LABEL[t]} (${count(t)})`, !state.hiddenTypes.has(t), (v) => {
    if (v) state.hiddenTypes.delete(t); else state.hiddenTypes.add(t);
    onFiltersChanged();
  }, t === 'unknown' ? 'grey' : colorKeyOfType(t))));
  $('setProjects').replaceChildren(...state.graph.projects.map((p) => checkRow(`${p.label} (${p.count})`, !state.hiddenProjects.has(p.slug), (v) => {
    if (v) state.hiddenProjects.delete(p.slug); else state.hiddenProjects.add(p.slug);
    onFiltersChanged();
  })));
}

// ------------------------------------------------------------------ settings: code folders and mascot
const MAP_HINT = $('mapHintText').textContent;
function renderCodeFolders() {
  const { roots, empty } = rootsView(appSettings);
  hud?.setRoots(roots.length);
  const list = $('setRoots');
  if (!list) return;
  list.replaceChildren(...(empty ? [el('li', { cls: 'mc-root-none', text: 'No code folder yet.' })]
    : roots.map((r) => el('li', {}, el('span', { text: r }),
      el('button', { cls: 'mc-btn', text: 'Remove', attrs: { type: 'button', 'aria-label': `Remove ${r}` }, on: { click: () => saveRoots(roots.filter((x) => x !== r)) } })))));
  $('mapHintText').textContent = empty ? EMPTY_HINT : MAP_HINT;
  $('btnEmptyAdd').hidden = !empty;
}
function showRootNotes(notices, error) {
  $('rootNotes').replaceChildren(...(error ? [el('div', { cls: 'mc-set-error', text: error })] : []),
    ...(notices ?? []).map((n) => el('div', { text: n })));
}
async function saveRoots(roots) {
  try {
    const r = await invoke('set_code_roots', { roots });
    appSettings = { ...appSettings, codeRoots: r.roots };
    showRootNotes(r.notices);
  } catch (e) { showRootNotes([], String(e?.message ?? e)); return false; }
  renderCodeFolders();
  return true;
}
async function addRoot() {
  const path = cleanPathInput($('rootInput').value);
  if (!path) return;
  const before = rootsView(appSettings).roots;
  if (await saveRoots([...before, path])) $('rootInput').value = '';
}
function renderMascotChoice() {
  const sel = $('mascotSelect');
  const c = mascotChoice(appSettings?.mascot ?? null, builtinMascots);
  sel.replaceChildren(el('option', { text: 'None', attrs: { value: 'none' } }),
    ...builtinMascots.map((n) => el('option', { text: n, attrs: { value: `builtin:${n}` } })),
    el('option', { text: 'Custom file…', attrs: { value: 'custom' } }));
  // a half-filled "Custom file..." choice (no path applied yet) stays on screen
  const pending = sel.dataset.pending === '1' && c.select === 'none';
  sel.value = pending ? 'custom' : c.select;
  $('mascotForm').hidden = !pending && c.select !== 'custom';
  if (c.path) $('mascotPath').value = c.path;
}
async function applyMascot(select) {
  const value = mascotValueFor(select, $('mascotPath').value);
  $('mascotSelect').dataset.pending = select === 'custom' ? '1' : '0';   // survives a mem://settings reload
  $('mascotForm').hidden = select !== 'custom';
  if (value === undefined) { $('mascotPath').focus(); return; }   // custom chosen, no path yet
  const err = $('mascotError');
  try {
    await invoke('set_mascot', { value });
    appSettings = { ...appSettings, mascot: value };
    err.hidden = true;
  } catch (e) {
    err.textContent = String(e?.message ?? e); err.hidden = false;
    renderMascotChoice();   // the stored mascot stays selected
  }
}
async function loadAppSettings() {
  const prev = appSettings;
  appSettings = await invoke('get_settings').catch(() => appSettings);
  // stale messages go when the setting they talk about changed (our own saves already updated `prev`)
  if (prev?.mascot !== appSettings?.mascot) $('mascotError').hidden = true;
  if (JSON.stringify(prev?.codeRoots) !== JSON.stringify(appSettings?.codeRoots)) showRootNotes([]);
  renderCodeFolders();
  renderMascotChoice();
}

// ------------------------------------------------------------------ search
let searchTimer = 0, searchSeq = 0;
function onSearchInput() {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => { state.query = $('search').value.trim(); runSearch(); }, 150);
}
async function runSearch() {
  const seq = ++searchSeq;
  if (!state.query) { state.hits = null; renderResults(); return; }
  try {
    const ids = await invoke('search', { query: state.query });
    if (seq !== searchSeq) return;
    state.hits = new Set(ids.map(norm));
  } catch (e) {
    if (seq !== searchSeq) return;
    state.hits = new Set();
    toast(`Search failed: ${e}`, true);
  }
  renderResults();
}
function renderResults() {
  const box = $('results');
  if (!state.hits) { box.hidden = true; box.replaceChildren(); return; }
  const found = state.graph.nodes.filter((n) => !n.ghost && state.hits.has(norm(n.id)));
  const shown = found.filter(isVisible);
  const hidden = found.length - shown.length;
  const head = el('div', { cls: 'mc-results-head',
    text: `${shown.length} result${shown.length > 1 ? 's' : ''}` + (hidden ? ` (${hidden} hidden by filters)` : '') });
  box.replaceChildren(head, ...shown.map((n) => nodeButton(n.id, 'mc-result')));
  box.hidden = false;
}

// ------------------------------------------------------------------ selection and card
/**
 * Choosing a memory from the panel: the camera leaves right away, the card follows (async loading).
 * Outside its project's galaxy (overview or another project), dive in first.
 */
function selectAndFly(id) {
  const p = select(id);
  if (!id) return p;
  showTab('card');
  const slug = state.byId.get(id)?.project;
  if (engine && state.project === slug) engine.flyTo(id);
  else if (slug) enterGalaxy(slug, () => { if (state.selected === id) { engine?.highlight(id); engine?.flyTo(id); } }).catch(swapFailed);
  return p;
}

// ------------------------------------------------------------------ tabs (Card, Journal, Health)
const TABS = { card: 'paneCard', journal: 'paneJournal', health: 'paneHealth', settings: 'paneSettings' };
function showTab(name) {
  for (const [t, pane] of Object.entries(TABS)) {
    const on = t === name;
    $(pane).hidden = !on;
    const btn = document.querySelector(`.mc-tab[data-tab="${t}"]`);
    btn.classList.toggle('is-on', on);
    btn.setAttribute('aria-selected', String(on));
  }
  if (name === 'health' && healthPanel) invoke('get_health').then((h) => healthPanel.update(h)).catch(() => {});   // spec §5.3: recompute on open
}
function setHealthBadge(n) { const b = $('healthBadge'); b.textContent = String(n); b.hidden = n === 0; }

function nodeButton(id, cls = 'mc-link', onClick = () => selectAndFly(id)) {
  const n = state.byId.get(id);
  const label = n ? nodeLabel(n) : stem(id);
  const extra = n?.ghost === 'missing' ? ' (not found)' : n?.ghost === 'ambiguous' ? ' (ambiguous)' : '';
  const project = n ? projectLabel(n.project) : '';
  return el('button', {
    cls, attrs: { type: 'button' }, title: id,
    style: { '--dot': `var(--${n?.colorKey ?? 'grey'})` },
    on: { click: onClick },
  }, el('i', { attrs: { 'aria-hidden': 'true' } }), el('span', { text: label + extra }), project ? el('small', { text: project }) : null);
}
const projectLabel = (slug) => state.graph.projects.find((p) => p.slug === slug)?.label ?? slug;

let cardSeq = 0;
async function select(id) {
  state.selected = id || null;
  engine?.highlight(state.selected);
  const seq = ++cardSeq;
  if (!id) { state.memory = null; renderEmptyCard(); return; }
  const node = state.byId.get(id);
  if (node?.ghost) { state.memory = null; renderGhostCard(node); return; }
  try {
    const m = await invoke('get_memory', { path: id });
    if (seq !== cardSeq) return;
    state.memory = m;
    renderMemoryCard(m);
  } catch (e) {
    if (seq !== cardSeq) return;
    state.memory = null;
    $('card').replaceChildren(el('p', { cls: 'mc-empty', text: `Memory unreadable: ${e}` }));
  }
}
let cardTimer = 0;
function refreshCardSoon() { clearTimeout(cardTimer); cardTimer = setTimeout(() => select(state.selected), 200); }

function renderEmptyCard() {
  $('card').replaceChildren(el('p', { cls: 'mc-empty', text: 'Click a star on the map, a result or a journal line to show the memory card.' }));
}

function cardHeader(n, subtitle) {
  return el('header', { cls: 'mc-card-head', style: { '--dot': `var(--${n.colorKey})` } },
    el('h2', {}, el('i', { attrs: { 'aria-hidden': 'true' } }), el('span', { text: nodeLabel(n) })),
    el('p', { cls: 'mc-muted', text: subtitle }));
}

function fields(rows) {
  const dl = el('dl', { cls: 'mc-fields' });
  for (const [k, v] of rows) dl.append(el('dt', { text: k }), el('dd', { text: v == null || v === '' ? '—' : String(v) }));
  return dl;
}

function section(title, ...content) {
  return el('section', { cls: 'mc-sec' }, el('h3', { text: title }), ...content);
}

function linkList(ids) {
  if (!ids.length) return el('p', { cls: 'mc-muted', text: 'none' });
  return el('div', { cls: 'mc-links' }, ...ids.map((id) => nodeButton(id)));
}

function renderMemoryCard(m) {
  const n = m.node;
  const body = el('div', { cls: 'mc-md' });
  body.append(sanitizeHtml(renderMarkdown(m.body)));
  body.addEventListener('click', (e) => {
    const a = e.target.closest('a.mc-wikilink');
    if (!a) return;
    e.preventDefault();
    const id = resolveWikilink(a.dataset.target, m);
    if (id) selectAndFly(id); else toast(`Link "${a.dataset.target}": no matching memory.`, true);
  });
  const sessions = m.sessions.length
    ? el('div', { cls: 'mc-sessions' }, ...m.sessions.map((s) => el('code', { text: shortSession(s), title: s })))
    : el('p', { cls: 'mc-muted', text: 'none' });

  $('card').replaceChildren(
    cardHeader(n, `${TYPE_LABEL[n.mtype] ?? n.mtype} · ${projectLabel(n.project)}${n.isIndex ? ' · index' : ''}`),
    n.description ? el('p', { cls: 'mc-desc', text: n.description }) : null,
    section('Frontmatter', fields([
      ['name', n.name], ['description', n.description], ['type', n.mtype],
      ['modified', m.modified], ['originSessionId', m.originSession],
    ])),
    section('Usage', fields([
      ['Recalls', m.recalls], ['Writes', m.writes],
      ['Last recall', fmtDate(m.lastRecall)], ['Last write', fmtDate(m.lastWrite)],
      ['Last activity', fmtDate(n.lastActivity)], ['Modified (frontmatter)', fmtDate(m.modified)],
    ])),
    section(`Sessions (${m.sessions.length})`, sessions),
    section(`Outgoing links (${m.linksOut.length})`, linkList(m.linksOut)),
    section(`Incoming links (${m.linksIn.length})`, linkList(m.linksIn)),
    section('Content', body),
    el('div', { cls: 'mc-card-actions' },
      el('code', { cls: 'mc-path', text: n.id, title: n.id }),
      el('button', { cls: 'mc-btn is-accent', text: 'Open in editor', attrs: { type: 'button' }, on: { click: () => openInEditor(n.id) } })),
  );
}

function renderGhostCard(n) {
  const linksIn = state.graph.edges.filter((e) => e.to === n.id).map((e) => e.from);
  const ambiguous = n.ghost === 'ambiguous';
  $('card').replaceChildren(
    cardHeader(n, `${ambiguous ? 'ambiguous link' : 'link not found'} · ${projectLabel(n.project)}`),
    el('p', { cls: 'mc-desc', text: ambiguous
      ? `Several memories are named "${n.name}": the link [[${n.name}]] does not point to any one of them.`
      : `No memory is named "${n.name}".` }),
    ambiguous ? section(`Candidates (${n.candidates?.length ?? 0})`, linkList(n.candidates ?? [])) : null,
    section(`Incoming links (${linksIn.length})`, linkList(linksIn)),
  );
}

/** [[x]] -> the node resolved by the link engine (outgoing links), otherwise a memory with the same name. */
function resolveWikilink(target, m) {
  const t = String(target).trim().toLowerCase();
  const matches = (n) => n && (nodeLabel(n).trim().toLowerCase() === t || (!n.ghost && stem(n.id).toLowerCase() === t));
  const out = m.linksOut.map((id) => state.byId.get(id)).find(matches);
  if (out) return out.id;
  const same = state.graph.nodes.filter((n) => !n.ghost && !n.isIndex && matches(n));
  return (same.find((n) => n.project === m.node.project) ?? same[0])?.id ?? null;
}

async function openInEditor(path) {
  try { await invoke('open_in_editor', { path }); } catch (e) { toast(String(e), true); }
}

// ------------------------------------------------------------------ live events
/** `mem://event`: state (sessions, journal) right away; the scene may wait for the end of a swap. */
function onEvent(e) {
  const id = e.path ? state.byNorm.get(norm(e.path)) ?? null : null;
  const sk = sessionKey(e.session);
  let satChanged = false;
  if (sk && e.kind !== 'session_end' && !state.sessions.has(sk)) { state.sessions.add(sk); satChanged = true; }
  else if (e.kind === 'session_end' && sk && state.sessions.delete(sk)) satChanged = true;
  toScene({ type: 'mem', e, id, satChanged });
  addJournal(e, id);
  hud?.memory(e);
  if (satChanged) updateStats();
  if (id && id === state.selected) refreshCardSoon();
}

/** `mem://code`: only lights up the overview's tree (brain offline: none arrive). */
function onCode(c) { hud?.code(c); toScene({ type: 'code', c }); }

function toScene(item) { if (!queue.offer(item)) playItem(item); }

function playItem(item) {
  if (item.type === 'code') { ov?.codeActivity(item.c); return; }
  if (ov) overviewEvent(item);
  else if (engine) galaxyEvent(item);
}

function overviewEvent({ e, id }) {
  const n = id ? state.byId.get(id) : null;
  // memory hidden by the filters: no rib or pulse, only the mascot reacts
  const ev = n && !isVisible(n) ? { ...e, path: null } : e;
  if (!ov.memoryEvent(ev) && e.kind === 'claude_md_load' && e.path) state.pendingRings.push({ path: norm(e.path), at: Date.now() });
}

function galaxyEvent({ e, id, satChanged }) {
  const sk = sessionKey(e.session);
  if (satChanged) pushSatellites();
  if (PULSE_KINDS.has(e.kind)) {
    const sat = sk && state.sessions.has(sk) ? sk : undefined;
    if (!id || !engine.pulse(id, e.kind, sat)) {
      if (e.path && (e.kind === 'create' || e.kind === 'write')) state.pending.push({ path: norm(e.path), kind: e.kind, sat, at: Date.now() });
    }
  } else if (e.kind === 'claude_md_load' && e.path) {
    const ring = state.ringByNorm.get(norm(e.path));
    if (ring) engine.lightRing(ring);
    else state.pendingRings.push({ path: norm(e.path), at: Date.now() });   // joins the ring with the next graph
  }
}

/**
 * A just-created memory (or a never-seen CLAUDE.md) arrives with the next graph: replay its
 * pulse (or glow). The overview places a provisional rib itself: only glows are replayed there.
 */
function flushPending() {
  const now = Date.now();
  if (engine) {
    state.pending = state.pending.filter((p) => {
      if (now - p.at > 10000) return false;
      const id = state.byNorm.get(p.path);
      if (!id) return true;
      engine.pulse(id, p.kind, p.sat);
      return false;
    });
  }
  if (!engine && !ov) return;
  state.pendingRings = state.pendingRings.filter((r) => {
    if (now - r.at > 10000) return false;
    const ring = state.ringByNorm.get(r.path);
    if (!ring) return true;
    if (engine) engine.lightRing(ring); else ov.memoryEvent({ kind: 'claude_md_load', path: ring });
    return false;
  });
}

function addJournal(e, id) {
  state.journal.unshift({ e, id });
  if (state.journal.length > JOURNAL_MAX) state.journal.length = JOURNAL_MAX;
  renderJournal();
}

function renderJournal() {
  const items = state.journal.map(({ e, id }) => {
    const n = id ? state.byId.get(id) : null;
    const what = n ? nodeLabel(n) : e.path ? baseName(e.path) : '';
    const li = el('li', { cls: id ? 'is-link' : '', title: e.path ?? '', style: { '--dot': `var(--${KIND_COLOR[e.kind] ?? 'grey'})` } },
      el('time', { text: fmtTime(e.ts_ms) }),
      el('b', { text: KIND_LABEL[e.kind] ?? e.kind }),
      el('span', { text: what }),
      e.session ? el('small', { text: shortSession(e.session), title: e.session }) : null);
    if (id) li.addEventListener('click', () => selectAndFly(id));
    return li;
  });
  if (!items.length) items.push(el('li', { cls: 'mc-muted', text: 'Waiting for the first event…' }));
  $('journal').replaceChildren(...items);
}

/** "Recenter": no more selection, default framing of the displayed view. */
function recenterView() {
  cancelSwap();
  select(null);
  if (engine) engine.recenter(); else ov?.recenter();
}

/** Esc: first the selection (and framing), only then go back up to the overview. */
function onEscape() {
  if (state.view === 'galaxy' && !state.selected) leaveGalaxy();
  else recenterView();
}

// ------------------------------------------------------------------ startup
async function start() {
  const css = getComputedStyle(document.documentElement);
  palette = {};
  for (const k of ['cyan', 'orange', 'green', 'violet', 'grey']) palette[k] = css.getPropertyValue('--' + k).trim();
  queue.hold();   // nothing is played before the first engine
  // pauseWhenHidden sees a single "engine": the one alive at the time of the change
  await pauseWhenHidden({ setFps: onWindowFps });

  $('winMin').addEventListener('click', () => winCall('minimize'));
  $('winMax').addEventListener('click', () => winCall('toggleMaximize'));
  $('winClose').addEventListener('click', () => winCall('close'));
  $('btnHooks').addEventListener('click', onHooks);
  $('btnBackfill').addEventListener('click', onBackfill);
  $('btnCompact').addEventListener('click', () => switchTo('compact'));
  $('search').addEventListener('input', onSearchInput);
  $('labelsAll').addEventListener('change', (e) => engine?.setLabels(e.target.checked ? 'all' : 'event'));
  $('btnRecenter').addEventListener('click', recenterView);
  $('btnOverview').addEventListener('click', leaveGalaxy);
  document.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape' || !$('modal').hidden) return;                 // the confirmation keeps its Esc
    if (e.target instanceof HTMLElement && e.target.matches('input, textarea')) return;   // Esc clears the search
    onEscape();
  });
  for (const b of document.querySelectorAll('.mc-tab')) b.addEventListener('click', () => showTab(b.dataset.tab));
  loadFilters();
  let side0 = 'open';
  try { side0 = localStorage.getItem(SIDE_KEY) ?? 'open'; } catch (_) { /* storage unavailable */ }
  setSide(side0 !== 'closed', false);
  $('btnSide').addEventListener('click', () => setSide(!sideOpen()));
  document.addEventListener('keydown', (e) => {
    if ((e.key !== 'p' && e.key !== 'P') || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.target instanceof HTMLElement && e.target.matches('input, textarea, [contenteditable]')) return;
    setSide(!sideOpen());
  });
  hud = createHud($('mapSection'), { onChange: renderSettings });
  $('rootForm').addEventListener('submit', (e) => { e.preventDefault(); addRoot(); });
  $('mascotSelect').addEventListener('change', () => applyMascot($('mascotSelect').value));
  $('mascotForm').addEventListener('submit', (e) => { e.preventDefault(); applyMascot('custom'); });
  $('btnEmptyAdd').addEventListener('click', () => { showTab('settings'); if (!sideOpen()) setSide(true); $('rootInput').focus(); });
  $('btnHudReset').addEventListener('click', () => hud.reset());
  $('btnShowAll').addEventListener('click', () => { state.hiddenTypes.clear(); state.hiddenProjects.clear(); onFiltersChanged(); });
  healthPanel = createHealthPanel($('health'), { onOpen: selectAndFly, toast, setBadge: setHealthBadge });
  renderEmptyCard();
  renderJournal();

  await listen('mem://settings', async () => {
    await loadAppSettings();
    mascot = await invoke('get_mascot').catch(() => null);
    ov?.setMascot(mascot); engine?.setMascot(mascot);
  });
  await listen('mem://graph', applyGraph);
  await listen('mem://health', (h) => healthPanel.update(h));
  await listen('mem://event', onEvent);
  await listen('mem://code', onCode);
  await listen('mem://scan', (e) => { if (e?.payload) hud?.setScan(e.payload); });
  await listen('mem://tree', onTree);
  await listen('mem://tree-diff', onTreeDiff);
  await listen('mem://brain', setBrain);
  await listen('mem://ask-hooks', onAskHooks);
  const tree0 = await invoke('get_tree').catch(() => null);
  if (!treeEventSeen) setTreeState(tree0);   // empty until the first scan: mem://tree will follow
  applyGraph(await invoke('get_graph'));
  builtinMascots = await invoke('list_mascots').catch(() => []);
  await loadAppSettings();
  mascot = await invoke('get_mascot').catch(() => null);   // an unreadable mascot: nothing drawn
  mountOverview();
  queue.release(playItem);
  if (window.mockTauri) window.mockTauri.app = { state, get ov() { return ov; }, get engine() { return engine; }, openProject, selectAndFly, showTab };   // dev pages only
  invoke('get_health').then((h) => healthPanel.update(h)).catch((e) => toast(`Health unavailable: ${e}`, true));
  setBrain(await invoke('brain_online'));   // mem://brain is only emitted on change
  await refreshHooks();
}

start().catch((e) => toast(`Incomplete startup: ${e?.message ?? e}`, true));
