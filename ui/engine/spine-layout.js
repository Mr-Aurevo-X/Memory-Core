// Pure layout of the body (no three.js or DOM), tested by tests/js/spine-layout.test.mjs:
// neck, spine (7 cervical, 12 thoracic, lumbar), 12 rib pairs, sternum, heart,
// bead slots (memories) along the ribs. Values copied from the approved mockup
// (original mockup, "ribcage" style v5).
//
// One project = one vertebra: the first 12 (most used) on the thoracic ones with their rib pair,
// the rest on lumbar ones (nerve rays, no ribs). A vertebra without a project is still drawn, unlit.

export const MAX_PROJECTS = 40;
export const PART_RIB0 = 48;          // "part" indices (shader uniforms): vertebrae 0..47, ribs 48..59
export const PART_DECO = 60;          // sternum, clavicles, shoulder blades, spinal cord, vessels: always lit
export const PARTS = 64;
const STEM_Y = -82, STEM_Z = -44;
const PROF = [0.42, 0.6, 0.73, 0.83, 0.9, 0.95, 0.98, 1, 1, 0.97, 0.9, 0.8];

const bump = (s, c, w) => Math.exp(-(((s - c) / w) ** 2));
const clampN = (n) => Math.max(0, Math.min(MAX_PROJECTS, Number.isFinite(n) ? Math.floor(n) : 0));

/** Depth (z) of the spine axis at height y (cervical, thoracic, lumbar curves). */
export function spineZ(y, sk) {
  return STEM_Z + 7 * bump(y, sk.C_TOP - 30, 30) - 12 * bump(y, (sk.C_BOT + sk.T_BOT) / 2, 90) + 10 * bump(y, sk.T_BOT - sk.L_LEN / 2, 70);
}

/** Point on a rib: elliptical arc from the spine toward the front, sloping (side -1 / 1, th 0..th1). */
export function ribPoint(rib, side, th) {
  return { x: side * rib.a * Math.sin(th), y: rib.y - rib.drop * Math.pow(th / Math.PI, 1.3), z: rib.zc - rib.b * Math.cos(th) };
}
/** 15 control points of a rib (Catmull-Rom curve on the three.js side). */
export function ribControlPoints(rib, side) {
  const out = [];
  for (let k = 0; k <= 14; k++) out.push(ribPoint(rib, side, 0.1 + (rib.th1 - 0.1) * k / 14));
  return out;
}

