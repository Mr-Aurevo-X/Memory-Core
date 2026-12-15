// Neural Core-style panels over the full-mode map: header, live action feed,
// telemetry, code and memory, heat map. Each one moves (title bar), folds (▾) and
// hides (✕); a hidden panel comes back via its "+" chip at the bottom of the map or from the Settings tab.
// The layout is kept in localStorage. All text goes through textContent.
import {
  HUD_PANELS, HUD_KEY, mergeLayout, defaultLayout, clampPos, clampSize, parseJson, leftOf, anchorAt, stackAuto,
  codeLine, memoryLine, createRate, topHot, scanPendingLabel,
} from './hud-layout.js';

const FEED_MAX = 80;
const COLOR = { cyan: '#00e5ff', orange: '#ff8a1f', green: '#39ff88', violet: '#b84dff', white: '#e6e6ff', grey: '#7d8b99', yellow: '#ffd24d' };

function h(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}
const fmt = (n) => Number(n).toLocaleString('en-US');
/** 96412 -> "96.4 k"; below 10,000, the whole number. */
const fmtCount = (n) => (n >= 1e6 ? `${(n / 1e6).toLocaleString('en-US', { maximumFractionDigits: 1 })} M` : n >= 1e4 ? `${(n / 1e3).toLocaleString('en-US', { maximumFractionDigits: 1 })} k` : fmt(n));
function fmtBytes(b) {
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i += 1; }
  return `${b.toLocaleString('en-US', { maximumFractionDigits: i ? 1 : 0 })} ${u[i]}`;
}
const clock = () => new Date().toLocaleTimeString('en-US');

/**
 * @param {HTMLElement} map   the map section (position: relative)
 * @param {{ storage?: Storage, onChange?: () => void }} opts
 */
