// Neural Core style brain decor: floating dust, point shell, neural web, lightning,
// brainstem glow, and the antimatter orb at the hub (root of the code tree).
// Copied from the original mockup, itself copied from Neural Core
// (read-only copy, never imported). Everything is static; animation goes through uniforms.
//
//   const B = createBrainDeco(THREE, { glowMap, pxRatio });  scene.add(B.object3d);
//   B.flashHub(color) ; B.update(dt, t, act) -> busy? ; B.dispose()
import { BRAIN_C, BRAIN_HUB, STEM, brainSurface } from './brain-layout.js';
import { releaseAfterUpload } from './body.js';

function rng(a) { return () => { a |= 0; a = (a + 0x6d2b79f5) | 0; let t = Math.imul(a ^ (a >>> 15), 1 | a); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }

export function createBrainDeco(THREE, { glowMap, withDust = true, lite = false }) {   // lite: compact view, about a quarter of the points
  const root = new THREE.Group();
  const geos = [], mats = [];
  const R = rng(1234567);
  const add = (geo, mat, Kind) => { geos.push(geo); mats.push(mat); const o = new Kind(geo, mat); o.frustumCulled = false; root.add(o); return o; };
  const staticGeo = (attrs) => { const g = new THREE.BufferGeometry(); for (const [k, a, n] of attrs) g.setAttribute(k, new THREE.BufferAttribute(a, n)); return releaseAfterUpload(g); };
  const pointsMat = (size, opacity = 0.85) => new THREE.PointsMaterial({ size, vertexColors: true, map: glowMap, transparent: true, opacity, depthWrite: false, blending: THREE.AdditiveBlending });
  const C = new THREE.Vector3(BRAIN_C.x, BRAIN_C.y, BRAIN_C.z), HUB = new THREE.Vector3(BRAIN_HUB.x, BRAIN_HUB.y, BRAIN_HUB.z);
  const col = new THREE.Color(), d = new THREE.Vector3();

  // floating dust (NC)
  if (withDust) {
    const n = 1400, pos = new Float32Array(n * 3);
    for (let i = 0; i < n; i++) { const r = 300 + R() * 1200, t = R() * Math.PI * 2, y = (R() - 0.3) * 700; pos.set([Math.cos(t) * r, y, Math.sin(t) * r], i * 3); }
    add(staticGeo([['position', pos, 3]]), new THREE.PointsMaterial({ color: '#2a5f86', size: 1.6, map: glowMap, transparent: true, opacity: 0.5, depthWrite: false }), THREE.Points);
  }

  // shell of points on the brain surface
  const N = lite ? 4500 : 16000, p = new Float32Array(N * 3), c = new Float32Array(N * 3), pts = new Float32Array(N * 3);
  {
    const pal = ['#2f7dff', '#4fb8ff', '#8fd8ff', '#ffffff', '#3a6bff'].map((x) => new THREE.Color(x));
    for (let i = 0; i < N; i++) {
      d.set(R() * 2 - 1, R() * 2 - 1, R() * 2 - 1); if (d.lengthSq() > 1 || d.lengthSq() < 1e-4) { i--; continue; } d.normalize();
      const s = brainSurface(d.x, d.y, d.z); if (s < 5) { i--; continue; }
      const k = R() < 0.8 ? 0.96 + R() * 0.05 : 0.6 + R() * 0.35;
      const x = C.x + d.x * s * k, y = C.y + d.y * s * k, z = C.z + d.z * s * k;
      p[i * 3] = pts[i * 3] = x; p[i * 3 + 1] = pts[i * 3 + 1] = y; p[i * 3 + 2] = pts[i * 3 + 2] = z;
      col.copy(pal[Math.floor(R() * pal.length)]).multiplyScalar(0.14 + R() * 0.36); col.toArray(c, i * 3);
    }
    add(staticGeo([['position', p, 3], ['color', c, 3]]), pointsMat(lite ? 4.2 : 3.2), THREE.Points);
  }
  const at = (i, out) => out.set(pts[i * 3], pts[i * 3 + 1], pts[i * 3 + 2]);
  // neural web
  {
    const M = lite ? 1100 : 4200, lp = new Float32Array(M * 6), lc = new Float32Array(M * 6), a = new THREE.Vector3(), b = new THREE.Vector3(), q = new THREE.Vector3();
    for (let i = 0; i < M; i++) {
      at(Math.floor(R() * N), a); let found = false;
      for (let k = 0; k < 24; k++) { at(Math.floor(R() * N), q); const dd = a.distanceTo(q); if (dd > 6 && dd < 46) { b.copy(q); found = true; break; } }
      if (!found) b.copy(a).add(q.set(R() - 0.5, R() - 0.5, R() - 0.5).multiplyScalar(30));
      lp.set([a.x, a.y, a.z, b.x, b.y, b.z], i * 6);
      col.set('#5aa8ff').multiplyScalar(0.06 + R() * 0.18); lc.set([col.r, col.g, col.b, col.r, col.g, col.b], i * 6);
    }
    add(staticGeo([['position', lp, 3], ['color', lc, 3]]), new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.9, depthWrite: false, blending: THREE.AdditiveBlending }), THREE.LineSegments);
  }
  // flickering lightning: 40 merged lines, opacity computed in the shader (phase, per-line speed)
  const fibU = { uTime: { value: 0 }, uAct: { value: 0 } };
  {
    const F = lite ? 24 : 40, S = 6, lp = new Float32Array(F * S * 6), la = new Float32Array(F * S * 4), a = new THREE.Vector3(), b = new THREE.Vector3();
    let o = 0;
    for (let k = 0; k < F; k++) {
      at(Math.floor(R() * N), a); const ph = R() * 10, sp = 0.3 + R() * 0.8;
      for (let s = 0; s < S; s++) {
        b.copy(a).add(d.set(R() - 0.5, R() - 0.5, R() - 0.5).multiplyScalar(40)); d.copy(b).sub(C).normalize();
        b.copy(C).addScaledVector(d, brainSurface(d.x, d.y, d.z) * 0.97);
        lp.set([a.x, a.y, a.z, b.x, b.y, b.z], o * 6); la.set([ph, sp, ph, sp], o * 4); o++;
        a.copy(b);
      }
    }
    add(staticGeo([['position', lp, 3], ['aF', la, 2]]), new THREE.ShaderMaterial({ uniforms: fibU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
      vertexShader: `uniform float uTime; uniform float uAct; attribute vec2 aF; varying float vO;
        void main(){ float v=sin(uTime*aF.y*3.+aF.x); vO=max(0.,v-.8)*2.5*(.5+uAct*.7); gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`,
      fragmentShader: `varying float vO; void main(){ if(vO<=0.) discard; gl_FragColor=vec4(vec3(.52,.79,1.)*vO,1.); }` }), THREE.LineSegments);
  }
  // brainstem glow (from the agent to the hub)
  {
    const S = lite ? 300 : 700, sp = new Float32Array(S * 3), sc = new Float32Array(S * 3), base = new THREE.Vector3(), st = new THREE.Vector3(STEM.x, STEM.y, STEM.z);
    for (let i = 0; i < S; i++) {
      const t = R(); base.copy(st).lerp(HUB, t); const rr = (7 + 10 * t) * Math.sqrt(R()), an = R() * Math.PI * 2;
      sp.set([base.x + Math.cos(an) * rr, base.y, base.z + Math.sin(an) * rr * 0.9], i * 3);
      col.set(R() < 0.2 ? '#ffffff' : '#4fb8ff').multiplyScalar(0.15 + R() * 0.25); col.toArray(sc, i * 3);
    }
    add(staticGeo([['position', sp, 3], ['color', sc, 3]]), pointsMat(2.6, 0.9), THREE.Points);
  }
  const sprite = (color, opacity, scale) => { const m = new THREE.SpriteMaterial({ map: glowMap, color, transparent: true, opacity, blending: THREE.AdditiveBlending, depthWrite: false }); mats.push(m); const s = new THREE.Sprite(m); s.scale.setScalar(scale); return s; };
  const aura = sprite('#1d5cff', 0.03, 1); aura.position.copy(C); aura.scale.set(700, 520, 1); root.add(aura);

  // antimatter orb at the hub (scale 0.55)
  const anti = new THREE.Group(); anti.position.copy(HUB); anti.scale.setScalar(0.55); root.add(anti);
  const antiU = { uTime: { value: 0 }, uAct: { value: 0 } };
  const shade = new THREE.SpriteMaterial({ map: glowMap, color: 0x000000, transparent: true, opacity: 0.75, depthWrite: false }); mats.push(shade);
  const antiShade = new THREE.Sprite(shade); antiShade.scale.setScalar(80); antiShade.renderOrder = 5; anti.add(antiShade);
  const voidGeo = new THREE.SphereGeometry(15, lite ? 20 : 32, lite ? 14 : 24), voidMat = new THREE.MeshBasicMaterial({ color: 0x000000, transparent: true, opacity: 0.96, depthWrite: false });
  const antiVoid = new THREE.Mesh(voidGeo, voidMat); antiVoid.renderOrder = 6; anti.add(antiVoid); geos.push(voidGeo); mats.push(voidMat);
  const rimGeo = new THREE.SphereGeometry(16, lite ? 32 : 48, lite ? 20 : 32), rimMat = new THREE.ShaderMaterial({ transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, uniforms: antiU,
    vertexShader: 'varying vec3 vN; varying vec3 vV; varying vec3 vP; void main(){ vec4 mv=modelViewMatrix*vec4(position,1.); vN=normalize(normalMatrix*normal); vV=normalize(-mv.xyz); vP=position; gl_Position=projectionMatrix*mv; }',
    fragmentShader: 'uniform float uTime; uniform float uAct; varying vec3 vN; varying vec3 vV; varying vec3 vP; void main(){ float f=pow(1.-abs(dot(vN,vV)),2.2); float sw=.5+.5*sin(atan(vP.z,vP.x)*5.+vP.y*.45-uTime*3.); vec3 c=mix(vec3(.5,.1,1.),vec3(1.,.2,.65),sw); gl_FragColor=vec4(c*f*(1.5+uAct*0.6),f); }' });
  const antiRim = new THREE.Mesh(rimGeo, rimMat); antiRim.renderOrder = 7; anti.add(antiRim); geos.push(rimGeo); mats.push(rimMat);
  {
    const AN = lite ? 300 : 600, ap = new Float32Array(AN * 3), as = new Float32Array(AN), v = new THREE.Vector3();
    for (let i = 0; i < AN; i++) { v.set(R() - 0.5, (R() - 0.5) * 0.7, R() - 0.5).normalize(); ap.set([v.x, v.y, v.z], i * 3); as[i] = R(); }
    const g = staticGeo([['position', ap, 3], ['aSeed', as, 1]]);
    const m = new THREE.ShaderMaterial({ transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, uniforms: antiU,
      vertexShader: 'uniform float uTime; uniform float uAct; attribute float aSeed; varying float vK; void main(){ float k=fract(uTime*(.3+uAct*.4)+aSeed); float r=mix(40.,5.,k*k); float a=k*7.+aSeed*30.; float c=cos(a), s=sin(a); vec3 q=vec3(c*position.x-s*position.z, position.y*(1.-k*.6), s*position.x+c*position.z)*r; vK=k; vec4 mv=modelViewMatrix*vec4(q,1.); gl_PointSize=(1.5+(1.-k)*2.5)*(300./-mv.z); gl_Position=projectionMatrix*mv; }',
      fragmentShader: 'varying float vK; void main(){ float d=length(gl_PointCoord-.5); if(d>.5) discard; vec3 c=mix(vec3(.55,.15,1.),vec3(1.,.85,1.),vK*vK); gl_FragColor=vec4(c,(1.-d*2.)*sin(vK*3.1416)*.9); }' });
    geos.push(g); mats.push(m);
    const pp = new THREE.Points(g, m); pp.renderOrder = 8; pp.frustumCulled = false; anti.add(pp);
  }
  const hubGlow = sprite('#7fd0ff', 0.3, 26); hubGlow.position.copy(HUB); root.add(hubGlow);
  let hubFlash = 0;
  const hubBase = new THREE.Color('#7fd0ff'), hubCol = new THREE.Color('#7fd0ff');
  /** The orb lights up (a pulse arrives: optic nerve, code activity). */
  function flashHub(color, amount = 0.6) { hubFlash = Math.min(1, hubFlash + amount); hubCol.copy(color); }

  function update(dt, t, act) {
    antiU.uTime.value = t; antiU.uAct.value = act; antiRim.rotation.y += dt * 0.6;
    fibU.uTime.value = t; fibU.uAct.value = act;
    hubFlash *= Math.exp(-dt * 3); if (hubFlash < 0.01) hubFlash = 0;
    hubGlow.material.color.copy(hubBase).lerp(hubCol, Math.min(1, hubFlash));
    hubGlow.material.opacity = 0.15 + hubFlash * 0.3; hubGlow.scale.setScalar(24 + hubFlash * 10);
    return hubFlash > 0;
  }
  function dispose() { for (const g of geos) g.dispose(); for (const m of mats) m.dispose(); }
  const vertexCount = () => geos.reduce((s, g) => s + (g.attributes.position?.count || 0), 0);
  return { object3d: root, flashHub, update, dispose, vertexCount };
}