/** Skeleton for n projects (clamped to 0..40). All lengths in world units. */
export function skeleton(nIn) {
  const n = clampN(nIn);
  const C_TOP = STEM_Y + 10, C_LEN = 38, C_BOT = C_TOP - C_LEN, T_LEN = 250, T_BOT = C_BOT - T_LEN;
  const nL = Math.max(5, n - 12), L_LEN = Math.min(28 * nL, 230), L_BOT = T_BOT - L_LEN;
  const sk = { n, nL, C_TOP, C_LEN, C_BOT, T_LEN, T_BOT, L_LEN, L_BOT, bottom: L_BOT - 30, verts: [], ribs: [], rays: [] };
  const addVert = (kind, y, r, sp, project) => {
    const z = spineZ(y, sk);
    const v = { kind, y, r, z, sp, body: { x: 0, y, z: z + r * 1.15 }, part: sk.verts.length, project };
    sk.verts.push(v); return v;
  };
  for (let i = 0; i < 7; i++) addVert('C', C_TOP - (i + 0.5) * C_LEN / 7, 6 + i * 0.35, C_LEN / 7, -1);
  for (let i = 0; i < 12; i++) addVert('T', C_BOT - (i + 0.5) * T_LEN / 12, 9.5 + i * 0.45, T_LEN / 12, i < n ? i : -1);
  for (let i = 0; i < nL; i++) addVert('L', T_BOT - (i + 0.5) * L_LEN / nL, 15 + Math.min(4, i * 0.6), L_LEN / nL, 12 + i < n ? 12 + i : -1);
  for (let i = 0; i < 12; i++) {
    const v = sk.verts[7 + i], a = 152 * PROF[i], b = 96 * (0.55 + 0.45 * PROF[i]);
    const th1 = i < 7 ? Math.PI - 0.42 - i * 0.02 : i < 10 ? Math.PI * 0.8 : Math.PI * 0.6;
    const rib = { i, y: v.y, a, b, zc: v.z + b - 8, drop: 34 + i * 3.2, th1, r: 4 + PROF[i] * 1.2, part: PART_RIB0 + i, project: i < n ? i : -1, vert: v };
    rib.end = [ribPoint(rib, -1, th1), ribPoint(rib, 1, th1)];
    sk.ribs.push(rib);
  }
  for (let i = 0; i < nL; i++) {
    const v = sk.verts[19 + i], R = v.r * 2.3;
    sk.rays.push({ i, part: v.part, project: v.project, vert: v,
      pts: [-1, 1].map((s) => [{ x: s * R, y: v.y, z: v.z - 4 }, { x: s * (R + 40), y: v.y - 10, z: v.z + 14 }, { x: s * (R + 85), y: v.y - 28, z: v.z + 8 }]) });
  }
  // sternum (decorative) and heart: behind the sternum, on the body's left (+x), at the level of ribs 4 to 6
  const zS = sk.ribs.slice(0, 7).reduce((m, r) => m + r.zc + r.b * 0.96, 0) / 7;
  sk.sternum = { z: zS, y0: sk.ribs[0].end[0].y + 10, y1: sk.ribs[6].end[0].y - 18 };
  const T = (i) => sk.verts[7 + i];
  const hy = (T(3).y + T(5).y) / 2 - 22;
  sk.heart = { x: 26, y: hy, z: (zS + spineZ(hy, sk)) / 2 + 6 };
  return sk;
}

/** Anchor of project p: { kind: 'T', vert, rib } or { kind: 'L', vert, ray }; null outside the skeleton. */
export function projectAnchor(sk, p) {
  if (!(p >= 0 && p < sk.n)) return null;
  if (p < 12) return { kind: 'T', vert: sk.verts[7 + p], rib: sk.ribs[p] };
  return { kind: 'L', vert: sk.verts[19 + p - 12], ray: sk.rays[p - 12] };
}

/** Van der Corput in base 2: 1/2, 1/4, 3/4, 1/8... fills the interval without ever moving the earlier ones. */
function vdc(k) { let q = 0, b = 0.5; while (k > 0) { if (k & 1) q += b; k >>= 1; b /= 2; } return q; }
/** Position (0..1 along the rib) of slot s: alternates between the two ribs, stable distribution. */
export const beadU = (s) => 0.16 + 0.78 * vdc((s >> 1) + 1);
/** Rib of slot s: 0 or 1. */
export const beadSide = (s) => s & 1;

/**
 * Stable memory slots per project: a memory keeps its slot as long as it exists;
 * a new one takes the lowest free slot (first seen, first served; ordered by id on the first call).
 */
export function createSlotAllocator() {
  const byKey = new Map();          // key -> Map(id -> slot)
  const table = (key) => { let t = byKey.get(key); if (!t) { t = new Map(); byKey.set(key, t); } return t; };
  const lowestFree = (t) => { const used = new Set(t.values()); let s = 0; while (used.has(s)) s++; return s; };
  return {
    assign(key, ids) {
      const t = table(key), want = new Set(ids);
      for (const id of [...t.keys()]) if (!want.has(id)) t.delete(id);
      for (const id of [...want].sort()) if (!t.has(id)) t.set(id, lowestFree(t));
      return new Map(t);
    },
    add(key, id) { const t = table(key); if (!t.has(id)) t.set(id, lowestFree(t)); return t.get(id); },
  };
}