export function createHud(map, { storage = window.localStorage, onChange = () => {} } = {}) {
  const root = h('div', 'hud');
  const tray = h('div', 'hud-tray');
  map.append(root, tray);
  const mapSize = () => ({ w: map.clientWidth || 800, h: map.clientHeight || 600 });
  let layout = mergeLayout(parseJson(storage?.getItem(HUD_KEY) ?? 'null'), mapSize().w);
  const save = () => { try { storage?.setItem(HUD_KEY, JSON.stringify(layout)); } catch (_) { /* quota: never mind */ } };

  // ---------------------------------------------------------------- panel skeleton
  const panels = {};
  const bodies = {};
  for (const def of HUD_PANELS) {
    const p = h('section', 'hud-panel');
    p.dataset.id = def.id;
    if (def.fit) { p.style.minWidth = def.w + 'px'; p.style.width = 'max-content'; } else p.style.width = def.w + 'px';
    p.setAttribute('aria-label', def.label);
    const bar = h('div', 'hud-ttl');
    const title = h('span', 'hud-name');
    const extra = h('span', 'hud-extra');
    const fold = h('button', 'hud-bt', '▾');
    fold.type = 'button'; fold.title = 'Fold or unfold';
    const close = h('button', 'hud-bt', '✕');
    close.type = 'button'; close.title = 'Hide (use Settings to show it again)';
    bar.append(title, h('span', 'hud-sp'), extra, fold, close);
    const body = h('div', 'hud-bd');
    const grip = h('div', 'hud-grip');
    grip.title = 'Drag to resize (double-click: default size)';
    p.append(bar, body, grip);
    root.append(p);
    panels[def.id] = { el: p, title, extra, fold, def };
    bodies[def.id] = body;
    fold.addEventListener('click', () => setFolded(def.id, !layout[def.id].folded));
    close.addEventListener('click', () => setHidden(def.id, true));
    dragBy(bar, def.id);
    resizeBy(grip, def.id);
  }
  panels.head.title.textContent = 'MEMORY CORE';
  panels.head.title.classList.add('hud-h1');
  panels.feed.title.textContent = 'LIVE ACTION STREAM';
  panels.tel.title.textContent = 'TELEMETRY';
  panels.scan.title.textContent = 'CODE & MEMORY';
  panels.hot.title.textContent = 'THERMAL MAP';

  // header
  const headLine = h('div', 'hud-sub');
  const dot = h('i', 'hud-dot');
  const status = h('span', null, 'OFFLINE');
  const clk = h('span', null, clock());
  const memCount = h('span', null, '0 MEMORIES');
  const sessCount = h('span', null, '0 SESSIONS');
  headLine.append(dot, status, h('span', null, '·'), clk, h('span', null, '·'), memCount, h('span', null, '·'), sessCount);
  bodies.head.append(headLine);

  // feed
  const feedList = h('div', 'hud-feed');
  bodies.feed.append(feedList);
  const rate = createRate();
  panels.feed.extra.textContent = '0 OP/MIN';

  // telemetry
  const counts = { total: 0, read: 0, write: 0, bash: 0, think: 0 };
  const grid = h('div', 'hud-grid');
  const cells = {};
  for (const [k, label, color] of [['total', 'OPERATIONS', 'cyan'], ['read', 'READ', 'cyan'], ['write', 'WRITE', 'orange'], ['bash', 'EXEC', 'violet'], ['think', 'THINK', 'white']]) {
    const c = h('div', 'hud-cell' + (k === 'total' ? ' is-total' : ''));
    const v = h('div', 'hud-v', '0');
    v.style.color = COLOR[color];
    c.append(h('div', 'hud-k', label), v);
    grid.append(c);
    cells[k] = v;
  }
  const active = h('div', 'hud-active');
  const activeFile = h('div', 'hud-afile', '—');
  const activeTool = h('div', 'hud-atool', 'waiting');
  active.append(h('div', 'hud-k', 'ACTIVE TARGET'), activeFile, activeTool);
  bodies.tel.append(grid, active);

  // code and memory
  const scanGrid = h('div', 'hud-grid');
  const scan = {};
  for (const [k, label, color] of [['dirs', 'FOLDERS', 'cyan'], ['files', 'FILES', 'cyan'], ['mems', 'MEMORIES', 'green'], ['projects', 'PROJECTS', 'orange']]) {
    const c = h('div', 'hud-cell');
    const v = h('div', 'hud-v', '—');
    v.style.color = COLOR[color];
    c.append(h('div', 'hud-k', label), v);
    scanGrid.append(c);
    scan[k] = v;
  }
  for (const [k, label, color] of [['lines', 'LINES OF CODE', 'green'], ['size', 'DISK SIZE', 'white'], ['code', 'CODE FILES', 'cyan'], ['langs', 'LANGUAGES', 'violet']]) {
    const c = h('div', 'hud-cell');
    const v = h('div', 'hud-v', '—');
    v.style.color = COLOR[color];
    c.append(h('div', 'hud-k', label), v);
    scanGrid.append(c);
    scan[k] = v;
  }
  const sizeNote = h('div', 'hud-note', '');
  scan.size.parentElement.append(sizeNote);
  const langList = h('div', 'hud-langs');
  const scanFoot = h('div', 'hud-root', scanPendingLabel(1));
  const rootLine = h('div', 'hud-root', 'ROOT ▸ —');
  bodies.scan.append(scanGrid, langList, scanFoot, rootLine);

  // heat map
  const heat = new Map();
  const hotList = h('div', 'hud-hot');
  hotList.append(h('div', 'hud-empty', 'no writes yet'));
  bodies.hot.append(hotList);

  // ---------------------------------------------------------------- disposition
  const widthOf = (id) => panels[id].el.offsetWidth || panels[id].def.w;
  let stacked = {};
  function place(id) {
    const { el, fold, def } = panels[id];
    const l = { ...layout[id] };
    if (Number.isFinite(l.w)) el.style.width = l.w + 'px';
    else if (def.fit) el.style.width = 'max-content';
    else el.style.width = def.w + 'px';
    if (l.auto && stacked[id] != null) l.y = stacked[id];
    const { w, h: mh } = mapSize();
    const pw = widthOf(id);
    const c = clampPos(leftOf(l, pw, w), l.y, pw, w, mh);
    el.style.left = c.x + 'px';
    el.style.top = c.y + 'px';
    el.hidden = l.hidden;
    el.classList.toggle('is-folded', l.folded);
    el.classList.toggle('is-sized', Number.isFinite(l.h));
    el.style.height = Number.isFinite(l.h) && !l.folded ? l.h + 'px' : '';
    fold.textContent = l.folded ? '▸' : '▾';
    fold.setAttribute('aria-expanded', String(!l.folded));
  }
  function drawTray() {
    tray.replaceChildren();
    for (const def of HUD_PANELS) {
      if (!layout[def.id].hidden) continue;
      const b = h('button', 'hud-chip', '+ ' + def.label);
      b.type = 'button';
      b.title = 'Show this panel again';
      b.addEventListener('click', () => setHidden(def.id, false));
      tray.append(b);
    }
  }
  function placeAll() {
    for (const def of HUD_PANELS) place(def.id);   // fold and hide first: heights depend on them
    stacked = stackAuto(layout, Object.fromEntries(HUD_PANELS.map((d) => [d.id, layout[d.id].hidden ? 0 : panels[d.id].el.offsetHeight])));
    for (const def of HUD_PANELS) if (layout[def.id].auto) place(def.id);
    drawTray();
  }
  function setFolded(id, v) { layout[id].folded = !!v; save(); placeAll(); }
  function setHidden(id, v) { layout[id].hidden = !!v; save(); placeAll(); onChange(); }
  function reset() { layout = defaultLayout(mapSize().w); save(); placeAll(); onChange(); }

  function dragBy(bar, id) {
    bar.addEventListener('pointerdown', (ev) => {
      if (ev.button !== 0 || ev.target.closest('button')) return;
      ev.preventDefault();
      const el = panels[id].el;
      const sx = ev.clientX, sy = ev.clientY;
      const ox = el.offsetLeft, oy = el.offsetTop;
      el.classList.add('is-drag');
      root.append(el);   // to the foreground
      bar.setPointerCapture(ev.pointerId);
      const move = (e) => {
        const { w, h: mh } = mapSize();
        const c = clampPos(ox + e.clientX - sx, oy + e.clientY - sy, widthOf(id), w, mh);
        el.style.left = c.x + 'px';
        el.style.top = c.y + 'px';
      };
      const up = () => {
        bar.removeEventListener('pointermove', move);
        el.classList.remove('is-drag');
        Object.assign(layout[id], anchorAt(el.offsetLeft, el.offsetTop, widthOf(id), mapSize().w));
        save();
      };
      bar.addEventListener('pointermove', move);
      bar.addEventListener('lostpointercapture', up, { once: true });
    });
    bar.addEventListener('dblclick', (ev) => { if (!ev.target.closest('button')) setFolded(id, !layout[id].folded); });
  }

  function resizeBy(grip, id) {
    grip.addEventListener('pointerdown', (ev) => {
      if (ev.button !== 0) return;
      ev.preventDefault();
      ev.stopPropagation();
      const el = panels[id].el;
      const sx = ev.clientX, sy = ev.clientY;
      const ow = el.offsetWidth, oh = el.offsetHeight;
      el.classList.add('is-drag');
      root.append(el);
      grip.setPointerCapture(ev.pointerId);
      const left = el.offsetLeft, top = el.offsetTop;
      const move = (e) => {
        const { w, h: mh } = mapSize();
        const c = clampSize(ow + e.clientX - sx, oh + e.clientY - sy, panels[id].def, w - left, mh - top);
        // into the layout right away: panels are re-placed on every update and would undo a style-only size
        Object.assign(layout[id], anchorAt(left, top, c.w, w), { w: c.w, h: c.h, folded: false });
        place(id);
      };
      const up = () => {
        grip.removeEventListener('pointermove', move);
        el.classList.remove('is-drag');
        // the left edge stays put: re-anchor with the new width
        save();
        placeAll();
        if (id === 'hot') drawHeat();
      };
      grip.addEventListener('pointermove', move);
      grip.addEventListener('lostpointercapture', up, { once: true });
    });
    grip.addEventListener('dblclick', () => {
      delete layout[id].w;
      delete layout[id].h;
      save();
      placeAll();
      if (id === 'hot') drawHeat();
    });
  }

  // ---------------------------------------------------------------- feed and counters
  function pushLine(line, ts = Date.now()) {
    if (!line) return;
    const row = h('div', 'hud-ev');
    const sq = h('i', 'hud-sq');
    sq.style.background = COLOR[line.color];
    sq.style.color = COLOR[line.color];
    const tag = h('b', 'hud-tag', line.tag);
    tag.style.color = COLOR[line.color];
    row.append(sq, h('span', 'hud-t', new Date(ts).toLocaleTimeString('en-US')), tag, h('span', 'hud-p', line.text));
    row.title = line.text;
    feedList.prepend(row);
    while (feedList.childElementCount > FEED_MAX) feedList.lastElementChild.remove();
    rate.hit(Date.now());
    panels.feed.extra.textContent = `${rate.count(Date.now())} OP/MIN`;
  }

  /** `mem://code` (brain): feed, counters, active target, heat map. */
  function code(c) {
    const line = codeLine(c);
    pushLine(line);
    const k = c?.kind in counts ? c.kind : 'think';
    counts.total += 1;
    counts[k] += 1;
    for (const key of Object.keys(cells)) cells[key].textContent = fmt(counts[key]);
    if (c?.file || c?.id) activeFile.textContent = line.kind === 'bash' ? '—' : line.text;
    activeTool.textContent = [c?.tool ?? line.tag, c?.session ? `session ${String(c.session).slice(0, 8)}` : null].filter(Boolean).join(' · ');
    if ((k === 'write') && (c?.file || c?.id)) {
      const key = c.file ? c.file.split(/[\\/]/).pop() : String(c.id).split('/').pop();
      heat.set(key, (heat.get(key) ?? 0) + 1);
      drawHeat();
    }
  }
  function drawHeat() {
    const top = topHot(heat, Number.isFinite(layout.hot.h) ? 40 : 6);
    const max = top[0]?.[1] ?? 1;
    hotList.replaceChildren(...top.map(([name, n]) => {
      const row = h('div', 'hud-hf');
      const bar = h('span', 'hud-bar');
      const fill = h('i');
      fill.style.width = Math.round((n / max) * 100) + '%';
      bar.append(fill);
      row.append(h('span', 'hud-hn', name), h('span', 'hud-hc', String(n)), bar);
      row.title = `${name}: ${n} write${n > 1 ? 's' : ''}`;
      return row;
    }));
  }

  /** `mem://event` (memory): one more line in the feed. */
  function memory(e) { pushLine(memoryLine(e), e?.ts_ms ?? Date.now()); }

  function setBrain(online) {
    dot.classList.toggle('is-on', !!online);
    status.textContent = online ? 'ONLINE' : 'BRAIN OFFLINE';
  }
  function setStats({ mems = 0, projects = 0, sessions = 0 }) {
    memCount.textContent = `${fmt(mems)} ${mems > 1 ? 'MEMORIES' : 'MEMORY'}`;
    sessCount.textContent = `${sessions} SESSION${sessions > 1 ? 'S' : ''}`;
    scan.mems.textContent = fmt(mems);
    scan.projects.textContent = fmt(projects);
  }
  let scanned = false;
  function setTree(root0, nodes) {
    rootLine.textContent = `ROOT ▸ ${root0 || '—'}`;
    if (scanned) return; // the full scan gives the real totals
    let dirs = 0, files = 0;
    for (const isDir of nodes.values()) if (isDir) dirs += 1; else files += 1;
    scan.dirs.textContent = nodes.size ? fmt(dirs) : '—';
    scan.files.textContent = nodes.size ? fmt(files) : '—';
  }

  /** Number of code folders in the settings: none = "NO CODE FOLDER" instead of a scan that never comes. */
  function setRoots(n) {
    if (!n) {
      scanned = false;
      scanFoot.classList.remove('is-run');
      scanFoot.title = '';
      scanFoot.textContent = scanPendingLabel(0);
    } else if (!scanned && !scanFoot.classList.contains('is-run')) {
      scanFoot.textContent = scanPendingLabel(n);
    }
  }

  const LANG_COLOR = ['#00e5ff', '#ff8a1f', '#39ff88', '#b84dff', '#ffd24d', '#ff5c8a', '#7fb5d8'];
  /** Result of `get_code_scan`; `null` = scan in progress. */
  function setScan(s) {
    if (!s) { scanFoot.textContent = 'SCAN IN PROGRESS…'; scanFoot.classList.add('is-run'); return; }
    scanFoot.classList.remove('is-run');
    scanned = true;
    const secs = (s.ms / 1000).toLocaleString('en-US', { maximumFractionDigits: 1 });
    scanFoot.textContent = `SCAN COMPLETE · ${secs} s · ${clock()}`;
    scanFoot.title = s.source === 'brain' ? 'Figures from the Neural Core scan' : 'Scan done by Memory Core (Neural Core offline)';
    scan.dirs.textContent = fmtCount(s.dirs);
    scan.files.textContent = fmtCount(s.files);
    scan.lines.textContent = fmtCount(s.lines);
    scan.size.textContent = fmtBytes(s.bytes + s.ignBytes);
    sizeNote.textContent = s.ignBytes ? `${fmtBytes(s.bytes)} excluding ignored folders` : '';
    scan.code.textContent = fmtCount(s.codeFiles);
    scan.langs.textContent = String(s.langs.length);
    const top = s.langs.slice(0, 7);
    const max = top[0]?.lines || 1;
    langList.replaceChildren(...top.map((l, i) => {
      const row = h('div', 'hud-lg');
      const bar = h('span', 'hud-lb');
      const fill = h('i');
      fill.style.width = Math.max(2, Math.round((l.lines / max) * 100)) + '%';
      fill.style.background = LANG_COLOR[i % LANG_COLOR.length];
      fill.style.color = LANG_COLOR[i % LANG_COLOR.length];
      bar.append(fill);
      row.append(h('span', 'hud-ln', l.name), bar, h('span', 'hud-lc', fmtCount(l.lines)));
      row.title = `${l.name}: ${fmt(l.files)} files, ${fmt(l.lines)} lines`;
      return row;
    }));
  }

  const tick = setInterval(() => {
    clk.textContent = clock();
    panels.feed.extra.textContent = `${rate.count(Date.now())} OP/MIN`;
  }, 1000);
  const ro = new ResizeObserver(() => placeAll());
  ro.observe(map);
  for (const def of HUD_PANELS) ro.observe(panels[def.id].el);   // growing content (scan, feed): restack
  placeAll();

  return {
    code, memory, setBrain, setStats, setTree, setScan, setRoots,
    panels: () => HUD_PANELS.map((d) => ({ id: d.id, label: d.label, visible: !layout[d.id].hidden })),
    setVisible: (id, v) => { if (layout[id]) setHidden(id, !v); },
    reset,
    dispose() { clearInterval(tick); ro.disconnect(); root.remove(); tray.remove(); },
  };
}
