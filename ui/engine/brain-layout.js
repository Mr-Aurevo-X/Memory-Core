// Pure layout of the "Neural Core style" brain (no three.js or DOM), tested by tests/js/brain-layout.test.mjs.
// Implicit shape and layout copied from the original mockup,
// itself copied from Neural Core (read-only copy, never imported).
//
// Frame: front = +z (frontal lobes), brain y -34..132, x ±100.

export const BRAIN_C = { x: 0, y: 45, z: 0 };       // center of the surface rays
export const BRAIN_HUB = { x: 0, y: 40, z: -8 };    // hub = tree root (antimatter orb)
export const STEM = { x: 0, y: -82, z: -44 };       // bottom of the brainstem
export const STEM_TOP = { x: 0, y: 10, z: -28 };    // top of the brainstem

/** Point (x, y, z) inside the brain (two folded hemispheres, temporal lobes, cerebellum). */
export function brainInside(x, y, z) {
  const g = Math.sin(x * 0.15 + Math.sin(z * 0.06) * 2.2) * Math.sin(y * 0.16 + Math.sin(x * 0.05) * 2) * Math.sin(z * 0.14 + Math.sin(y * 0.07) * 2.4);
  const fold = 1 + 0.055 * g;
  if (Math.abs(x) < 3 && y > 8) return false;   // longitudinal fissure
  for (const s of [-1, 1]) {
    const zt = z / 108, ry = 74 * (1 + 0.1 * zt), rx = 66 * (1 - 0.18 * Math.max(0, -zt));
    const a = (x - s * 34) / rx, b = (y - 56) / (y < 56 ? 48 : ry), c = (z - 4) / 108;
    if (a * a + b * b + c * c < fold * fold) {
      const sx = Math.abs(x) > 52, sy = Math.abs(y - (30 + z * 0.22)) < 3.2, sz = z > -30 && z < 72;
      if (!(sx && sy && sz)) return true;
    }
    const ta = (x - s * 56) / 40, tb = (y - 12) / 26, tc = (z - 20) / 64;
    if (ta * ta + tb * tb + tc * tc < fold * fold) return true;
  }
  const cf = 1 + 0.07 * Math.sin(y * 0.85 + z * 0.1);
  const ca = x / 74, cb = (y + 4) / 30, cc = (z + 78) / 38;
  return ca * ca + cb * cb + cc * cc < cf * cf;
}

/** Distance from the BRAIN_C center to the surface along the unit direction (dx, dy, dz). */
export function brainSurface(dx, dy, dz) {
  const C = BRAIN_C;
  let last = 0, hit = false;
  for (let t = 0; t < 420; t += 2) {
    if (brainInside(C.x + dx * t, C.y + dy * t, C.z + dz * t)) { last = t; hit = true; } else if (hit && t - last > 24) break;
  }
  if (!hit) return 60;
  let lo = last, hi = last + 3;
  for (let k = 0; k < 6; k++) { const m = (lo + hi) / 2; if (brainInside(C.x + dx * m, C.y + dy * m, C.z + dz * m)) lo = m; else hi = m; }
  return lo;
}

/** Index of cell (x, y) along a Hilbert curve on an n x n grid (n a power of 2). */
export function hilbertIndex(n, x, y) {
  let d = 0;
  for (let q = n >> 1; q > 0; q >>= 1) {
    const rx = (x & q) ? 1 : 0, ry = (y & q) ? 1 : 0;
    d += q * q * ((3 * rx) ^ ry);
    if (!ry) { if (rx) { x = n - 1 - x; y = n - 1 - y; } const t = x; x = y; y = t; }
  }
  return d;
}

/** N leaf directions (flattened Fibonacci spiral), sorted along a Hilbert curve. */
export function leafDirections(N) {
  const k = Math.sqrt(N * Math.PI), P = [];
  for (let j = 0; j < N; j++) {
    const th = Math.acos(1 - 2 * (j + 0.5) / N), ph = k * th;
    const v = { x: Math.sin(th) * Math.cos(ph), y: Math.cos(th) * 0.8, z: Math.sin(th) * Math.sin(ph) };
    const u = (Math.atan2(v.z, v.x) / Math.PI + 1) / 2, w = (Math.cos(th) + 1) / 2;
    P.push({ v, h: hilbertIndex(1024, Math.min(1023, u * 1024 | 0), Math.min(1023, w * 1024 | 0)) });
  }
  P.sort((a, b) => a.h - b.h);
  return P.map((p) => p.v);
}

// small deterministic hash (same formula as engine.hrand, copied to stay dependency-free)
function hrand(str, salt) { let x = 2166136261 ^ salt; for (let i = 0; i < str.length; i++) x = Math.imul(x ^ str.charCodeAt(i), 16777619); x ^= x >>> 13; x = Math.imul(x, 0x5bd1e995); x ^= x >>> 15; return ((x >>> 0) % 1000003) / 1000003; }
const norm = (v) => { const l = Math.hypot(v.x, v.y, v.z) || 1; return { x: v.x / l, y: v.y / l, z: v.z / l }; };
const along = (d, s) => ({ x: BRAIN_C.x + d.x * s, y: BRAIN_C.y + d.y * s, z: BRAIN_C.z + d.z * s });

