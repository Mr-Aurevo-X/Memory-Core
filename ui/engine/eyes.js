// Two stringy eyes (iris of radiating strands, fiber shell, frayed fibers floating in space)
// and the fibrous optic nerves: back of each eye -> chiasm -> tracts plugged into the central orb.
// Copied from the original mockup (eyes style 5), never imported.
//
//   const E = createEyes(THREE, { hub });  scene.add(E.object3d);
//   E.update(dt, t); E.activity(color); E.pulse(); E.opticPaths -> paths for pulses ; E.dispose()
// Both eyes share the same geometry and material (same seed, same color): a single set of buffers.

export const EYE_R = 27;                    // ~50 px diameter at 800x600
export const EYE_X = 40, EYE_Y = 24;        // spacing 0.4 x width; 35% of the height from the bottom
export const EYE_Z = 83 + EYE_R * 0.65;     // sunk 35% of the radius into the front surface (sockets)
const EYE_IDLE = '#ff1a1a';
const EYE_ACTIVE_DIM = 0.38;
const OPTIC_BRIGHT = 0.4;
const ORB_COLOR = '#c45cff';
const BLEND_S = 0.1;                         // time constant of the color fade (~300 ms)
const BACK_TO_IDLE_MS = 4000;

function rng(a) { return () => { a |= 0; a = (a + 0x6d2b79f5) | 0; let t = Math.imul(a ^ (a >>> 15), 1 | a); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }

/** Wandering gaze (±15° around the front). */
function lookAround(R) {
  let tx = 0, ty = 0, next = 0;
  return (look, dt) => {
    next -= dt;
    if (next <= 0) { tx = (R() - 0.5) * 0.5; ty = (R() - 0.5) * 0.52; next = 1.2 + R() * 3; }
    const k = 1 - Math.exp(-dt * 3.5);
    look.rotation.x += (tx - look.rotation.x) * k; look.rotation.y += (ty - look.rotation.y) * k;
  };
}

/** Geometries of a stringy eye (radius 1, looks toward +z). */
function fibrousGeometry(THREE, R, lite) {
  const IR0 = 0.16, IR1 = 0.64, domeZ = (r) => 0.79 + 0.11 * (1 - (r / IR1) ** 2);
  const mk = () => ({ P: [], A: [], B: [] });   // A = (t along, phase), B = (kind, brightness)
  const seg = (o, a, b, ta, tb, ph, kind, br) => { o.P.push(a.x, a.y, a.z, b.x, b.y, b.z); o.A.push(ta, ph, tb, ph); o.B.push(kind, br, kind, br); };
  const line = (o, pts, ph, kind, br) => { for (let k = 1; k < pts.length; k++) seg(o, pts[k - 1], pts[k], (k - 1) / (pts.length - 1), k / (pts.length - 1), ph, kind, br); };
  const inner = mk(), outer = mk(), dots = { P: [], A: [] };
  const V = (x, y, z) => new THREE.Vector3(x, y, z);
  for (let i = 0, nI = lite ? 150 : 360; i < nI; i++) {   // iris
    const a0 = R() * Math.PI * 2, curl = (R() - 0.5) * 0.9, end = IR1 * (0.86 + R() * 0.18), pts = [];
    for (let k = 0; k <= 10; k++) { const s = k / 10, r = IR0 + (end - IR0) * s, a = a0 + curl * s + Math.sin(s * 6 + a0) * 0.04; pts.push(V(Math.cos(a) * r, Math.sin(a) * r, domeZ(r))); }
    line(inner, pts, R() * 6.28, 0, 0.22 + R() * 0.3);
  }
  for (let m = 0; m < 12; m++) {   // shell bundles along the meridians
    const phi = m / 12 * Math.PI * 2 + R() * 0.2;
    for (let q = 0; q < 3; q++) {
      const pts = [], d = (R() - 0.5) * 0.06;
      for (let k = 0; k <= 24; k++) { const th = 0.78 + (Math.PI - 0.95) * k / 24, f = phi + d + Math.sin(k * 0.5 + q) * 0.02; pts.push(V(Math.sin(th) * Math.cos(f), Math.sin(th) * Math.sin(f), Math.cos(th)).multiplyScalar(1 + q * 0.006)); }
      line(inner, pts, R() * 6.28, 2, 0.12 + R() * 0.08);
    }
  }
  for (const th of [1.1, 1.57, 2.1]) for (let q = 0; q < 2; q++) {   // 3 latitude bundles
    const pts = [];
    for (let k = 0; k <= 48; k++) { const f = k / 48 * Math.PI * 2; pts.push(V(Math.sin(th + q * 0.02) * Math.cos(f), Math.sin(th + q * 0.02) * Math.sin(f), Math.cos(th + q * 0.02))); }
    line(inner, pts, R() * 6.28, 2, 0.1);
  }
  for (let i = 0, nF = lite ? 24 : 60; i < nF; i++) {   // frayed edge: free fibers drifting off into space
    const phi = R() * Math.PI * 2, th1 = 1.2 + R() * 1.3, r1 = 1.5 + R() * 0.9, curl = (R() - 0.5) * 1.6, pts = [], ph = R() * 6.28;
    for (let k = 0; k <= 22; k++) {
      const s = k / 22, th = 0.7 + (th1 - 0.7) * s, r = 1.0 + (r1 - 1.0) * s * s, f = phi + curl * s * s;
      pts.push(V(Math.sin(th) * Math.cos(f) * r, Math.sin(th) * Math.sin(f) * r, Math.cos(th) * r));
    }
    line(outer, pts, ph, 1, 0.25 + R() * 0.3);
    pts.forEach((p, k) => { dots.P.push(p.x, p.y, p.z); dots.A.push(k / 22, ph); });
  }
  const build = (o) => {
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.Float32BufferAttribute(o.P, 3));
    g.setAttribute('aA', new THREE.Float32BufferAttribute(o.A, 2));
    g.setAttribute('aB', new THREE.Float32BufferAttribute(o.B, 2));
    return g;
  };
  const dg = new THREE.BufferGeometry();
  dg.setAttribute('position', new THREE.Float32BufferAttribute(dots.P, 3));
  dg.setAttribute('aA', new THREE.Float32BufferAttribute(dots.A, 2));
  return { inner: build(inner), outer: build(outer), dots: dg, IR0, pupilZ: domeZ(0) };
}

