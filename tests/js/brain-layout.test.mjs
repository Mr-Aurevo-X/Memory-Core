import test from 'node:test';
import assert from 'node:assert/strict';
import { hilbertIndex, leafDirections, brainInside, brainSurface, layoutBrainTree, BRAIN_C, BRAIN_HUB } from '../../ui/engine/brain-layout.js';

test('hilbertIndex: bijection on a 16x16 grid, neighboring cells for consecutive indices', () => {
  const at = new Map();
  for (let x = 0; x < 16; x++) for (let y = 0; y < 16; y++) {
    const d = hilbertIndex(16, x, y);
    assert.ok(d >= 0 && d < 256);
    assert.ok(!at.has(d), `index ${d} repeated`);
    at.set(d, [x, y]);
  }
  for (let d = 1; d < 256; d++) {
    const [a, b] = at.get(d - 1), [c, e] = at.get(d);
    assert.equal(Math.abs(a - c) + Math.abs(b - e), 1, `step from ${d - 1} to ${d} not adjacent`);
  }
});

test('leafDirections: N finite, deterministic directions, Hilbert order', () => {
  assert.deepEqual(leafDirections(0), []);
  const a = leafDirections(300), b = leafDirections(300);
  assert.equal(a.length, 300);
  assert.deepEqual(a, b);
  for (const v of a) assert.ok(Number.isFinite(v.x) && Number.isFinite(v.y) && Number.isFinite(v.z));
  // Hilbert order: neighboring leaves in the list stay neighbors on the sphere (on average)
  let sum = 0;
  for (let i = 1; i < a.length; i++) sum += Math.hypot(a[i].x - a[i - 1].x, a[i].y - a[i - 1].y, a[i].z - a[i - 1].z);
  assert.ok(sum / (a.length - 1) < 0.35, `mean step ${sum / (a.length - 1)}`);
});

test('brainInside / brainSurface: brain shape', () => {
  assert.equal(brainInside(34, 56, 4), true);
  assert.equal(brainInside(-34, 56, 4), true);
  assert.equal(brainInside(0, 80, 0), false, 'longitudinal fissure');
  assert.equal(brainInside(500, 0, 0), false);
  for (const d of [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1], [0.6, 0.6, 0.53]]) {
    const L = Math.hypot(...d), s = brainSurface(d[0] / L, d[1] / L, d[2] / L);
    assert.ok(s > 20 && s < 160, `surface ${s} for ${d}`);
  }
});

const tree = (spec) => {
  // spec: list of ids ('' = root), parents found by prefix
  const idx = new Map(spec.map((id, i) => [id, i]));
  return spec.map((id) => {
    const depth = id === '' ? 0 : id.split('/').length;
    const p = id === '' ? -1 : idx.get(id.includes('/') ? id.slice(0, id.lastIndexOf('/')) : '');
    return { id, parent: p, isDir: !/\.\w+$/.test(id), depth };
  });
};

test('layoutBrainTree: root at the hub, everything finite and inside the brain box, deterministic', () => {
  const spec = [''];
  for (let a = 0; a < 8; a++) {
    spec.push(`d${a}`);
    for (let b = 0; b < 5; b++) { spec.push(`d${a}/s${b}`); for (let c = 0; c < 6; c++) spec.push(`d${a}/s${b}/f${c}.js`); }
    spec.push(`d${a}/top.md`);
  }
  const nodes = tree(spec);
  const out = layoutBrainTree(nodes), again = layoutBrainTree(nodes);
  assert.equal(out.pos.length, nodes.length);
  assert.equal(out.cw.length, nodes.length);
  assert.deepEqual(out.pos, again.pos);
  assert.deepEqual(out.pos[0], BRAIN_HUB);
  for (const p of out.pos) {
    assert.ok(Number.isFinite(p.x) && Number.isFinite(p.y) && Number.isFinite(p.z));
    assert.ok(Math.abs(p.x) < 130 && p.y > -60 && p.y < 170 && Math.abs(p.z - BRAIN_C.z) < 150, `outside the brain ${JSON.stringify(p)}`);
  }
  for (const w of out.cw) assert.ok(w >= 0.8 - 1e-9 && w <= 1.2 + 1e-9);
});

test('layoutBrainTree: list order irrelevant (child before parent), root alone', () => {
  const nodes = tree(['', 'a', 'a/x.js', 'a/y.js', 'b', 'b/z.js']);
  const out = layoutBrainTree(nodes);
  // same tree, children listed before their parents
  const order = [0, 2, 5, 3, 1, 4];
  const remap = new Map(order.map((old, i) => [old, i]));
  const shuffled = order.map((old) => ({ ...nodes[old], parent: nodes[old].parent < 0 ? -1 : remap.get(nodes[old].parent) }));
  const out2 = layoutBrainTree(shuffled);
  order.forEach((old, i) => assert.deepEqual(out2.pos[i], out.pos[old]));
  const solo = layoutBrainTree(tree(['']));
  assert.deepEqual(solo.pos, [BRAIN_HUB]);
  assert.deepEqual(layoutBrainTree([]).pos, []);
});