/**
 * Code tree -> positions in the brain.
 * nodes: [{ id, parent (index, -1 for the root), isDir, depth }]. Children are sorted by id:
 * the list order makes no difference. Leaves on the surface (Hilbert order, contiguous subtrees),
 * folders pulled inward according to their depth, root at the hub.
 * Returns: { pos: [{x,y,z}], cw: [display weight of folders, 0.8..1.2; 1 for files] }.
 */
export function layoutBrainTree(nodes) {
  const n = nodes.length;
  const pos = new Array(n), cw = new Array(n).fill(1);
  if (!n) return { pos, cw };
  const kids = Array.from({ length: n }, () => []);
  const roots = [];
  for (let i = 0; i < n; i++) { const p = nodes[i].parent; if (p >= 0 && p < n && p !== i) kids[p].push(i); else roots.push(i); }
  for (const k of kids) k.sort((a, b) => (nodes[a].id < nodes[b].id ? -1 : nodes[a].id > nodes[b].id ? 1 : 0));
  const root = roots[0];
  for (const r of roots) pos[r] = { ...BRAIN_HUB };
  // leaves in DFS order
  const leaves = [];
  (function dfs(i) { if (i !== root && !kids[i].length) leaves.push(i); for (const c of kids[i]) dfs(c); })(root);
  // folder weights (file count of the subtree, normalized by depth)
  const cnt = new Array(n).fill(0), maxAt = [];
  (function count(i) { let c = nodes[i].isDir ? 0 : 1; for (const k of kids[i]) c += count(k); return (cnt[i] = c); })(root);
  for (let i = 0; i < n; i++) if (i !== root && nodes[i].isDir) maxAt[nodes[i].depth] = Math.max(maxAt[nodes[i].depth] || 0, cnt[i]);
  for (let i = 0; i < n; i++) if (i !== root && nodes[i].isDir) cw[i] = 0.8 + 0.4 * Math.log1p(cnt[i]) / Math.log1p(maxAt[nodes[i].depth] || 1);
  // directions: leaves on the Hilbert curve, folders = average of their contents
  const dir = new Array(n), P = leafDirections(leaves.length);
  leaves.forEach((li, j) => { dir[li] = P[j]; });
  (function up(i) {
    if (!kids[i].length) return dir[i] || (dir[i] = { x: 0, y: 1, z: 0 });
    const v = { x: 0, y: 0, z: 0 };
    for (const c of kids[i]) { const d = up(c); v.x += d.x; v.y += d.y; v.z += d.z; }
    if (v.x * v.x + v.y * v.y + v.z * v.z < 1e-6) { const id = nodes[i].id; v.x = hrand(id, 7) - 0.5; v.y = hrand(id, 8) - 0.5; v.z = hrand(id, 9) - 0.5; }
    return (dir[i] = norm(v));
  })(root);
  // leaves on the surface (slightly raised, like Neural Core)
  for (const li of leaves) {
    const d = norm({ x: dir[li].x, y: dir[li].y * 1.1 + 0.18, z: dir[li].z });
    pos[li] = along(d, brainSurface(d.x, d.y, d.z) * (0.9 + hrand(nodes[li].id, 3) * 0.08));
  }
  // folders: average of children, then pulled inward according to depth
  (function up(i) {
    if (!kids[i].length) return pos[i] || (pos[i] = { ...BRAIN_C });
    const v = { x: 0, y: 0, z: 0 };
    for (const c of kids[i]) { const p = up(c); v.x += p.x; v.y += p.y; v.z += p.z; }
    const m = kids[i].length, avg = { x: v.x / m, y: v.y / m, z: v.z / m };
    if (i === root) return pos[i];
    return (pos[i] = avg);
  })(root);
  for (let i = 0; i < n; i++) {
    if (i === root || !nodes[i].isDir || !kids[i].length) continue;
    let v = { x: pos[i].x - BRAIN_C.x, y: pos[i].y - BRAIN_C.y, z: pos[i].z - BRAIN_C.z };
    if (v.x * v.x + v.y * v.y + v.z * v.z < 1) v = { x: hrand(nodes[i].id, 5) - 0.5, y: 0.4, z: hrand(nodes[i].id, 6) - 0.5 };
    v = norm(v); if (v.y < -0.2) v.y = -0.2; v = norm(v);
    pos[i] = along(v, brainSurface(v.x, v.y, v.z) * Math.min(0.9, 0.5 + nodes[i].depth * 0.12));
  }
  // isolated node (empty folder or unknown parent): on the surface along its direction
  for (let i = 0; i < n; i++) if (!pos[i]) pos[i] = { ...BRAIN_C };
  return { pos, cw };
}
