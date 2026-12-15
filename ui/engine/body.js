// Body of the overview: spinal cord, fibrous holographic ribcage (v5), carbon machine-heart
// linked to the cord by filaments, and the mascot slot at the base of the brain.
// Copied from the original mockup (buildRibcage v5 + heart), never imported.
// The pure layout (vertebrae, ribs, bead slots) lives in spine-layout.js.
//
//   const B = createBody(THREE, { pxRatio, glowMap });  scene.add(B.object3d);
//   B.build(skeleton(n))   // rebuilds the fibers (only if the number of lumbar vertebrae changes)
//   B.setParts(sk)         // lit / unlit per vertebra and rib pair (uniforms, no buffer touched)
//   B.flash(part, color) ; B.hover(parts) ; B.flashHalo(color) ; B.hop() ; B.beadPosition(sk, p, slot, out) ; B.update(dt, t, act) ; B.dispose()
// All animation (fiber shimmer, sparks, heartbeat) goes through uniforms.
import { spineZ, ribControlPoints, beadU, beadSide, PARTS, PART_DECO } from './spine-layout.js';
import { createMascot } from './mascot.js';

const DIM = 0.22;                    // rib pair without a project
const VERT_OFF = 0.55;               // vertebra without a project
const CERVICAL = 0.8;
const CLAUDE_SCALE = 100;            // reference width of the mascot (the sprite is 72% of it) and of its halo
const MASCOT_GLOW = '#e8825f';      // warm glow behind the mascot

