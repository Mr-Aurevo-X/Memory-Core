import test from 'node:test';
import assert from 'node:assert/strict';
import { pointSizePx, frameSphere, easeInOut } from '../../ui/engine/nav-math.js';

test('pointSizePx: a faraway star does not drop below the floor', () => {
  assert.equal(pointSizePx(0.01, 5000, 2), 8);
});

test('pointSizePx: a nearby star keeps its attenuated size (> floor)', () => {
  const s = pointSizePx(7, 100, 2);
  assert.ok(s > 8, `size ${s}`);
  assert.equal(s, 7 * 2 * (360 / 100));
});

test('frameSphere: two points ±10 on x -> center 0, distance that contains them', () => {
  const fov = 55;
  const { center, distance } = frameSphere([{ x: -10, y: 0, z: 0 }, { x: 10, y: 0, z: 0 }], fov, 1);
  assert.ok(Math.abs(center.x) < 1e-9 && Math.abs(center.y) < 1e-9 && Math.abs(center.z) < 1e-9);
  assert.ok(distance >= 10 / Math.tan((fov * Math.PI / 180) / 2), `distance ${distance}`);
});

test('frameSphere: narrow screen -> backs off further', () => {
  const pts = [{ x: -10, y: 0, z: 0 }, { x: 10, y: 0, z: 0 }];
  assert.ok(frameSphere(pts, 55, 0.5).distance > frameSphere(pts, 55, 1).distance);
});

test('easeInOut: 0 -> 0, 1 -> 1, 0.5 -> 0.5, monotonic', () => {
  assert.equal(easeInOut(0), 0);
  assert.equal(easeInOut(1), 1);
  assert.equal(easeInOut(0.5), 0.5);
  let prev = -Infinity;
  for (let i = 0; i <= 100; i++) { const v = easeInOut(i / 100); assert.ok(v >= prev); prev = v; }
});
