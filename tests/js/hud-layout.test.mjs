import test from 'node:test';
import assert from 'node:assert/strict';
import {
  HUD_PANELS, defaultLayout, clampSize, MIN_W, MIN_H, leftOf, anchorAt, stackAuto, mergeLayout, clampPos, parseFilters, codeLine, memoryLine, shortPath, createRate, topHot, scanPendingLabel,
} from '../../ui/hud-layout.js';

test('default layout: left at 12 px, right column anchored to the edge', () => {
  const l = defaultLayout(1000);
  assert.deepEqual(Object.keys(l), HUD_PANELS.map((p) => p.id));
  assert.equal(l.head.x, 12);
  assert.equal(leftOf(l.tel, 250, 1000), 1000 - 250 - 12);
  assert.equal(leftOf(l.tel, 250, 1400), 1400 - 250 - 12);   // follows the right edge
  assert.ok(Object.values(l).every((p) => !p.folded && !p.hidden));
  const narrow = defaultLayout(500);
  assert.deepEqual(['head', 'feed', 'tel', 'scan', 'hot'].map((id) => narrow[id].folded), [false, false, true, true, true]);
});

test('drag: anchors to the nearest edge', () => {
  assert.deepEqual(anchorAt(100, 40, 200, 1000), { x: 100, y: 40, right: false, auto: false });
  assert.deepEqual(anchorAt(700, 40, 200, 1000), { x: 100, y: 40, right: true, auto: false });
});

test('merge: keeps position, fold and hide; ignores the rest and corrupted JSON', () => {
  const l = mergeLayout({ feed: { x: 300, y: 50, folded: true, hidden: 'yes' }, tel: { hidden: true }, unknown: { x: 1 } }, 1000);
  assert.deepEqual(l.feed, { x: 300, y: 50, right: false, auto: true, folded: true, hidden: false });
  assert.equal(l.tel.hidden, true);
  assert.equal(l.tel.right, true);
  assert.equal(l.unknown, undefined);
  assert.deepEqual(mergeLayout(null, 800), defaultLayout(800));
  assert.deepEqual(mergeLayout({ head: { x: NaN, y: Infinity } }, 800).head, defaultLayout(800).head);
});

test('bounds: the title bar stays inside the map', () => {
  assert.deepEqual(clampPos(-500, -20, 300, 800, 600), { x: 40 - 300, y: 0 });
  assert.deepEqual(clampPos(2000, 2000, 300, 800, 600), { x: 760, y: 572 });
  assert.deepEqual(clampPos(100.4, 50.6, 300, 800, 600), { x: 100, y: 51 });
  assert.deepEqual(clampPos(10, 10, 300, 0, 0), { x: 0, y: 0 });   // map not measured yet
});

test('persisted filters: strings only, invalid JSON = nothing hidden', () => {
  assert.deepEqual(parseFilters('{"types":["user",3],"projects":["Dev",null]}'), { types: ['user'], projects: ['Dev'] });
  assert.deepEqual(parseFilters('not json'), { types: [], projects: [] });
  assert.deepEqual(parseFilters('null'), { types: [], projects: [] });
});

test('code feed lines', () => {
  assert.deepEqual(codeLine({ kind: 'bash', detail: 'cargo  test\n--workspace', tool: 'Bash' }),
    { kind: 'bash', tag: 'EXEC', color: 'violet', text: '$ cargo test --workspace' });
  assert.equal(codeLine({ kind: 'read', file: 'C:\\Projects\\a\\b\\c\\d.js' }).text, '…/b/c/d.js');
  assert.equal(codeLine({ kind: 'write', file: 'x/y.rs', detail: 'create/overwrite' }).tag, 'CREATE');
  assert.equal(codeLine({ kind: 'write', id: 'src/y.rs', detail: 'edit' }).text, 'src/y.rs');
  assert.equal(codeLine({ kind: 'weird', tool: 'Agent', detail: 'Explore' }).text, 'Agent · Explore');
  assert.equal(codeLine({}).text, '—');
});

test('memory feed lines', () => {
  assert.deepEqual(memoryLine({ kind: 'recall', path: 'C:\\m\\memory\\note.md' }), { kind: 'recall', tag: 'RECALL', color: 'green', text: '…/memory/note.md' });
  assert.equal(memoryLine({ kind: 'write', path: 'a.md' }).tag, 'MEMORY');
  assert.equal(memoryLine({ kind: 'session_start', session: '0123456789' }).text, '01234567');
  assert.equal(memoryLine({ kind: 'unknown' }), null);
  assert.equal(shortPath(''), '');
});

test('rate: only the last 60 seconds count', () => {
  const r = createRate();
  r.hit(0); r.hit(30000); r.hit(59000);
  assert.equal(r.count(59000), 3);
  assert.equal(r.count(61000), 2);
  assert.equal(r.count(200000), 0);
});

test('heat map: hottest to coldest, ties broken by name', () => {
  const m = new Map([['b.js', 2], ['a.js', 2], ['c.js', 5], ['d.js', 1]]);
  assert.deepEqual(topHot(m, 3), [['c.js', 5], ['a.js', 2], ['b.js', 2]]);
});

test('stacking: never-moved panels, per side, hidden ones skipped', () => {
  const l = defaultLayout(1400);
  l.scan.hidden = true;
  l.feed.auto = false;
  const y = stackAuto(l, { head: 50, feed: 300, tel: 200, scan: 300, hot: 90 });
  assert.deepEqual(y, { head: 32, tel: 32, hot: 242 });
});

test('resize: size clamped between the minimum and the map, kept by merge', () => {
  const feed = HUD_PANELS.find((p) => p.id === 'feed');
  const head = HUD_PANELS.find((p) => p.id === 'head');
  assert.deepEqual(clampSize(10, 10, feed, 1000, 800), { w: MIN_W, h: MIN_H });
  assert.deepEqual(clampSize(5000, 5000, feed, 1000, 800), { w: 1000, h: 800 });
  assert.deepEqual(clampSize(420.6, 333.2, feed, 1000, 800), { w: 421, h: 333 });
  assert.equal(clampSize(10, 100, head, 1000, 800).w, head.w);   // a fitted panel never gets narrower than its default
  const l = mergeLayout({ feed: { w: 420, h: 'x' } }, 1000);
  assert.equal(l.feed.w, 420);
  assert.equal(l.feed.h, undefined);
  assert.equal(defaultLayout(1000).feed.w, undefined);
});

test('scan footer before any scan: no code folder vs scan pending', () => {
  assert.equal(scanPendingLabel(0), 'NO CODE FOLDER');
  assert.equal(scanPendingLabel(undefined), 'NO CODE FOLDER');
  assert.equal(scanPendingLabel(1), 'SCAN PENDING…');
  assert.equal(scanPendingLabel(3), 'SCAN PENDING…');
});