function rng(a) { return () => { a |= 0; a = (a + 0x6d2b79f5) | 0; let t = Math.imul(a ^ (a >>> 15), 1 | a); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }
const bump = (s, c, w) => Math.exp(-(((s - c) / w) ** 2));

/** Growing float buffer (avoids large JS double arrays during construction). */
function floats() {
  let a = new Float32Array(1 << 14), n = 0;
  const grow = (k) => { if (n + k > a.length) { const b = new Float32Array(Math.max(a.length * 2, n + k)); b.set(a); a = b; } };
  return {
    p3(x, y, z) { grow(3); a[n++] = x; a[n++] = y; a[n++] = z; },
    p4(x, y, z, w) { grow(4); a[n++] = x; a[n++] = y; a[n++] = z; a[n++] = w; },
    get length() { return n; },
    done() { return a.slice(0, n); },
  };
}

/**
 * Frees the JS copy of a static geometry's buffers as soon as they are uploaded to the GPU (RAM budget).
 * The geometry must never be modified or read on the JS side again; the object must have frustumCulled = false.
 */
export function releaseAfterUpload(geo) {
  geo.computeBoundingSphere();                 // transparent-object sorting reads it every frame
  const free = function () { this.array = null; };
  for (const a of Object.values(geo.attributes)) a.onUpload(free);
  if (geo.index) geo.index.onUpload(free);
  return geo;
}

export function createBody(THREE, { pxRatio = 1, glowMap, lite = false, mascot: initialMascot = null }) {   // lite: compact view, one third of the strands
  const root = new THREE.Group();
  const V3 = (p) => new THREE.Vector3(p.x, p.y, p.z);

  // ------------------------------------------------------------------ shared uniforms
  const parts = Array.from({ length: PARTS }, () => new THREE.Vector4(1, 0, 0, 0));   // x = brightness, y = flash, z = hover
  const partFlash = new Float32Array(PARTS);
  const fiberU = {
    uTime: { value: 0 }, uPart: { value: parts }, uPx: { value: pxRatio },
    uCyan: { value: new THREE.Color('#2fd0ff') }, uGreen: { value: new THREE.Color('#39ff88') }, uFlash: { value: new THREE.Color('#00e5ff') },
    uCBot: { value: -110 }, uSpan: { value: 480 },
  };
  const PART_GLSL = `uniform vec4 uPart[${PARTS}]; uniform vec3 uCyan; uniform vec3 uGreen; uniform vec3 uFlash; uniform float uCBot; uniform float uSpan;
    vec3 grad(vec3 p){ return mix(uCyan,uGreen,clamp(.5*(uCBot-p.y)/uSpan+.8*abs(p.x)/160.,0.,1.)); }
    vec3 lit(vec3 c, float br, vec4 P){ c*=P.x*(1.+P.z*.9); float f=clamp(P.y,0.,1.); return mix(c,uFlash*br*2.6,f*.7)*(1.+f*1.2); }`;
  const fiberMat = new THREE.ShaderMaterial({ uniforms: fiberU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `uniform float uTime; ${PART_GLSL} attribute vec3 aDir; attribute vec4 aA; varying vec3 vC;
      void main(){ vec4 P=uPart[int(aA.w+.5)]; vec3 p=position+aDir*sin(aA.x*.07-uTime*.8+aA.y)*.7;
        vC=lit(grad(position)*aA.z*(.65+.35*sin(aA.x*.11-uTime*1.4+aA.y*2.)), aA.z, P);
        gl_Position=projectionMatrix*modelViewMatrix*vec4(p,1.); }`,
    fragmentShader: `varying vec3 vC; void main(){ gl_FragColor=vec4(vC,1.); }` });
  const sparkMat = new THREE.ShaderMaterial({ uniforms: fiberU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `uniform float uTime; uniform float uPx; ${PART_GLSL} attribute vec3 aS; varying vec3 vC;
      void main(){ vec4 P=uPart[int(aS.z+.5)]; float tw=pow(.5+.5*sin(uTime*1.7+aS.x*3.),3.);
        vC=lit(grad(position)*aS.y*2.2, aS.y, P)*(.25+tw); vec4 mv=modelViewMatrix*vec4(position,1.);
        gl_PointSize=uPx*(1.5+2.5*tw)*(700./-mv.z); gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `varying vec3 vC; void main(){ float d=length(gl_PointCoord-.5)*2.; if(d>1.) discard; gl_FragColor=vec4(vC*pow(1.-d,2.),1.); }` });
  const rayMat = new THREE.ShaderMaterial({ uniforms: fiberU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `${PART_GLSL} attribute vec2 aR; varying vec3 vC;
      void main(){ vec4 P=uPart[int(aR.y+.5)]; float on=step(.9,P.x); vec4 Q=vec4(1.,P.yzw);
        vC=lit(vec3(.5,.82,1.)*.4*mix(.25,1.,on)*aR.x, .4*aR.x, Q); gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`,
    fragmentShader: `varying vec3 vC; void main(){ gl_FragColor=vec4(vC,1.); }` });

  // ------------------------------------------------------------------ fibrous skeleton (rebuilt if the number of lumbar vertebrae changes)
  let fibres = null, sparks = null, rays = null, builtNL = -1;
  let ribCurves = [], rayCurves = [];
  let vertexCount = 0;

  function build(sk) {
    // curves of the ribs and lumbar rays (for beads and pulses)
    ribCurves = sk.ribs.map((r) => [-1, 1].map((s) => new THREE.CatmullRomCurve3(ribControlPoints(r, s).map(V3), false, 'centripetal')));
    rayCurves = sk.rays.map((ray) => ray.pts.map((pts) => new THREE.CatmullRomCurve3(pts.map(V3))));
    fiberU.uCBot.value = sk.C_BOT; fiberU.uSpan.value = sk.T_LEN + sk.L_LEN;
    if (builtNL === sk.nL) return false;
    builtNL = sk.nL;
    for (const o of [fibres, sparks, rays]) if (o) { root.remove(o); o.geometry.dispose(); }
    const R = rng(20261216);
    const SZ = -44, tubes = [];
    const tube = (pts, r, w, part) => {
      const P = pts.map(V3);
      const curve = P.length > 2 ? new THREE.CatmullRomCurve3(P, false, 'centripetal') : new THREE.LineCurve3(P[0], P[1]);
      tubes.push({ curve, r, w, part, len: curve.getLength() }); return curve;
    };
    // vertebrae: body, spinous process, transverse processes
    for (const v of sk.verts) {
      const b = v.body, w = 1;
      tube([{ x: 0, y: v.y + v.sp * 0.36, z: b.z }, { x: 0, y: v.y - v.sp * 0.36, z: b.z }], v.r, w, v.part);
      tube([{ x: 0, y: v.y, z: v.z - v.r * 0.4 }, { x: 0, y: v.y - v.sp * 0.55, z: v.z - v.r * (v.kind === 'C' ? 1.6 : 2.3) }], v.r * 0.28, w, v.part);
      for (const s of [-1, 1]) tube([{ x: s * v.r * 0.45, y: v.y, z: v.z }, { x: s * v.r * (v.kind === 'L' ? 2.3 : 1.8), y: v.y + 1, z: v.z - v.r * 0.5 }], v.r * 0.24, w, v.part);
    }
    // ribs
    for (const r of sk.ribs) for (let s = 0; s < 2; s++) tubes.push({ curve: ribCurves[r.i][s], r: r.r, w: 1, part: r.part, len: ribCurves[r.i][s].getLength() });
    // sternum (decorative), costal cartilages, clavicles, shoulder blades
    const { z: zS, y0: yS0, y1: yS1 } = sk.sternum;
    const segs = [[yS0, yS0 - 36, 9], [yS0 - 40, yS0 - 72, 7], [yS0 - 75, yS0 - 105, 7], [yS0 - 108, yS0 - 138, 6.5], [yS0 - 141, yS1 + 8, 6], [yS1 + 4, yS1 - 22, 3.5]];
    for (const [y0, y1, r] of segs) tube([{ x: 0, y: y0, z: zS }, { x: 0, y: y1, z: zS + 2 }], r, 0.9, PART_DECO);
    for (const r of sk.ribs) if (r.i < 10) for (const s of [0, 1]) {
      const E = r.end[s], sg = s ? 1 : -1;
      const S = r.i < 7 ? { x: sg * 6, y: yS0 - 14 - (yS1 - yS0 + 14) * -r.i / 7, z: zS } : { x: sg * 16, y: yS1 + 4, z: zS - 3 };
      const M = { x: (E.x + S.x) / 2, y: (E.y + S.y) / 2 + (r.i < 7 ? 2 : 10), z: (E.z + S.z) / 2 + 6 };
      tube([E, M, S], 3, 0.65, r.part);
    }
    const T1y = sk.verts[7 + 1].y;
    for (const s of [-1, 1]) {
      tube([{ x: s * 9, y: yS0 + 6, z: zS - 2 }, { x: s * 70, y: yS0 + 14, z: zS - 8 }, { x: s * 138, y: yS0 + 10, z: SZ + 55 }, { x: s * 178, y: yS0 + 14, z: SZ + 18 }], 4.6, 0.85, PART_DECO);
      const sc = [{ x: s * 62, y: T1y + 6, z: SZ - 34 }, { x: s * 158, y: T1y - 4, z: SZ - 14 }, { x: s * 112, y: T1y - 150, z: SZ - 30 }, { x: s * 64, y: T1y + 4, z: SZ - 34 }];
      for (let k = 0; k < 3; k++) tube([sc[k], sc[k + 1]], 1.5, 0.35, PART_DECO);
      tube([{ x: s * 66, y: T1y - 22, z: SZ - 36 }, { x: s * 168, y: T1y - 2, z: SZ - 8 }], 2, 0.35, PART_DECO);   // spine of the scapula
    }
    // spinal cord: a single bundle from the brainstem down to the bottom of the canal
    {
      const pts = [{ x: 0, y: -28, z: -36 }, { x: 0, y: -52, z: -40 }];
      for (let y = sk.C_TOP; y > sk.L_BOT + 6; y -= 14) pts.push({ x: 0, y, z: spineZ(y, sk) });
      pts.push({ x: 0, y: sk.L_BOT - 14, z: spineZ(sk.L_BOT, sk) - 2 });
      tube(pts, 3.6, 1, PART_DECO);
    }
    // bundles: each bone is a twisted rope of glowing strands, frayed at the ends
    const P = floats(), D = floats(), A = floats(), SP = floats(), SA = floats();
    const up = new THREE.Vector3(0, 1, 0), perp = new THREE.Vector3(), n1 = new THREE.Vector3(), n2 = new THREE.Vector3();
    const p = new THREE.Vector3(), tan = new THREE.Vector3(), d = new THREE.Vector3(), prev = new THREE.Vector3(), prevD = new THREE.Vector3();
    const perpOf = (t) => { perp.crossVectors(t, up); if (perp.lengthSq() < 0.01) perp.set(1, 0, 0); return perp.normalize(); };
    const push = (q, s, ph, br, part, dir) => { P.p3(q.x, q.y, q.z); D.p3(dir.x, dir.y, dir.z); A.p4(s, ph, br, part); };
    const strand = (t, r0, a0, tw, ph, br, u0, u1, drift) => {
      const S = Math.max(6, Math.ceil(t.len * (u1 - u0) / (lite ? 6 : 3)));   // compact: step twice as long
      let has = false, prevS = 0, prevB = 0;
      for (let s = 0; s <= S; s++) {
        const u = u0 + (u1 - u0) * s / S, uc = Math.min(1, Math.max(0, u));
        t.curve.getPointAt(uc, p); t.curve.getTangentAt(uc, tan);
        p.addScaledVector(tan, (u - uc) * t.len);
        n1.copy(perpOf(tan)); n2.crossVectors(tan, n1);
        const fray = Math.max(0, 1 - u / 0.12) ** 2 + Math.max(0, (u - 0.88) / 0.12) ** 2;
        const ang = a0 + tw * u * t.len, rad = r0 + drift.a * bump(u, drift.c, drift.w) + fray * drift.f;
        d.copy(n1).multiplyScalar(Math.cos(ang)).addScaledVector(n2, Math.sin(ang));
        p.addScaledVector(d, rad);
        const b = br * (1 - 0.65 * Math.min(1, fray));
        if (has) { push(prev, prevS, ph, prevB, t.part, prevD); push(p, u * t.len, ph, b, t.part, d); }
        if (R() < (lite ? 0.07 : 0.035)) { SP.p3(p.x, p.y, p.z); SA.p3(R() * 6.28, b, t.part); }
        prev.copy(p); prevD.copy(d); prevS = u * t.len; prevB = b; has = true;
      }
    };
    for (const t of tubes) {
      const K0 = t.r < 2.5 ? 6 : Math.round(Math.min(30, Math.max(12, t.r * 3.4))), K = lite ? Math.ceil(K0 / 3) : K0;
      for (let k = 0; k < K; k++) {
        const r0 = t.r * Math.sqrt(R()) * 0.85, core = 1 - r0 / t.r;
        strand(t, r0, R() * 6.28, (R() < 0.5 ? -1 : 1) * (0.015 + R() * 0.03), R() * 6.28,
          (0.12 + core * 0.3) * (0.6 + R() * 0.4) * t.w * (lite ? 2 : 1), -R() * 0.06, 1 + R() * 0.06,
          { a: R() < 0.3 ? t.r * (0.8 + R() * 1.4) : 0, c: R(), w: 0.05 + R() * 0.08, f: t.r * (1.2 + R() * 2.8) });
      }
    }
    // web bridges between neighboring ribs
    const zf = new THREE.Vector3(0, 0, 1), mid = new THREE.Vector3(), bz = new THREE.QuadraticBezierCurve3(new THREE.Vector3(), mid, new THREE.Vector3());
    for (let i = 0; i < 11; i++) for (const s of [0, 1]) for (let k = 0, m = (lite ? 1 : 2) + (R() * 3 | 0); k < m; k++) {
      const u = 0.15 + R() * 0.75;
      ribCurves[i][s].getPointAt(u, bz.v0); ribCurves[i + 1][s].getPointAt(Math.min(1, Math.max(0, u + (R() - 0.5) * 0.2)), bz.v2);
      mid.copy(bz.v0).lerp(bz.v2, 0.5).add(new THREE.Vector3((R() - 0.5) * 10, (R() - 0.5) * 6, (R() - 0.5) * 10));
      const pts = bz.getPoints(10), w = 0.06 + R() * 0.08, ph = R() * 6.28;
      for (let q = 1; q < pts.length; q++) { push(pts[q - 1], q * 4, ph, w, sk.ribs[i + 1].part, zf); push(pts[q], q * 4 + 4, ph, w, sk.ribs[i + 1].part, zf); }
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(P.done(), 3)); g.setAttribute('aDir', new THREE.BufferAttribute(D.done(), 3));
    g.setAttribute('aA', new THREE.BufferAttribute(A.done(), 4));
    fibres = new THREE.LineSegments(releaseAfterUpload(g), fiberMat); fibres.frustumCulled = false; root.add(fibres);
    const sg = new THREE.BufferGeometry();
    sg.setAttribute('position', new THREE.BufferAttribute(SP.done(), 3)); sg.setAttribute('aS', new THREE.BufferAttribute(SA.done(), 3));
    sparks = new THREE.Points(releaseAfterUpload(sg), sparkMat); sparks.frustumCulled = false; root.add(sparks);
    // nerve rays of the lumbar projects
    const RP = floats(), RA = floats();
    sk.rays.forEach((ray, i) => rayCurves[i].forEach((cv) => {
      const pts = cv.getSpacedPoints(24);
      for (let k = 1; k < pts.length; k++) { const b = 1 - k / 30; RP.p3(pts[k - 1].x, pts[k - 1].y, pts[k - 1].z); RP.p3(pts[k].x, pts[k].y, pts[k].z); RA.p4(b, ray.part, b, ray.part); }
    }));
    const rg = new THREE.BufferGeometry();
    rg.setAttribute('position', new THREE.BufferAttribute(RP.done(), 3)); rg.setAttribute('aR', new THREE.BufferAttribute(RA.done(), 2));
    rays = new THREE.LineSegments(rg, rayMat); rays.frustumCulled = false; root.add(rays);
    vertexCount = g.attributes.position.count + sg.attributes.position.count + rg.attributes.position.count + placeHeart(sk);
    return true;
  }

  /** Brightness of each part according to the number of projects (vertebrae and ribs without a project: unlit). */
  function setParts(sk) {
    for (const v of sk.verts) parts[v.part].x = v.kind === 'C' ? CERVICAL : v.project >= 0 ? 1 : VERT_OFF;
    for (let i = sk.verts.length; i < sk.ribs[0].part; i++) parts[i].x = 0;
    for (const r of sk.ribs) parts[r.part].x = r.project >= 0 ? 1 : DIM;
    parts[PART_DECO].x = 1;
  }
  /** Flash of a part (vertebra, rib pair) in the event's color. */
  function flash(part, color, amount = 1) {
    if (!(part >= 0 && part < PARTS)) return;
    partFlash[part] = Math.max(partFlash[part], amount);
    if (color) fiberU.uFlash.value.copy(color);
  }
  /** Hover: a project's parts (vertebra + ribs) slightly brighter. */
  function hover(list) { for (const P of parts) P.z = 0; for (const i of list || []) if (i >= 0 && i < PARTS) parts[i].z = 1; }

  /** Position of a bead (slot `slot` of project p); null if the project has no vertebra. */
  function beadPosition(anchor, slot, out) {
    const u = beadU(slot), side = beadSide(slot);
    if (anchor.kind === 'T') {
      ribCurves[anchor.rib.i][side].getPointAt(u, out);
      const ox = out.x, oz = out.z - anchor.rib.zc, l = Math.hypot(ox, oz) || 1;
      return out.set(out.x + ox / l * 5, out.y, out.z + oz / l * 5);
    }
    return rayCurves[anchor.ray.i][side].getPointAt(u, out);
  }
  /** Path along the rib (or ray) to the slot, for a pulse. */
  function beadPath(anchor, slot) {
    const u = beadU(slot), side = beadSide(slot), cv = anchor.kind === 'T' ? ribCurves[anchor.rib.i][side] : rayCurves[anchor.ray.i][side];
    const pts = []; for (let k = 0.02; k < u; k += 0.05) pts.push(cv.getPointAt(k));
    return pts;
  }
  /** Hover points of a project: 10 per rib (or ray). */
  function pickPoints(anchor) {
    const cvs = anchor.kind === 'T' ? ribCurves[anchor.rib.i] : rayCurves[anchor.ray.i], out = [];
    for (const cv of cvs) for (let k = 1; k <= 10; k++) out.push(cv.getPointAt(k / 10));
    return out;
  }
  const labelAnchor = (anchor) => (anchor.kind === 'T' ? ribCurves[anchor.rib.i][1] : rayCurves[anchor.ray.i][1]).getPointAt(0.55);

  // ------------------------------------------------------------------ machine-heart: black carbon, red seams, pistons, ringed vessels
  const machU = { uTime: { value: 0 }, uA: { value: 0 }, uV: { value: 0 }, uAct: { value: 0 }, uBeat: { value: 0 } };
  const heart = new THREE.Group();
  heart.rotation.set(-0.35, 0.25, 0.42);   // base at upper right, tip pointing down, on the body's left and toward the front
  root.add(heart);
  const machGeos = [], machMats = [];
  const carbon = (part, seamU, seamV, weave) => { const m = new THREE.ShaderMaterial({
    uniforms: Object.assign({ uPart: { value: part }, uSeam: { value: new THREE.Vector2(seamU, seamV) }, uWeave: { value: new THREE.Vector2(weave[0], weave[1]) } }, machU), toneMapped: false,
    vertexShader: `uniform float uA; uniform float uV; uniform float uPart; varying vec3 vN; varying vec3 vV; varying vec2 vUv;
      void main(){ vec3 p=position;
        if(uPart<.5){ p.xz*=1.-.08*uV; p.y*=1.-.05*uV; } else if(uPart<1.5){ p*=1.-.07*uA; }
        vec4 mv=modelViewMatrix*vec4(p,1.); vN=normalize(normalMatrix*normal); vV=normalize(-mv.xyz); vUv=uv; gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `uniform float uTime; uniform float uAct; uniform float uBeat; uniform float uPart; uniform vec2 uSeam; uniform vec2 uWeave;
      varying vec3 vN; varying vec3 vV; varying vec2 vUv;
      void main(){ vec3 n=normalize(vN); vec3 v=normalize(vV); vec3 L=normalize(vec3(.35,.7,.6)); vec3 h=normalize(L+v);
        float lam=max(dot(n,L),0.); float spec=pow(max(dot(n,h),0.),uPart>2.5?70.:55.); float fr=pow(1.-abs(dot(n,v)),3.);
        vec3 base;
        if(uPart>2.5){ base=vec3(.03,.03,.035)*(.4+.9*lam)+vec3(.8,.82,.9)*spec*.7; }
        else { vec2 g=vUv*uWeave; float cell=mod(floor(g.x)+floor(g.y),2.); float f=cell>.5?fract(g.x):fract(g.y);
          float tw=.55+.45*sin(f*3.1416); base=vec3(.006,.0065,.008)*(.4+.9*lam)*tw+vec3(.5,.55,.65)*spec*(.15+.3*tw)+vec3(.02,.022,.028)*tw*fr; }
        float seam=0.;
        if(uSeam.x>0.){ float x=vUv.x*uSeam.x+vUv.y*.9; float dx=min(fract(x),1.-fract(x)); seam=max(seam,smoothstep(.022,0.,dx)); }
        if(uSeam.y>0.){ float y=vUv.y*uSeam.y; float dy=min(fract(y),1.-fract(y)); seam=max(seam,smoothstep(.03,0.,dy)); }
        float wave=.55+.45*sin(vUv.y*14.-uTime*5.)*uBeat+.5*uBeat;
        vec3 red=vec3(1.,.07,.12);
        gl_FragColor=vec4(base*(1.-seam*.8)+red*seam*(.35+.55*wave+uAct*.3)+red*fr*(.06+.12*uBeat),1.); }` }); machMats.push(m); return m; };
  const mesh = (geo, mat) => { machGeos.push(geo); const o = new THREE.Mesh(geo, mat); o.frustumCulled = false; o.renderOrder = 6; heart.add(o); return o; };
  const Q = lite ? 0.5 : 1, seg = (n) => Math.max(6, Math.round(n * Q));
  const HV = 46, R0 = 25, vr = (t) => R0 * Math.pow(Math.max(0, 1 - Math.pow(t, 1.7)), 0.55);
  {
    // ventricles: around the anatomical cone, base closed by a dome
    const prof = [new THREE.Vector2(0.01, 5), new THREE.Vector2(R0 * 0.55, 4), new THREE.Vector2(R0 * 0.9, 1.5)];
    for (let s = 1; s <= 30; s++) prof.push(new THREE.Vector2(Math.max(0.01, vr(s / 30)), -s / 30 * HV));
    const vent = mesh(new THREE.LatheGeometry(prof, seg(64)), carbon(0, 7, 4, [64, 36])); vent.scale.set(1.08, 1, 0.86); vent.rotation.y = 0.4;
    // atria
    for (const [c, r] of [[[-13, 8, 4], [12, 10, 11]], [[11, 10, -9], [11, 9, 10]]]) { const m = mesh(new THREE.SphereGeometry(1, seg(40), seg(28)), carbon(1, 5, 3, [40, 24])); m.position.set(...c); m.scale.set(...r); }
  }
  const steel = carbon(3, 0, 0, [1, 1]);
  const vessels = [];
  const vessel = (pts, r) => {
    const curve = new THREE.CatmullRomCurve3(pts.map((p) => new THREE.Vector3(...p)), false, 'centripetal'); curve.r = r; vessels.push(curve);
    mesh(new THREE.TubeGeometry(curve, seg(48), r, seg(20), false), carbon(2, 0, Math.round(curve.getLength() / 7), [8, 60]));
    for (const u of [0.02, 1]) { const ring = mesh(new THREE.TorusGeometry(r * 1.12, r * 0.22, seg(10), seg(28)), steel); ring.position.copy(curve.getPointAt(u)); ring.lookAt(ring.position.clone().add(curve.getTangentAt(u))); }
  };
  vessel([[3, 2, 2], [1, 22, 4], [4, 36, -2], [12, 38, -14], [16, 26, -24], [16, 6, -30]], 5.5);   // aorta and arch
  vessel([[6, 0, 16], [0, 16, 18], [-2, 24, 14]], 4.6);                                           // pulmonary trunk
  vessel([[-2, 24, 14], [14, 30, 6], [28, 26, -6]], 3); vessel([[-2, 24, 14], [-16, 30, 8], [-30, 26, -4]], 3);
  vessel([[-17, 42, -2], [-17, 26, 0], [-15, 14, 2]], 3.6);                                       // superior vena cava
  vessel([[-15, -2, -2], [-16, -22, -6], [-17, -36, -8]], 4);                                     // inferior vena cava
  { const valve = mesh(new THREE.TorusGeometry(7.4, 1.3, seg(12), seg(36)), steel); valve.position.set(16, 6, -30); valve.rotation.x = Math.PI / 2; }
  // pistons: cylinder + chrome rod along the ventricles (the rod follows the beat)
  const pistons = [];
  for (const [a0, b0] of [[[-22, 4, 8], [-20, -26, 12]], [[22, 2, -4], [17, -28, 4]]]) {
    const a = new THREE.Vector3(...a0), dir = new THREE.Vector3(...b0).sub(a), len = dir.length(); dir.normalize();
    const q = new THREE.Quaternion().setFromUnitVectors(new THREE.Vector3(0, 1, 0), dir);
    const cyl = mesh(new THREE.CylinderGeometry(2.6, 2.6, len * 0.55, seg(18)), carbon(2, 0, 3, [10, 10])); cyl.quaternion.copy(q); cyl.position.copy(a).addScaledVector(dir, len * 0.275);
    const rod = mesh(new THREE.CylinderGeometry(1.1, 1.1, len * 0.6, seg(12)), steel); rod.quaternion.copy(q);
    const foot = mesh(new THREE.SphereGeometry(2.2, seg(14), seg(10)), steel);
    pistons.push({ a, dir, len, rod, foot });
  }
  // rivets at the seam crossings
  {
    const pts = [];
    for (let j = 1; j < 4; j++) for (let i = 0; i < 7; i++) { const t = j / 4, ang = (i / 7) * 6.283 - t * 0.9 * 6.283 / 7 + 0.4, r = vr(t) + 0.6; pts.push([Math.cos(ang) * r * 1.08, -t * HV, -Math.sin(ang) * r * 0.86]); }
    const geo = new THREE.SphereGeometry(1.1, 10, 8); machGeos.push(geo);
    const bm = new THREE.InstancedMesh(geo, steel, pts.length), M = new THREE.Matrix4();
    pts.forEach((p, i) => { M.makeTranslation(...p); bm.setMatrixAt(i, M); }); bm.frustumCulled = false; bm.renderOrder = 6; heart.add(bm);
  }
  // filaments: leave the arteries, fray and plug into the cord (red at the heart, cyan at the cord); rebuilt with the skeleton
  const filMat = new THREE.ShaderMaterial({ uniforms: machU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, toneMapped: false,
    vertexShader: `attribute vec2 aT; attribute vec3 aCol; varying vec3 vC; varying float vT; varying float vPh; void main(){ vC=aCol; vT=aT.x; vPh=aT.y; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`,
    fragmentShader: `uniform float uTime; uniform float uBeat; uniform float uAct; varying vec3 vC; varying float vT; varying float vPh;
      void main(){ float pulse=pow(max(0.,sin(vT*9.-uTime*3.5+vPh)),12.); float a=.45+.2*uBeat+pulse*(1.2+uAct*.6); gl_FragColor=vec4(vC*a,1.); }` });
  let filaments = null;
  function buildFilaments(sk) {
    if (filaments) { heart.remove(filaments); filaments.geometry.dispose(); }
    heart.updateMatrix(); const inv = heart.matrix.clone().invert();
    const R = rng(4242), V = (x, y, z) => new THREE.Vector3(x, y, z), F = floats(), T = floats(), C = floats();
    const red = new THREE.Color('#ff2a3a'), cyan = new THREE.Color('#38e8ff'), cc = new THREE.Color();
    const cTop = sk.C_TOP, cBot = sk.T_BOT, hy = sk.heart.y;
    for (const cv of vessels) for (const u of [0.35, 0.6, 0.85, 1]) {
      const src = cv.getPointAt(u), n = (lite ? 2 : 4) + Math.floor(R() * (lite ? 2 : 4));
      for (let i = 0; i < n; i++) {
        const wy = Math.max(cBot + 20, Math.min(cTop - 6, hy + (R() - 0.3) * 150));
        const to = V((R() - 0.5) * 4, wy, spineZ(wy, sk) + (R() - 0.5) * 4).applyMatrix4(inv);
        const a = src.clone().add(V((R() - 0.5) * cv.r * 1.6, (R() - 0.5) * cv.r * 1.6, (R() - 0.5) * cv.r * 1.6));
        const mid = a.clone().lerp(to, 0.5).add(V((R() - 0.5) * 30, (R() - 0.5) * 20 + 8, (R() - 0.5) * 30));
        const pts = new THREE.CatmullRomCurve3([a, a.clone().lerp(mid, 0.4).add(V((R() - 0.5) * 8, (R() - 0.5) * 8, (R() - 0.5) * 8)), mid, to]).getPoints(lite ? 14 : 28);
        const ph = R() * 6.28, br = 0.5 + R() * 0.6;
        for (let k = 1; k < pts.length; k++) for (const j of [k - 1, k]) {
          const u2 = j / (pts.length - 1); F.p3(pts[j].x, pts[j].y, pts[j].z); T.p3(u2, ph, 0);
          cc.copy(red).lerp(cyan, Math.pow(Math.max(0, u2 - 0.75) / 0.25, 1.5)).multiplyScalar(br); C.p3(cc.r, cc.g, cc.b);
        }
      }
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(F.done(), 3)); g.setAttribute('aT', new THREE.BufferAttribute(T.done().filter((_, i) => i % 3 !== 2), 2)); g.setAttribute('aCol', new THREE.BufferAttribute(C.done(), 3));
    filaments = new THREE.LineSegments(releaseAfterUpload(g), filMat); filaments.frustumCulled = false; filaments.renderOrder = 7; heart.add(filaments);
    return g.attributes.position.count;
  }
  function placeHeart(sk) { heart.position.set(sk.heart.x, sk.heart.y + 14, sk.heart.z); return buildFilaments(sk); }
  const machVertices = () => machGeos.reduce((n, g) => n + g.attributes.position.count, 0);

  // ------------------------------------------------------------------ Claude's spot: the mascot (if any), at the base of the brain, with its halo (CLAUDE.md loaded)
  const CLAUDE_BASE = new THREE.Vector3(0, -70, -28);
  const glowSprite = (color, opacity, scale) => { const s = new THREE.Sprite(new THREE.SpriteMaterial({ map: glowMap, color, transparent: true, opacity, blending: THREE.AdditiveBlending, depthWrite: false })); s.scale.setScalar(scale); return s; };
  let mascot = createMascot(THREE, initialMascot, { scale: CLAUDE_SCALE * 0.72 }); mascot.object3d.position.copy(CLAUDE_BASE); root.add(mascot.object3d);
  /** Swaps the mascot live (MascotDto or null = nothing drawn). */
  function setMascot(spec) {
    root.remove(mascot.object3d); mascot.dispose();
    mascot = createMascot(THREE, spec ?? null, { scale: CLAUDE_SCALE * 0.72 });
    mascot.object3d.position.copy(CLAUDE_BASE); root.add(mascot.object3d);
  }
  const halo = glowSprite('#ff6a4a', 0, CLAUDE_SCALE * 0.9); halo.renderOrder = 2; halo.position.copy(CLAUDE_BASE); root.add(halo);
  const claudeGlow = glowSprite(MASCOT_GLOW, 0.08, CLAUDE_SCALE * 1.4); claudeGlow.position.copy(CLAUDE_BASE); root.add(claudeGlow);
  halo.visible = claudeGlow.visible = mascot.drawn;
  let beatPh = 0, haloFlash = 0;
  const haloBase = new THREE.Color('#ff6a4a'), haloCol = new THREE.Color();
  /** Glow of Claude's halo (CLAUDE.md loaded: semantics of the former collar). */
  function flashHalo(color) { haloFlash = 1; haloCol.copy(color || haloBase); }

  // ------------------------------------------------------------------ loop
  function update(dt, t, activity) {
    fiberU.uTime.value = t;
    let busy = false;
    for (let i = 0; i < PARTS; i++) {
      if (partFlash[i] > 0) { partFlash[i] = Math.max(0, partFlash[i] - dt * 1.1); busy = true; }
      parts[i].y = partFlash[i];
    }
    // "lub-dub" heartbeat ~64 bpm, faster for a while after activity
    beatPh += dt * (64 + Math.min(1.5, activity) * 50) / 60;
    const p = beatPh % 1, b = bump(p, 0.06, 0.035) + 0.6 * bump(p, 0.24, 0.035), act = Math.min(1, activity);
    const uA = bump(p, 0.02, 0.03) + 0.4 * bump(p, 0.2, 0.03), uV = bump(p, 0.08, 0.035) + 0.6 * bump(p, 0.26, 0.035);
    machU.uTime.value = t; machU.uAct.value = act; machU.uBeat.value = b; machU.uA.value = uA; machU.uV.value = uV;
    for (const P of pistons) { const ext = P.len * (0.62 + 0.12 * uV); P.rod.position.copy(P.a).addScaledVector(P.dir, ext - P.len * 0.3); P.foot.position.copy(P.a).addScaledVector(P.dir, ext); }
    mascot.update(dt, act);
    halo.visible = claudeGlow.visible = mascot.drawn;   // nothing drawn (none, invalid, failed image): no halo
    haloFlash = Math.max(0, haloFlash - dt * 0.8);
    halo.scale.setScalar(CLAUDE_SCALE * (0.75 + 0.35 * b + haloFlash * 0.6)); halo.material.opacity = 0.03 + 0.06 * b + act * 0.05 + haloFlash * 0.4;
    halo.material.color.copy(haloBase).lerp(haloCol, haloFlash);
    claudeGlow.material.opacity = 0.05 + 0.06 * b + act * 0.08;
    return busy || haloFlash > 0;
  }

  function dispose() {
    for (const o of [fibres, sparks, rays]) if (o) o.geometry.dispose();
    if (filaments) filaments.geometry.dispose();
    for (const m of [fiberMat, sparkMat, rayMat, filMat, ...machMats, halo.material, claudeGlow.material]) m.dispose();
    for (const g of machGeos) g.dispose();
    mascot.dispose();
  }

  return {
    object3d: root, heart, claude: CLAUDE_BASE, hop: () => mascot.hop(), setMascot, build, setParts, flash, hover, flashHalo, beadPosition, beadPath, pickPoints, labelAnchor, update, dispose,
    get vertexCount() { return vertexCount + machVertices(); },
  };
}
