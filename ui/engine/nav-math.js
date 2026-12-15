// Pure navigation math (no three.js or DOM), tested by tests/js/nav-math.test.mjs.

// On-screen size of a point (in physical pixels), like the node shader:
// attenuated with distance, but never below `floorPx * pxRatio` (a faraway star stays visible).
export function pointSizePx(size, distance, pxRatio, floorPx = 4) {
  const d = Math.max(1e-6, distance);
  return Math.max(floorPx * pxRatio, size * pxRatio * (360 / d));
}

// Bounding sphere of a point cloud and the camera distance that makes it fit on screen
// (vertical field `fovDeg`, width/height ratio `aspect`, multiplicative margin `margin`).
export function frameSphere(points, fovDeg, aspect, margin = 1.25) {
  const list = (points || []).filter((p) => p && Number.isFinite(p.x) && Number.isFinite(p.y) && Number.isFinite(p.z));
  if (!list.length) return { center: { x: 0, y: 0, z: 0 }, distance: 0 };
  let minX = Infinity, minY = Infinity, minZ = Infinity, maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (const p of list) {
    if (p.x < minX) minX = p.x; if (p.x > maxX) maxX = p.x;
    if (p.y < minY) minY = p.y; if (p.y > maxY) maxY = p.y;
    if (p.z < minZ) minZ = p.z; if (p.z > maxZ) maxZ = p.z;
  }
  const center = { x: (minX + maxX) / 2, y: (minY + maxY) / 2, z: (minZ + maxZ) / 2 };
  let r = 0;
  for (const p of list) r = Math.max(r, Math.hypot(p.x - center.x, p.y - center.y, p.z - center.z));
  const vHalf = (fovDeg * Math.PI / 180) / 2;
  const hHalf = Math.atan(Math.tan(vHalf) * Math.max(1e-6, aspect || 1));
  const half = Math.min(vHalf, hHalf);
  return { center, distance: (r * margin) / Math.sin(half) };
}

// Smooth ease-in/ease-out (cubic), clamped to [0, 1].
export function easeInOut(t) {
  const x = Math.min(1, Math.max(0, t));
  return x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2;
}