export function createEyes(THREE, { hub, lite = false }) {   // lite: compact view (fewer fibers)
  const root = new THREE.Group();
  const geos = [], mats = [];
  const keep = (x, list) => { list.push(x); return x; };
  const R = rng(3 * 97 + 5);                      // seed from the mockup (seed 3, style 5)
  const G = fibrousGeometry(THREE, R, lite);
  geos.push(G.inner, G.outer, G.dots);
  const U = { uTime: { value: 0 }, uCol: { value: new THREE.Color(EYE_IDLE) }, uGlow: { value: 0 }, uDil: { value: 1 } };
  const VS = `uniform float uTime; uniform float uDil; attribute vec2 aA; attribute vec2 aB; varying float vB; varying float vT; varying float vK;
    void main(){ vec3 p=position; float t=aA.x, ph=aA.y; vT=t; vK=aB.x; vB=aB.y;
      if(aB.x<.5){ p.xy*=1.+(uDil-1.)*(1.-t)*.9; float w=sin(uTime*1.3+ph+t*5.)*.045*t; p.xy+=vec2(-p.y,p.x)*w; }
      else if(aB.x<1.5){ float a=sin(uTime*.55+ph)*.22*t*t; float c=cos(a), s=sin(a); p.xy=mat2(c,s,-s,c)*p.xy; p+=normalize(p)*sin(uTime*.9+ph+t*4.)*.05*t; }
      gl_Position=projectionMatrix*modelViewMatrix*vec4(p,1.); }`;
  const FS = `uniform vec3 uCol; uniform float uGlow; uniform float uTime; varying float vB; varying float vT; varying float vK;
    void main(){ float b=vB; if(vK<.5) b*=1.35-.75*vT; else if(vK<1.5) b*=(1.-vT*.85);
      vec3 c=uCol*b*(1.+uGlow*.5)+vec3(1.,.85,.8)*b*.12*(1.-vT)*step(vK,.5); gl_FragColor=vec4(c,1.); }`;
  const fibreMat = keep(new THREE.ShaderMaterial({ uniforms: U, vertexShader: VS, fragmentShader: FS, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }), mats);
  const dotMat = keep(new THREE.ShaderMaterial({ uniforms: U, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `uniform float uTime; attribute vec2 aA; varying float vI;
      void main(){ vec3 p=position; float t=aA.x, ph=aA.y; float a=sin(uTime*.55+ph)*.22*t*t; float c=cos(a), s=sin(a); p.xy=mat2(c,s,-s,c)*p.xy; p+=normalize(p)*sin(uTime*.9+ph+t*4.)*.05*t;
        float h=fract(t*1.6-uTime*.35+ph*.37); vI=smoothstep(.0,.08,h)*smoothstep(.22,.08,h)*(1.-t*.7);
        vec4 mv=modelViewMatrix*vec4(p,1.); gl_PointSize=(1.+2.2*vI)*(380./-mv.z); gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `uniform vec3 uCol; varying float vI; void main(){ float d=length(gl_PointCoord-.5)*2.; if(d>1.||vI<.01) discard; gl_FragColor=vec4((uCol+vec3(.35))*vI*pow(1.-d,2.)*1.1,1.); }` }), mats);
  const pupilGeo = keep(new THREE.CircleGeometry(G.IR0 * 0.98, 40), geos), glintGeo = keep(new THREE.CircleGeometry(0.035, 16), geos);
  const pupilMat = keep(new THREE.MeshBasicMaterial({ color: '#000000' }), mats);
  const glintMat = keep(new THREE.MeshBasicMaterial({ color: new THREE.Color(1, 1, 1).multiplyScalar(2.2) }), mats);

  const around = lookAround(R);
  const eyes = [];
  for (const sx of [-1, 1]) {
    const eye = new THREE.Group(), look = new THREE.Group(), lag = new THREE.Group();
    eye.add(look, lag);
    look.add(new THREE.LineSegments(G.inner, fibreMat));
    lag.add(new THREE.LineSegments(G.outer, fibreMat), new THREE.Points(G.dots, dotMat));
    const pupil = new THREE.Mesh(pupilGeo, pupilMat); pupil.position.z = G.pupilZ + 0.002; look.add(pupil);
    const glint = new THREE.Mesh(glintGeo, glintMat); glint.position.set(-0.06, 0.07, G.pupilZ + 0.01); glint.renderOrder = 2; look.add(glint);
    eye.position.set(sx * EYE_X, EYE_Y, EYE_Z); eye.scale.setScalar(EYE_R);
    eye.traverse((o) => { o.frustumCulled = false; });
    root.add(eye);
    eyes.push({ eye, look, lag, pupil });
  }

  // optic nerves: half of the fibers cross at the chiasm, then 2 tracts plugged into the orb
  const opticPaths = [];
  const opticU = { uEye: { value: U.uCol.value }, uOrb: { value: new THREE.Color(ORB_COLOR) } };
  {
    const CHI = new THREE.Vector3(0, 2, 44), HUB = new THREE.Vector3(hub.x, hub.y, hub.z), fp = [], fc = [];
    const ORB_R = 16 * 0.55, rnd = rng(77);
    for (const sx of [-1, 1]) for (let f = 0; f < (lite ? 8 : 22); f++) {
      const side = f % 2 ? -sx : sx, jj = (k) => () => (rnd() - 0.5) * 3.2 * k, j = jj(1), jt = jj(0.5);
      const plug = new THREE.Vector3(side * 0.55 + (rnd() - 0.5) * 0.12, -0.35 + (rnd() - 0.5) * 0.12, 0.75).normalize().multiplyScalar(ORB_R * 0.98).add(HUB);
      const pts = [new THREE.Vector3(sx * EYE_X * 0.97, EYE_Y - 2, EYE_Z - EYE_R * 0.99), new THREE.Vector3(sx * EYE_X * 0.72 + j(), EYE_Y - 10 + j(), EYE_Z - EYE_R - 12 + j()),
        new THREE.Vector3(sx * 9 + j(), 4 + j(), 56 + j()), CHI.clone().add(new THREE.Vector3(j() * 0.6, j() * 0.5, j())),
        new THREE.Vector3(side * 12 + j(), 8 + j(), 30 + j()), new THREE.Vector3(side * 14 + jt(), 20 + jt(), 14 + jt()),
        new THREE.Vector3(side * 9 + jt(), 30 + jt(), 4 + jt()), plug];
      const curve = new THREE.CatmullRomCurve3(pts, false, 'centripetal'), P = curve.getSpacedPoints(70), br = OPTIC_BRIGHT * (0.6 + rnd() * 0.5);
      for (let k = 1; k < P.length; k++) for (const q of [k - 1, k]) { fp.push(P[q].x, P[q].y, P[q].z); fc.push(q / (P.length - 1), br); }
      if (f < 3) opticPaths.push(P.filter((_, k) => k % 3 === 0 || k === P.length - 1));
    }
    const og = keep(new THREE.BufferGeometry(), geos);
    og.setAttribute('position', new THREE.Float32BufferAttribute(fp, 3)); og.setAttribute('aD', new THREE.Float32BufferAttribute(fc, 2));
    const m = keep(new THREE.ShaderMaterial({ uniforms: opticU, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
      vertexShader: `attribute vec2 aD; varying vec2 vD; void main(){ vD=aD; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`,
      fragmentShader: `uniform vec3 uEye; uniform vec3 uOrb; varying vec2 vD; void main(){ float u=vD.x; vec3 c=mix(uEye,uOrb,smoothstep(.35,.95,u))*vD.y*(.9+.5*smoothstep(.8,1.,u)); gl_FragColor=vec4(c,1.); }` }), mats);
    const lines = new THREE.LineSegments(og, m); lines.frustumCulled = false; root.add(lines);
  }

  // eye color = current activity; back to red after ~4 s of calm
  const idle = new THREE.Color(EYE_IDLE), target = idle.clone(), col = U.uCol.value;
  const tint = idle.clone();            // full activity color (optic nerve pulses)
  let actAt = -1e9, glow = 0;
  const pupilBase = 1, seed = 3;
  // Very dense fibers under additive blending: a color spread over several channels (cyan, green...) turns white, hence the attenuation.
  function activity(c) { tint.copy(c); target.copy(c).multiplyScalar(EYE_ACTIVE_DIM); actAt = performance.now(); }
  function pulse() { glow = 1; }
  function update(dt, t) {
    if (performance.now() - actAt > BACK_TO_IDLE_MS) { target.copy(idle); tint.copy(idle); }
    col.lerp(target, 1 - Math.exp(-dt / BLEND_S));
    const A = eyes[0];
    around(A.look, dt);
    glow = Math.max(0, glow - dt * 1.4);
    const s = pupilBase * (1 + 0.22 * Math.sin(t * 0.45 + seed) + glow * 0.07);
    const k = 1 - Math.exp(-dt * 1.6);
    A.lag.rotation.x += (A.look.rotation.x - A.lag.rotation.x) * k; A.lag.rotation.y += (A.look.rotation.y - A.lag.rotation.y) * k;   // the free fibers trail behind
    for (const E of eyes) {
      E.pupil.scale.set(s, s, 1);
      if (E !== A) { E.look.rotation.copy(A.look.rotation); E.lag.rotation.copy(A.lag.rotation); }
    }
    U.uTime.value = t; U.uGlow.value = glow; U.uDil.value = s;
    return glow > 0 || col.r !== target.r || col.g !== target.g || col.b !== target.b;
  }
  /** Current color (for optic nerve pulses). */
  const color = () => tint;
  function dispose() { for (const g of geos) g.dispose(); for (const m of mats) m.dispose(); }
  return { object3d: root, opticPaths, activity, pulse, update, color, dispose };
}
