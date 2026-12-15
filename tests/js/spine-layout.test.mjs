import test from 'node:test';
import assert from 'node:assert/strict';
import {
  skeleton, spineZ, ribPoint, ribControlPoints, projectAnchor, beadU, beadSide, createSlotAllocator,
  MAX_PROJECTS, PART_RIB0, PART_DECO,
} from '../../ui/engine/spine-layout.js';

const finite = (p) => Number.isFinite(p.x) && Number.isFinite(p.y) && Number.isFinite(p.z);

for (const n of [0, 1, 12, 13, 40]) {
  test(`skeleton n=${n}: 7 cervical, 12 thoracic, lumbar beyond, decreasing y, bounds`, () => {
    const sk = skeleton(n);
    const nL = Math.max(5, n - 12);
    assert.equal(sk.nL, nL);
    assert.equal(sk.verts.length, 7 + 12 + nL);
    assert.deepEqual(sk.verts.map((v) => v.kind), [...'C'.repeat(7), ...'T'.repeat(12), ...'L'.repeat(nL)]);
    for (let i = 1; i < sk.verts.length; i++) assert.ok(sk.verts[i].y < sk.verts[i - 1].y, `y not decreasing at ${i}`);
    for (const v of sk.verts) {
      assert.ok(finite(v.body) && Number.isFinite(v.z) && v.r > 0);
      assert.ok(v.y <= sk.C_TOP && v.y >= sk.bottom, `vertebra out of bounds (${v.y})`);
      assert.ok(v.part < PART_RIB0, 'vertebra part index below the rib one');
    }
    // projects: the first 12 on the thoracic ones (with ribs), the rest on the lumbar ones
    sk.verts.forEach((v, i) => {
      const want = v.kind === 'T' ? (i - 7 < n ? i - 7 : -1) : v.kind === 'L' ? (i - 19 + 12 < n ? i - 19 + 12 : -1) : -1;
      assert.equal(v.project, want, `vertebra ${i}`);
    });
    assert.equal(sk.ribs.length, 12);
    sk.ribs.forEach((r, i) => {
      assert.equal(r.project, i < n ? i : -1);
      assert.equal(r.part, PART_RIB0 + i);
      assert.ok(r.part < PART_DECO);
      for (const s of [-1, 1]) for (const p of ribControlPoints(r, s)) {
        assert.ok(finite(p));
        assert.ok(Math.abs(p.x) <= 200 && p.y <= sk.C_TOP && p.y >= sk.bottom, 'rib out of bounds');
      }
    });
    assert.equal(sk.rays.length, nL);
    sk.rays.forEach((ray, i) => assert.equal(ray.project, 12 + i < n ? 12 + i : -1));
    assert.ok(finite(sk.heart));
    assert.ok(sk.heart.x > 0, 'heart on the body\'s left (+x)');
    assert.ok(sk.heart.y < sk.verts[7 + 3].y && sk.heart.y > sk.verts[7 + 7].y, 'heart at the level of ribs 4-6');
  });
}

test('skeleton: more than 40 projects -> 40 (spine constraint)', () => {
  assert.equal(skeleton(55).n, MAX_PROJECTS);
  assert.equal(skeleton(-3).n, 0);
  assert.equal(skeleton(NaN).n, 0);
});

test('projectAnchor: thoracic + rib pair for 0..11, lumbar + rays beyond', () => {
  const sk = skeleton(40);
  for (let p = 0; p < 40; p++) {
    const a = projectAnchor(sk, p);
    if (p < 12) { assert.equal(a.kind, 'T'); assert.equal(a.rib, sk.ribs[p]); assert.equal(a.vert, sk.verts[7 + p]); }
    else { assert.equal(a.kind, 'L'); assert.equal(a.ray, sk.rays[p - 12]); assert.equal(a.vert, sk.verts[19 + p - 12]); }
  }
  assert.equal(projectAnchor(skeleton(3), 3), null);
  assert.equal(projectAnchor(sk, 40), null);
});

test('ribPoint: the two ribs of a pair are symmetric', () => {
  const sk = skeleton(12);
  for (const r of sk.ribs) for (const th of [0.1, 1, r.th1]) {
    const a = ribPoint(r, -1, th), b = ribPoint(r, 1, th);
    assert.ok(Math.abs(a.x + b.x) < 1e-9 && a.y === b.y && a.z === b.z);
  }
});

test('spineZ: finite and identical for the same skeleton', () => {
  const sk = skeleton(20);
  for (let y = sk.C_TOP; y > sk.bottom; y -= 7) assert.ok(Number.isFinite(spineZ(y, sk)));
  assert.equal(spineZ(-150, sk), spineZ(-150, skeleton(20)));
});

test('beadU / beadSide: 40 distinct slots in [0.16, 0.94], alternating sides', () => {
  const seen = [new Set(), new Set()];
  for (let s = 0; s < 40; s++) {
    const u = beadU(s), side = beadSide(s);
    assert.ok(u >= 0.16 && u <= 0.94, `u ${u}`);
    assert.equal(side, s % 2);
    assert.ok(!seen[side].has(u), `u repeated for slot ${s}`);
    seen[side].add(u);
  }
  assert.equal(beadU(0), beadU(1), 'the two ribs of a pair start at the same level');
});

test('allocator: one unique slot per memory', () => {
  const A = createSlotAllocator();
  const ids = Array.from({ length: 23 }, (_, i) => `m${i}`);
  const m = A.assign('p', ids);
  assert.equal(m.size, 23);
  assert.deepEqual([...m.values()].sort((a, b) => a - b), Array.from({ length: 23 }, (_, i) => i));
});

test('allocator: adding or removing a memory does not move the others', () => {
  const A = createSlotAllocator();
  const first = A.assign('p', ['a', 'b', 'c', 'd']);
  const added = A.assign('p', ['a', 'b', 'c', 'd', 'aa']);
  for (const id of ['a', 'b', 'c', 'd']) assert.equal(added.get(id), first.get(id));
  assert.equal(added.get('aa'), 4);
  const removed = A.assign('p', ['a', 'c', 'd', 'aa']);
  for (const id of ['a', 'c', 'd', 'aa']) assert.equal(removed.get(id), added.get(id));
  assert.equal(removed.has('b'), false);
  const refill = A.assign('p', ['a', 'c', 'd', 'aa', 'zz']);
  assert.equal(refill.get('zz'), first.get('b'), 'the lowest gap is reused');
  for (const id of ['a', 'c', 'd', 'aa']) assert.equal(refill.get(id), added.get(id));
  // the order of the received list makes no difference
  const shuffled = A.assign('p', ['zz', 'aa', 'd', 'c', 'a']);
  for (const [id, s] of refill) assert.equal(shuffled.get(id), s);
});

test('allocator: independent projects, add() for a provisional memory', () => {
  const A = createSlotAllocator();
  A.assign('p', ['a', 'b']); A.assign('q', ['x']);
  assert.equal(A.assign('q', ['x']).get('x'), 0);
  assert.equal(A.add('p', 'c'), 2);
  assert.equal(A.add('p', 'a'), 0, 'add() of a known memory returns its slot');
  assert.equal(A.assign('p', ['a', 'b', 'c']).get('c'), 2);
});

