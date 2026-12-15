// Reusable Neural Core engine (extracted from Neural Core, "neural" style).
// It knows nothing about Tauri, files or the network: it draws a graph around the core.
//
//   const engine = createEngine(canvas, { palette: { cyan, orange, green, violet, grey }, transparent: false });
//   engine.setGraph({ nodes, edges, groups }); engine.pulse(id, 'recall');
//
// The canvas takes the size the page gives it (CSS); labels go in a layer
// `.mc-labels` added to the canvas's parent (see engine.css).
import * as THREE from '../vendor/three/build/three.module.js';
import { OrbitControls } from '../vendor/three/addons/controls/OrbitControls.js';
import { EffectComposer } from '../vendor/three/addons/postprocessing/EffectComposer.js';
import { RenderPass } from '../vendor/three/addons/postprocessing/RenderPass.js';
import { UnrealBloomPass } from '../vendor/three/addons/postprocessing/UnrealBloomPass.js';
import { OutputPass } from '../vendor/three/addons/postprocessing/OutputPass.js';
import { ShaderPass } from '../vendor/three/addons/postprocessing/ShaderPass.js';
import { createMascot } from './mascot.js';
import { easeInOut, frameSphere } from './nav-math.js';

export const DEFAULT_PALETTE = { cyan: '#00e5ff', orange: '#ff8a1f', green: '#39ff88', violet: '#b84dff', grey: '#8a8f98' };
const KIND_KEY = { recall: 'cyan', write: 'orange', create: 'green', delete: 'grey' };
const IDLE_MS = 10000;            // no pulse for 10 s -> idle mode
const FPS_ACTIVE = 60, FPS_IDLE = 15;
const EVENT_LABEL_MS = 4000;
const MAX_FX = 96;                // cap on live effects (the oldest are freed)
const ORPHAN_RANK = 3;            // fixed rank of nodes whose group is unknown
const POINT_FLOOR_PX = 4;         // minimum on-screen size of a star (CSS px), see nav-math.pointSizePx
const FLY_S = 0.6;                // duration of a camera flight
const FLY_DIST = 200;             // camera -> star distance after a flight (the star and its neighbors stay readable)
const HOME_POS = [0, 210, 560];   // overview (re-centering)
const PICK_PX = 14;               // pick / hover radius around a star

// Transparent mode: the final alpha follows brightness (premultiplied color), so the page
// shows through where the scene is black and the bloom glows stay visible.
const AlphaFromGlowShader = {
  uniforms: { tDiffuse: { value: null } },
  vertexShader: 'varying vec2 vUv; void main(){ vUv=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }',
  fragmentShader: 'uniform sampler2D tDiffuse; varying vec2 vUv; void main(){ vec3 c=clamp(texture2D(tDiffuse,vUv).rgb,0.,1.);' +
    // faint bloom haze would otherwise tint the whole window and stop sharply at its edges: drop it, then fade out near the borders
    ' c=max(c-.025,0.)/.975; vec2 d=min(vUv,1.-vUv); c*=smoothstep(0.,.1,min(d.x,d.y)); gl_FragColor=vec4(c, max(max(c.r,c.g),c.b)); }',
};

// Output dithering: triangular noise of ±1/255 breaks up halo banding (dark gradients quantized to 8 bits).
const DitherShader = {
  uniforms: { tDiffuse: { value: null } },
  vertexShader: 'varying vec2 vUv; void main(){ vUv=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }',
  fragmentShader: 'uniform sampler2D tDiffuse; varying vec2 vUv; float h(vec2 p){ return fract(sin(dot(p,vec2(12.9898,78.233)))*43758.5453); }' +
    ' void main(){ vec4 c=texture2D(tDiffuse,vUv); float n=h(gl_FragCoord.xy)+h(gl_FragCoord.xy+vec2(17.31,5.77))-1.; gl_FragColor=vec4(c.rgb+n/255.,c.a); }',
};

// deterministic pseudo-random (stable from one call to the next), taken from Neural Core
export function hrand(str, salt) { let x = 2166136261 ^ salt; for (let i = 0; i < str.length; i++) x = Math.imul(x ^ str.charCodeAt(i), 16777619); x ^= x >>> 13; x = Math.imul(x, 0x5bd1e995); x ^= x >>> 15; return ((x >>> 0) % 1000003) / 1000003; }
function gauss(str, salt) { const u = Math.max(1e-6, hrand(str, salt)), v = hrand(str, salt + 77); return Math.sqrt(-2 * Math.log(u)) * Math.cos(6.2831853 * v); }
const clampG = (g) => Math.max(-2.2, Math.min(2.2, g));

// session colors (satellites): 20 fixed hues, then golden angle; taken from Neural Core
const SESS_COLORS = ['#00e5ff', '#ff8a1f', '#39ff88', '#ff4fd8', '#ffe14d', '#7c8cff', '#ff5e5e', '#5effd2',
  '#c6ff3d', '#ff9ecf', '#3da5ff', '#ffb347', '#b388ff', '#00ffa3', '#ff6f91', '#f4f1a1', '#4dd0e1', '#ff7043', '#9cff57', '#e040fb'];
const sessHue = (i) => `hsl(${Math.round((i * 137.508) % 360)}, 100%, ${i % 2 ? 62 : 70}%)`;
const sessColor = new Map();
export function colorOf(key) { if (!key) return null; if (!sessColor.has(key)) sessColor.set(key, SESS_COLORS[sessColor.size] || sessHue(sessColor.size)); return sessColor.get(key); }

// Stable placement: the position depends only on the id hash and the group rank.
export function groupCenter(groupId, rank) {
  const th = hrand(groupId, 11) * Math.PI * 2, R = 170 + rank * 95;
  return new THREE.Vector3(Math.cos(th) * R, (hrand(groupId, 12) - 0.5) * 90, Math.sin(th) * R);
}
export function nodePosition(nodeId, center) {
  return new THREE.Vector3(center.x + clampG(gauss(nodeId, 1)) * 36, center.y + clampG(gauss(nodeId, 2)) * 22, center.z + clampG(gauss(nodeId, 3)) * 36);
}

export function glowTexture(stops) {
  const c = document.createElement('canvas'); c.width = c.height = 128; const x = c.getContext('2d');
  const g = x.createRadialGradient(64, 64, 0, 64, 64, 64); stops.forEach(([o, col]) => g.addColorStop(o, col));
  x.fillStyle = g; x.fillRect(0, 0, 128, 128); return new THREE.CanvasTexture(c);
}

export function createEngine(canvas, opts = {}) {
  const pal = { ...DEFAULT_PALETTE };
  for (const [k, v] of Object.entries(opts.palette || {})) if (v && String(v).trim()) pal[k] = String(v).trim();
  const C = {};
  for (const [k, v] of Object.entries(pal)) C[k] = new THREE.Color(v);
  const colorFor = (key) => C[key] || C.grey;
  const cssFor = (key) => pal[key] || pal.grey;
  const IDLE_COLOR = new THREE.Color('#1aa7ff'), white = new THREE.Color(1, 1, 1);
  const transparent = !!opts.transparent;
  const sid = (v) => (v == null ? v : String(v));

  // ===================================================================== setup
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: transparent, powerPreference: 'high-performance' });
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2));
  const scene = new THREE.Scene();
  if (transparent) {
    renderer.setClearColor(0x000000, 0);
    scene.fog = new THREE.FogExp2(0x000000, 0.0007);   // fog darkens toward black, hence toward transparency
  } else {
    scene.background = new THREE.Color('#030508');
    scene.fog = new THREE.FogExp2('#030508', 0.0007);
  }
  const camera = new THREE.PerspectiveCamera(55, 1, 1, 6000);
  camera.position.set(...HOME_POS);
  const controls = new OrbitControls(camera, canvas);
  controls.enableDamping = true; controls.dampingFactor = 0.06;
  controls.autoRotate = true; controls.autoRotateSpeed = 0.35;
  controls.minDistance = 60; controls.maxDistance = 2200;
  // full mode: zoom toward the cursor, right click = pan; compact: no flight or panning
  controls.enablePan = !transparent; controls.zoomToCursor = !transparent;
  let lastInteract = -1e9;
  controls.addEventListener('start', () => { controls.autoRotate = false; flight = null; lastInteract = performance.now(); wake(); });
  controls.addEventListener('end', () => { lastInteract = performance.now(); });

  const composer = new EffectComposer(renderer);
  composer.addPass(new RenderPass(scene, camera));
  const bloom = new UnrealBloomPass(new THREE.Vector2(256, 256), 0.9, 0.55, 0.18);
  composer.addPass(bloom);
  composer.addPass(new OutputPass());
  const dither = new ShaderPass(DitherShader);
  if (!(globalThis.__noDither)) composer.addPass(dither);   // __noDither: before/after comparison (dev)
  if (transparent) composer.addPass(new ShaderPass(AlphaFromGlowShader));

  // label layer, overlaid on the canvas
  const host = canvas.parentElement || document.body;
  if (getComputedStyle(host).position === 'static') host.style.position = 'relative';
  const labelsEl = document.createElement('div'); labelsEl.className = 'mc-labels';
  canvas.after(labelsEl);
  let W = 1, H = 1;
  function resize() {
    const w = Math.max(1, Math.round(canvas.clientWidth)), h = Math.max(1, Math.round(canvas.clientHeight));
    if (w === W && h === H) return;
    W = w; H = h;
    renderer.setSize(W, H, false); composer.setSize(W, H);
    camera.aspect = W / H; camera.updateProjectionMatrix();
    labelsEl.style.left = canvas.offsetLeft + 'px'; labelsEl.style.top = canvas.offsetTop + 'px';
    labelsEl.style.width = W + 'px'; labelsEl.style.height = H + 'px';
  }
  const ro = new ResizeObserver(() => { resize(); requestRender(); });
  ro.observe(canvas);
  resize();

  // ===================================================================== holographic grid (waves)
  const GRID_Y = -170;
  const waves = [];
  const gridMat = new THREE.ShaderMaterial({
    transparent: true, depthWrite: false, blending: THREE.AdditiveBlending, side: THREE.DoubleSide,
    uniforms: {
      uTime: { value: 0 }, uColor: { value: new THREE.Color('#0b6fa8') }, uWaveColor: { value: C.orange.clone() },
      uWaves: { value: Array.from({ length: 6 }, () => new THREE.Vector2(0, 0)) },
    },
    vertexShader: `varying vec3 vPos; void main(){ vec4 w = modelMatrix*vec4(position,1.); vPos=w.xyz; gl_Position=projectionMatrix*viewMatrix*w; }`,
    fragmentShader: `
      uniform float uTime; uniform vec3 uColor; uniform vec3 uWaveColor; uniform vec2 uWaves[6]; varying vec3 vPos;
      float gridLn(vec2 p, float s, float w){ vec2 q=p/s; vec2 g=abs(fract(q-0.5)-0.5)/(fwidth(q)*w); return 1.0-min(min(g.x,g.y),1.0); }
      void main(){
        vec2 p=vPos.xz; float d=length(p);
        float g=gridLn(p,20.,1.)*0.45 + gridLn(p,100.,1.6)*0.9;
        float fade=smoothstep(1400.,150.,d);
        float scan=0.5+0.5*sin(d*0.05-uTime*1.6);
        vec3 col=uColor*g*(0.35+0.25*scan)*fade;
        float w=0.;
        for(int i=0;i<6;i++){ float r=uWaves[i].x; float s=uWaves[i].y; w+=exp(-pow((d-r)/18.,2.))*s + exp(-pow((d-r+40.)/60.,2.))*s*0.25; }
        col+=uWaveColor*w*(0.18+g*2.2)*fade;
        gl_FragColor=vec4(col, 1.0);
      }`,
  });
  const grid = new THREE.Mesh(new THREE.PlaneGeometry(3200, 3200, 1, 1), gridMat);
  grid.rotation.x = -Math.PI / 2; grid.position.y = GRID_Y;
  scene.add(grid);

  // floating dust + distant star field (deterministic)
  {
    const n = 1400, pos = new Float32Array(n * 3);
    for (let i = 0; i < n; i++) { const k = 'dust' + i, r = 300 + hrand(k, 1) * 1200, t = hrand(k, 2) * Math.PI * 2, y = (hrand(k, 3) - 0.3) * 700; pos.set([Math.cos(t) * r, y, Math.sin(t) * r], i * 3); }
    const g = new THREE.BufferGeometry(); g.setAttribute('position', new THREE.BufferAttribute(pos, 3));
    scene.add(new THREE.Points(g, new THREE.PointsMaterial({ color: '#2a5f86', size: 1.6, transparent: true, opacity: 0.5, depthWrite: false })));
  }
  const GLOW = glowTexture([[0, 'rgba(255,255,255,1)'], [0.2, 'rgba(255,255,255,.55)'], [0.5, 'rgba(255,255,255,.12)'], [1, 'rgba(255,255,255,0)']]);
  const NEB = glowTexture([[0, 'rgba(255,255,255,.9)'], [0.35, 'rgba(255,255,255,.35)'], [0.7, 'rgba(255,255,255,.08)'], [1, 'rgba(255,255,255,0)']]);
  {
    const n = 2500, p = new Float32Array(n * 3), c = new Float32Array(n * 3), tint = ['#ffffff', '#cfe0ff', '#ffe6c4', '#ffd0d0', '#bcd2ff'].map((x) => new THREE.Color(x));
    for (let i = 0; i < n; i++) {
      const k = 'star' + i, u = hrand(k, 1) * 2 - 1, t = hrand(k, 2) * Math.PI * 2, rr = 2600 + hrand(k, 3) * 1600, s = Math.sqrt(1 - u * u);
      p.set([Math.cos(t) * s * rr, u * rr, Math.sin(t) * s * rr], i * 3);
      const col = tint[i % tint.length].clone().multiplyScalar(0.3 + hrand(k, 4) * 0.6); c.set([col.r, col.g, col.b], i * 3);
    }
    const g = new THREE.BufferGeometry(); g.setAttribute('position', new THREE.BufferAttribute(p, 3)); g.setAttribute('color', new THREE.BufferAttribute(c, 3));
    scene.add(new THREE.Points(g, new THREE.PointsMaterial({ size: 2.6, sizeAttenuation: false, vertexColors: true, transparent: true, opacity: 0.7, depthWrite: false, fog: false, map: GLOW, blending: THREE.AdditiveBlending })));
  }

  // ===================================================================== neural core
  const core = new THREE.Group(); scene.add(core);
  const coreColor = IDLE_COLOR.clone(), targetCoreColor = IDLE_COLOR.clone();
  let activity = 0, coreFlash = 0;

  // The mascot at the core (nothing when the setting is empty)
  let mascot = createMascot(THREE, opts.mascot ?? null, { scale: 65 }); core.add(mascot.object3d);
  function setMascot(spec) {
    core.remove(mascot.object3d); mascot.dispose();
    mascot = createMascot(THREE, spec ?? null, { scale: 65 }); core.add(mascot.object3d);
  }

  const coreGlow = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color: 0xd97757, transparent: true, opacity: 0.08, blending: THREE.AdditiveBlending, depthWrite: false }));
  coreGlow.scale.setScalar(130); coreGlow.renderOrder = 0; core.add(coreGlow); coreGlow.visible = mascot.drawn;

  // gyroscopic rings
  const rings = [];
  [[58, 0.35, 0.5], [66, -0.9, 0.3], [74, 1.4, 0.22]].forEach(([rad, tilt, op], i) => {
    const m = new THREE.Mesh(new THREE.TorusGeometry(rad, 0.35, 6, 160), new THREE.MeshBasicMaterial({ color: coreColor, transparent: true, opacity: op, blending: THREE.AdditiveBlending, depthWrite: false }));
    m.rotation.x = tilt; m.userData.speed = (hrand('ring' + i, 1) * 0.4 + 0.2) * (hrand('ring' + i, 2) < 0.5 ? -1 : 1);
    core.add(m); rings.push(m);
  });
  {
    const pts = []; for (let i = 0; i <= 256; i++) { const t = i / 256 * Math.PI * 2; pts.push(new THREE.Vector3(Math.cos(t) * 90, 0, Math.sin(t) * 90)); }
    const l = new THREE.Line(new THREE.BufferGeometry().setFromPoints(pts), new THREE.LineDashedMaterial({ color: '#1aa7ff', dashSize: 3, gapSize: 5, transparent: true, opacity: 0.35 }));
    l.computeLineDistances(); l.position.y = -2; core.add(l); rings.push(l); l.userData.speed = 0.05;
  }

  function kick(color, amount = 1) { activity = Math.min(3, activity + amount); targetCoreColor.copy(color); coreFlash = 1; }

  // ===================================================================== constellations (nodes + links)
  let nodes = [];                 // { id, label, group, colorKey, size, glow, ghost, pos, base, pulse, pulseColor, fade, fading, born }
  const nodeIndex = new Map();    // id -> node
  let groups = new Map();         // id -> { id, label, rank, center }
  let MAXN = 0, nPos, nCol, nSize, nGhost;
  const nodeMat = new THREE.ShaderMaterial({
    transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    uniforms: { uPx: { value: renderer.getPixelRatio() }, uTime: { value: 0 }, uFloor: { value: POINT_FLOOR_PX } },
    // size attenuated by distance, but never below uFloor CSS px (same rule as nav-math.pointSizePx);
    // vF = floor share (0 = natural size, 1 = natural size <= half the floor) -> widened core
    // (the visible disc fills the whole floor, ~4 px) plus a subtle halo
    vertexShader: `uniform float uPx; uniform float uFloor; attribute vec3 aColor; attribute float aSize; attribute float aGhost; varying vec3 vC; varying float vG; varying float vF;
      void main(){ vC=aColor; vG=aGhost; vec4 mv=modelViewMatrix*vec4(position,1.);
        float s=aSize*uPx*(360./max(-mv.z,1e-3)); float f=uFloor*uPx;
        vF=aSize>0. ? clamp(f/max(s,1e-4)-1.,0.,1.) : 0.;
        gl_PointSize=aSize>0. ? max(f,s) : 0.; gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `uniform float uTime; varying vec3 vC; varying float vG; varying float vF; void main(){ float d=length(gl_PointCoord-.5)*2.; if(d>1.) discard;
      if(vG>0.5){ float ring=exp(-pow((d-.72)/.09,2.)); float fl=vG>1.5 ? .55+.45*sin(uTime*7.) : .8; gl_FragColor=vec4(vC*ring*1.4*fl, ring*.8*fl); return; }
      float c=mix(smoothstep(.45,.0,d), 1.-smoothstep(.7,1.,d), vF); float halo=pow(1.-d,2.)*(.55+.35*vF); gl_FragColor=vec4(vC*(c*1.6+halo), c+halo); }`,
  });
  const nodePoints = new THREE.Points(new THREE.BufferGeometry(), nodeMat);
  nodePoints.frustumCulled = false;
  scene.add(nodePoints);
  function ensureCapacity(n) {
    if (n <= MAXN) return;
    MAXN = Math.max(64, 1 << Math.ceil(Math.log2(n)));
    nPos = new Float32Array(MAXN * 3); nCol = new Float32Array(MAXN * 3); nSize = new Float32Array(MAXN); nGhost = new Float32Array(MAXN);
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(nPos, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('aColor', new THREE.BufferAttribute(nCol, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('aSize', new THREE.BufferAttribute(nSize, 1).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('aGhost', new THREE.BufferAttribute(nGhost, 1).setUsage(THREE.DynamicDrawUsage));
    nodePoints.geometry.dispose();   // frees the old GPU buffers
    nodePoints.geometry = g;
  }
  ensureCapacity(1);

  const links = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.35, blending: THREE.AdditiveBlending, depthWrite: false }));
  links.frustumCulled = false;
  scene.add(links);

  // nebula: a few clouds per constellation, hue and shape derived from the group hash
  const nebula = new THREE.Group(); scene.add(nebula);
  const NEB_COLORS = [C.violet, C.cyan, new THREE.Color('#2f7bff'), new THREE.Color('#ff4fa3'), new THREE.Color('#6b3cff')];
  function buildNebula() {
    nebula.children.slice().forEach((s) => { nebula.remove(s); s.material.dispose(); });
    for (const g of groups.values()) for (let s = 0; s < 7; s++) {
      const key = 'neb:' + g.id + ':' + s;
      const sp = new THREE.Sprite(new THREE.SpriteMaterial({ map: NEB, color: NEB_COLORS[Math.floor(hrand(key, 1) * NEB_COLORS.length)], transparent: true, opacity: 0.05 + hrand(key, 2) * 0.07, blending: THREE.AdditiveBlending, depthWrite: false }));
      sp.position.set(g.center.x + gauss(key, 3) * 40, g.center.y + gauss(key, 4) * 18, g.center.z + gauss(key, 5) * 40);
      const sc = 90 + hrand(key, 6) * 110; sp.scale.set(sc, sc * 0.6, 1);
      nebula.add(sp);
    }
  }

  function setGraph(graph = {}) {
    const gs = graph.groups || [], ns = graph.nodes || [], es = graph.edges || [];
    groups = new Map();
    for (const g of gs) { const id = sid(g.id), rank = g.rank ?? 0; groups.set(id, { id, label: g.label ?? id, rank, center: groupCenter(id, rank) }); }
    const old = nodeIndex; const next = new Map(); const list = [];
    for (const d of ns) {
      if (!d || d.id == null) continue;
      const id = sid(d.id); if (next.has(id)) continue;
      const gid = sid(d.group ?? '?');
      let g = groups.get(gid);
      if (!g) { g = { id: gid, label: gid, rank: ORPHAN_RANK, center: groupCenter(gid, ORPHAN_RANK), orphan: true }; groups.set(gid, g); }
      const n = old.get(id) || { id, pulse: 0, pulseColor: new THREE.Color(), fade: 1, fading: false, born: performance.now(), base: new THREE.Color() };
      n.label = String(d.label ?? id); n.group = g.id; n.colorKey = d.colorKey; n.size = Number.isFinite(d.size) ? d.size : 1;
      n.glow = Number.isFinite(d.glow) ? d.glow : 1; n.ghost = d.ghost === 'missing' ? 1 : d.ghost === 'ambiguous' ? 2 : 0;
      n.pos = nodePosition(id, g.center);
      n.base.copy(n.ghost === 1 ? C.grey : colorFor(d.colorKey));
      next.set(id, n); list.push(n);
    }
    nodes = list; nodeIndex.clear(); for (const [k, v] of next) nodeIndex.set(k, v);
    ensureCapacity(nodes.length);
    // links
    const lp = [], lc = [];
    for (const e of es) {
      const a = nodeIndex.get(sid(e.from)), b = nodeIndex.get(sid(e.to)); if (!a || !b || a === b) continue;
      lp.push(a.pos.x, a.pos.y, a.pos.z, b.pos.x, b.pos.y, b.pos.z);
      lc.push(a.base.r * 0.35, a.base.g * 0.35, a.base.b * 0.35, b.base.r * 0.35, b.base.g * 0.35, b.base.b * 0.35);
    }
    links.geometry.dispose(); links.geometry = new THREE.BufferGeometry();
    links.geometry.setAttribute('position', new THREE.Float32BufferAttribute(lp, 3));
    links.geometry.setAttribute('color', new THREE.Float32BufferAttribute(lc, 3));
    buildNebula();
    if (highlighted && !nodeIndex.has(highlighted)) highlight(null);
    if (hovered && !nodeIndex.has(hovered)) setHovered(null);
    rebuildStaticLabels();
    requestRender();
  }

  const tmpC = new THREE.Color();
  function updateNodeBuffers(dt, now) {
    const n = nodes.length;
    for (let i = 0; i < n; i++) {
      const nd = nodes[i];
      nd.pulse = Math.max(0, nd.pulse - dt * 0.7);
      if (nd.fading) nd.fade = Math.max(0, nd.fade - dt);           // fades out over 1 s
      tmpC.copy(nd.base).multiplyScalar(0.25 + 0.85 * nd.glow);
      if (nd.pulse > 0) tmpC.lerp(nd.pulseColor, nd.pulse).multiplyScalar(1 + nd.pulse * 2.2);
      tmpC.multiplyScalar(nd.fade);
      const grow = Math.min(1, (now - nd.born) / 800);
      const size = 7 * nd.size * grow * (1 + nd.pulse * 1.6) * (nd.ghost ? 1.6 : 1);
      nPos[i * 3] = nd.pos.x; nPos[i * 3 + 1] = nd.pos.y; nPos[i * 3 + 2] = nd.pos.z;
      nCol[i * 3] = tmpC.r; nCol[i * 3 + 1] = tmpC.g; nCol[i * 3 + 2] = tmpC.b;
      nSize[i] = nd.fade > 0 ? size : 0; nGhost[i] = nd.ghost;
    }
    const g = nodePoints.geometry;
    g.setDrawRange(0, n);
    for (const k of ['position', 'aColor', 'aSize', 'aGhost']) g.attributes[k].needsUpdate = true;
  }

  // ===================================================================== CLAUDE.md ring
  const ringGroup = new THREE.Group(); ringGroup.position.y = -2; scene.add(ringGroup);
  let ringItems = new Map();      // id -> { id, label, sprite, flash }
  const RING_R = 90;
  function setRing(items = []) {
    for (const r of ringItems.values()) { ringGroup.remove(r.sprite); r.sprite.material.dispose(); }
    ringItems = new Map();
    items.forEach((it, i) => {
      const id = sid(it.id);
      const th = (i / Math.max(1, items.length)) * Math.PI * 2;
      const sp = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color: C.cyan, transparent: true, opacity: 0.55, blending: THREE.AdditiveBlending, depthWrite: false }));
      sp.position.set(Math.cos(th) * RING_R, 0, Math.sin(th) * RING_R); sp.scale.setScalar(10);
      ringGroup.add(sp);
      ringItems.set(id, { id, label: String(it.label ?? id), sprite: sp, flash: 0 });
    });
    rebuildStaticLabels();
    requestRender();
  }
  function lightRing(id) {
    const r = ringItems.get(sid(id)); if (!r) return;
    r.flash = 1; kick(C.cyan, 0.4);
    if (isPaused()) return;          // paused: keep the state, no visual effect
    markActive();
    ripple(r.sprite.getWorldPosition(new THREE.Vector3()), C.cyan, 18, 0.8);
    if (labelMode !== 'none') showLabel('r:' + r.id, () => r.sprite.getWorldPosition(tmpP), r.label, pal.cyan, EVENT_LABEL_MS);
  }

  // ===================================================================== satellites (sessions)
  const satGroup = new THREE.Group(); scene.add(satGroup);
  let sats = new Map();           // id -> { id, color, sprite, dot }
  function setSatellites(list = []) {
    const next = new Map();
    for (const s of list) {
      const id = sid(s.id);
      let S = sats.get(id);
      if (!S) {
        const sprite = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, transparent: true, opacity: 0.6, blending: THREE.AdditiveBlending, depthWrite: false }));
        sprite.scale.setScalar(22);
        const dot = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color: 0xffffff, transparent: true, opacity: 0.9, blending: THREE.AdditiveBlending, depthWrite: false }));
        dot.scale.setScalar(6);
        satGroup.add(sprite, dot);
        S = { id, sprite, dot };
      }
      S.color = new THREE.Color(s.color || colorOf(id));
      S.sprite.material.color.copy(S.color);
      next.set(id, S);
    }
    for (const [id, S] of sats) if (!next.has(id)) { satGroup.remove(S.sprite, S.dot); S.sprite.material.dispose(); S.dot.material.dispose(); }
    sats = next;
    placeSatellites(clockT);
    requestRender();
  }
  function placeSatellites(t) {
    for (const S of sats.values()) {
      const a = hrand(S.id, 21) * Math.PI * 2 + t * (0.12 + hrand(S.id, 22) * 0.1), r = 115 + hrand(S.id, 23) * 25;
      const y = Math.sin(t * 0.4 + hrand(S.id, 24) * 6.28) * 18 + (hrand(S.id, 25) - 0.5) * 50;
      S.sprite.position.set(Math.cos(a) * r, y, Math.sin(a) * r); S.dot.position.copy(S.sprite.position);
    }
  }

  // ===================================================================== beams, waves, bursts
  // Each effect: { update(dt) -> still alive?, dispose() }. Beyond MAX_FX, the oldest
  // is freed (and a beam freed before impact still applies its final state).
  const fx = [];
  function addFx(e) { fx.push(e); while (fx.length > MAX_FX) fx.shift().dispose(); }
  const beamMatBase = {
    transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `varying vec2 vUv; void main(){ vUv=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`,
    fragmentShader: `uniform float uHead; uniform float uFade; uniform vec3 uColor; varying vec2 vUv;
      void main(){ float t=vUv.x; if(t>uHead) discard;
        float head=exp(-pow((uHead-t)*16.,2.)); float body=.3+.7*smoothstep(uHead-.7,uHead,t);
        float edge=1.-abs(vUv.y-.5)*2.;
        vec3 c=uColor*(body*1.1+head*3.5)*(0.6+edge*0.6);
        gl_FragColor=vec4(c,(body*.75+head)*uFade); }`,
  };
  // beam: satellite (or core surface) -> core -> node; onHit(visual: boolean)
  function fireBeam(fromPos, toPos, color, onHit, thick = 0.9) {
    const pts = [];
    if (fromPos) { pts.push(fromPos.clone(), fromPos.clone().multiplyScalar(0.45).add(new THREE.Vector3(0, 8, 0)), new THREE.Vector3(0, 0, 0)); }
    else pts.push(toPos.clone().setLength(30));
    pts.push(toPos.clone().multiplyScalar(0.5).add(new THREE.Vector3(0, 25, 0)), toPos.clone());
    const curve = new THREE.CatmullRomCurve3(pts, false, 'centripetal');
    const geo = new THREE.TubeGeometry(curve, fromPos ? 140 : 90, thick, 6, false);
    const mat = new THREE.ShaderMaterial({ ...beamMatBase, uniforms: { uHead: { value: 0 }, uFade: { value: 1 }, uColor: { value: color.clone() } } });
    const mesh = new THREE.Mesh(geo, mat); scene.add(mesh);
    const head = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false }));
    head.scale.setScalar(16); scene.add(head);
    const travel = fromPos ? 1.0 : 0.6, hold = 0.5, fade = 0.9;
    let hit = false, coreHit = !fromPos;
    addFx({ t: 0,
      update(dt) {
        this.t += dt;
        const h = Math.min(1, this.t / travel); mat.uniforms.uHead.value = h;
        head.position.copy(curve.getPointAt(h)); head.material.opacity = h < 1 ? 1 : Math.max(0, 1 - (this.t - travel) / 0.25);
        if (!coreHit && h >= 0.45) { coreHit = true; coreFlash = Math.max(coreFlash, 0.6); }
        if (h >= 1 && !hit) { hit = true; onHit && onHit(true); }
        if (this.t > travel + hold) mat.uniforms.uFade.value = Math.max(0, 1 - (this.t - travel - hold) / fade);
        return this.t <= travel + hold + fade;
      },
      dispose() {
        scene.remove(mesh, head); geo.dispose(); mat.dispose(); head.material.dispose();
        if (!hit) { hit = true; onHit && onHit(false); }
      },
    });
  }

  const ringGeo = new THREE.RingGeometry(0.85, 1, 64);
  function ripple(pos, color, size = 30, dur = 0.9) {
    const m = new THREE.Mesh(ringGeo, new THREE.MeshBasicMaterial({ color, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, side: THREE.DoubleSide }));
    m.position.copy(pos); scene.add(m);
    addFx({ t: 0,
      update(dt) {
        this.t += dt; const k = this.t / dur;
        m.quaternion.copy(camera.quaternion);
        m.scale.setScalar(2 + k * size); m.material.opacity = Math.max(0, 1 - k);
        return k < 1;
      },
      dispose() { scene.remove(m); m.material.dispose(); },
    });
  }

  function burst(pos, colors, count = 140, speed = 70, dur = 1.4) {
    const g = new THREE.BufferGeometry(); const p = new Float32Array(count * 3), c = new Float32Array(count * 3), v = [];
    for (let i = 0; i < count; i++) {
      p.set([pos.x, pos.y, pos.z], i * 3);
      const col = colors[i % colors.length]; c.set([col.r, col.g, col.b], i * 3);
      v.push(new THREE.Vector3(Math.random() - .5, Math.random() - .5, Math.random() - .5).normalize().multiplyScalar(speed * (0.3 + Math.random())));
    }
    g.setAttribute('position', new THREE.BufferAttribute(p, 3)); g.setAttribute('color', new THREE.BufferAttribute(c, 3));
    const m = new THREE.PointsMaterial({ size: 2.6, vertexColors: true, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, map: GLOW });
    const pts = new THREE.Points(g, m); scene.add(pts);
    addFx({ t: 0,
      update(dt) {
        this.t += dt; const k = this.t / dur;
        for (let i = 0; i < count; i++) { p[i * 3] += v[i].x * dt; p[i * 3 + 1] += v[i].y * dt; p[i * 3 + 2] += v[i].z * dt; v[i].multiplyScalar(0.95); }
        g.attributes.position.needsUpdate = true; m.opacity = Math.max(0, 1 - k * k);
        return k < 1;
      },
      dispose() { scene.remove(pts); g.dispose(); m.dispose(); },
    });
  }

  // wave: ripple on the grid + horizontal ring around the core
  function wave(color) {
    gridMat.uniforms.uWaveColor.value.copy(color);
    waves.push({ r: 0, s: 1.4 }); if (waves.length > 6) waves.shift();
    const m = new THREE.Mesh(new THREE.RingGeometry(0.96, 1, 128), new THREE.MeshBasicMaterial({ color, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, side: THREE.DoubleSide }));
    m.rotation.x = -Math.PI / 2; scene.add(m);
    addFx({ t: 0,
      update(dt) { this.t += dt; const k = this.t / 1.6; m.scale.setScalar(40 + k * 700); m.material.opacity = Math.max(0, 0.9 - k); return k < 1; },
      dispose() { scene.remove(m); m.geometry.dispose(); m.material.dispose(); },
    });
  }

  function pulse(nodeId, kind = 'recall', fromSatelliteId) {
    const id = sid(nodeId), nd = nodeIndex.get(id); if (!nd) return false;
    const key = KIND_KEY[kind] || 'cyan', col = colorFor(key);
    const sat = fromSatelliteId != null ? sats.get(sid(fromSatelliteId)) : null;
    lastPulse = performance.now();
    if (kind === 'recall' || kind === 'write') mascot.hop();
    kick(col, kind === 'recall' ? 0.7 : kind === 'delete' ? 0.5 : 1.1);
    if (kind === 'create') { nd.fade = 1; nd.fading = false; }
    // final node state; visual effects only if `visual`
    const applyHit = (visual) => {
      if (nodeIndex.get(id) !== nd) return;
      nd.pulse = 1; nd.pulseColor.copy(col);
      if (kind === 'delete') { nd.fading = true; if (!visual) nd.fade = 0; }
      if (!visual) return;
      if (kind === 'recall') ripple(nd.pos, col, 22);
      else if (kind === 'write') { ripple(nd.pos, col, 45, 1.1); wave(col); }
      else if (kind === 'create') { burst(nd.pos, [col, C.cyan, white], 160, 80); ripple(nd.pos, col, 35, 1.0); }
      else if (kind === 'delete') ripple(nd.pos, col, 18, 1.0);
    };
    if (isPaused()) { applyHit(false); return true; }   // paused: no GPU object created
    markActive();
    if (labelMode !== 'none') showLabel('a:' + id, () => nd.pos, nd.label, cssFor(key), EVENT_LABEL_MS + 1000);
    fireBeam(sat ? sat.sprite.position : null, nd.pos, col, applyHit, kind === 'recall' ? 0.9 : 1.3);
    return true;
  }

  // ===================================================================== highlighting
  let highlighted = null;
  const hlRing = new THREE.Mesh(ringGeo, new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0.8, blending: THREE.AdditiveBlending, depthWrite: false, side: THREE.DoubleSide }));
  hlRing.visible = false; scene.add(hlRing);
  function highlight(nodeId) {
    if (highlighted) removeLabel('h:' + highlighted);
    const id = sid(nodeId), nd = id != null ? nodeIndex.get(id) : null;
    highlighted = nd ? id : null; hlRing.visible = !!nd;
    if (nd) controls.autoRotate = false;          // no auto-rotation while a star is selected
    syncHoverLabel();                             // the star still under the pointer gets its label back
    if (nd) { hlRing.material.color.copy(nd.base); showLabel('h:' + id, () => nd.pos, nd.label, cssFor(nd.colorKey), Infinity, 'mc-hl'); }
    markActive(); requestRender();
  }

  // ===================================================================== labels
  let labelMode = 'event';
  const labels = new Map();      // key -> { el, at: () => Vector3, until }
  const tmpP = new THREE.Vector3(), proj = new THREE.Vector3();
  function showLabel(key, at, text, color, ms, cls = '') {
    let L = labels.get(key);
    if (!L) { const el = document.createElement('div'); labelsEl.appendChild(el); L = { el }; labels.set(key, L); }
    L.el.className = 'mc-lbl ' + cls; L.el.textContent = text; L.el.style.color = color || '';
    L.at = at; L.until = performance.now() + ms; L.el.style.opacity = 1;
  }
  function removeLabel(key) { const L = labels.get(key); if (L) { L.el.remove(); labels.delete(key); } }
  function rebuildStaticLabels() {
    for (const k of [...labels.keys()]) if (k.startsWith('s:')) removeLabel(k);
    if (labelMode !== 'all') return;
    for (const g of groups.values()) { const c = g.center.clone().add(new THREE.Vector3(0, 48, 0)); showLabel('s:g:' + g.id, () => c, g.label, '', Infinity, 'mc-group'); }
    for (const nd of nodes) showLabel('s:n:' + nd.id, () => nd.pos, nd.label, cssFor(nd.ghost === 1 ? 'grey' : nd.colorKey), Infinity, 'mc-static');
    for (const r of ringItems.values()) showLabel('s:r:' + r.id, () => r.sprite.getWorldPosition(tmpP), r.label, pal.cyan, Infinity, 'mc-static');
  }
  function setLabels(mode) {
    labelMode = ['none', 'event', 'all'].includes(mode) ? mode : 'event';
    if (labelMode === 'none') for (const k of [...labels.keys()]) if (!k.startsWith('h:')) removeLabel(k);
    rebuildStaticLabels(); requestRender();
  }
  function updateLabels(now) {
    for (const [k, L] of labels) {
      if (now > L.until) { L.el.style.opacity = 0; if (now > L.until + 500) removeLabel(k); continue; }
      if (k.startsWith('s:n:') && (labels.has('a:' + k.slice(4)) || labels.has('h:' + k.slice(4)) || labels.has('v:' + k.slice(4)))) { L.el.style.display = 'none'; continue; }
      if (k.startsWith('v:') && (labels.has('a:' + k.slice(2)) || labels.has('h:' + k.slice(2)))) { L.el.style.display = 'none'; continue; }
      proj.copy(L.at()).project(camera);
      if (proj.z > 1) { L.el.style.display = 'none'; continue; }
      L.el.style.display = 'block';
      L.el.style.left = ((proj.x + 1) / 2 * W) + 'px';
      L.el.style.top = ((1 - proj.y) / 2 * H) + 'px';
    }
  }

  // ===================================================================== selection
  const pickers = new Set();
  let downAt = null;
  const onPointerDown = (e) => { downAt = { x: e.clientX, y: e.clientY }; markActive(); };
  /** Star closest to point (mx, my) in canvas CSS px, within a radius of PICK_PX; otherwise null. */
  function nodeAt(mx, my) {
    let best = null, bd = PICK_PX * PICK_PX;
    for (const nd of nodes) {
      if (nd.fade <= 0) continue;
      proj.copy(nd.pos).project(camera); if (proj.z > 1) continue;
      const x = (proj.x + 1) / 2 * W, y = (1 - proj.y) / 2 * H, d = (x - mx) ** 2 + (y - my) ** 2;
      if (d < bd) { bd = d; best = nd.id; }
    }
    return best;
  }
  const onPointerUp = (e) => {
    if (!downAt || Math.hypot(e.clientX - downAt.x, e.clientY - downAt.y) > 5) { downAt = null; return; }
    downAt = null;
    if (e.button !== 0) return;                    // right / middle click: pan, no selection
    const r = canvas.getBoundingClientRect();
    const best = nodeAt(e.clientX - r.left, e.clientY - r.top);
    for (const cb of [...pickers]) cb(best);       // null: click on empty space
  };
  const onWheel = () => markActive();
  // hover: record the last position, raycasting happens once per frame
  let hoverAt = null, hoverDirty = false, hovered = null, hoverLabels = !transparent;
  const hoverers = new Set();
  // No requestRender here: hover is resolved on the next scheduled frame (fps cap respected);
  // only a change of hovered star requests a render (setHovered).
  const onPointerMove = (e) => {
    if (transparent) return;                                                     // compact: no hover
    if (e.buttons) { if (hovered) setHovered(null); hoverAt = null; return; }   // dragging: no hover
    const r = canvas.getBoundingClientRect();
    hoverAt = { x: e.clientX - r.left, y: e.clientY - r.top }; hoverDirty = true;
  };
  const onPointerLeave = () => { hoverAt = null; hoverDirty = false; setHovered(null); };
  function setHovered(id) {
    if (id === hovered) return;
    if (hovered) removeLabel('v:' + hovered);
    hovered = id;
    canvas.style.cursor = id ? 'pointer' : '';
    syncHoverLabel();
    for (const cb of [...hoverers]) cb(id);
    requestRender();
  }
  /** Hover label: present if a star is hovered, hover labels are active, and it is not already highlighted. */
  function syncHoverLabel() {
    if (!hovered) return;
    const nd = nodeIndex.get(hovered);
    if (nd && hoverLabels && hovered !== highlighted) {
      if (!labels.has('v:' + hovered)) showLabel('v:' + hovered, () => nd.pos, nd.label, cssFor(nd.ghost === 1 ? 'grey' : nd.colorKey), Infinity, 'mc-hover');
    } else removeLabel('v:' + hovered);
  }
  function setHoverLabels(on) { hoverLabels = !!on; syncHoverLabel(); requestRender(); }
  function onHover(cb) { if (typeof cb === 'function') hoverers.add(cb); return () => hoverers.delete(cb); }
  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointerup', onPointerUp);
  canvas.addEventListener('pointermove', onPointerMove);
  canvas.addEventListener('pointerleave', onPointerLeave);
  canvas.addEventListener('wheel', onWheel, { passive: true });
  function offPick(cb) { pickers.delete(cb); }
  function onPick(cb) { if (typeof cb === 'function') pickers.add(cb); return () => offPick(cb); }

  // ===================================================================== camera flights
  let flight = null;              // { p0, p1, t0, t1, t }: orbit position and target, interpolated over FLY_S
  function flyCamera(toTarget, toPos) {
    flight = { p0: camera.position.clone(), p1: toPos.clone(), t0: controls.target.clone(), t1: toTarget.clone(), t: 0 };
    controls.autoRotate = false; lastInteract = performance.now();
    markActive();
  }
  /** Current target -> camera direction (to keep the view angle during a flight). */
  function viewDir() {
    const d = camera.position.clone().sub(controls.target);
    return d.lengthSq() > 1e-6 ? d.normalize() : new THREE.Vector3(0, 0.35, 1).normalize();
  }
  function stepFlight(dt) {
    if (!flight) return;
    flight.t += dt;
    const k = easeInOut(Math.min(1, flight.t / FLY_S));
    camera.position.lerpVectors(flight.p0, flight.p1, k);
    controls.target.lerpVectors(flight.t0, flight.t1, k);
    if (flight.t >= FLY_S) flight = null;          // the orbit now rotates around the new target
  }
  function flyTo(nodeId) {
    if (transparent || destroyed) return false;
    const nd = nodeIndex.get(sid(nodeId)); if (!nd) return false;
    // drawn radius (world units): highlight ring, or point sprite (size independent of distance)
    const S = 7 * nd.size * (nd.ghost ? 1.6 : 1);
    const spriteR = S * 180 * 2 * Math.tan(camera.fov * Math.PI / 360) / Math.max(1, H);
    const drawnR = Math.max(spriteR, 9 + nd.size * 3 + 1.5);
    const dist = Math.min(controls.maxDistance, Math.max(controls.minDistance, FLY_DIST, 3 * drawnR));
    flyCamera(nd.pos, nd.pos.clone().addScaledVector(viewDir(), dist));
    return true;
  }
  function frameGroup(project) {
    if (transparent || destroyed) return false;
    const gid = sid(project), g = groups.get(gid); if (!g) return false;
    const pts = nodes.filter((nd) => nd.group === gid && nd.fade > 0).map((nd) => nd.pos);
    if (!pts.length) pts.push(g.center);
    const { center, distance } = frameSphere(pts, camera.fov, camera.aspect);
    const c = new THREE.Vector3(center.x, center.y, center.z);
    const dist = Math.min(controls.maxDistance, Math.max(controls.minDistance, FLY_DIST, distance));
    flyCamera(c, c.clone().addScaledVector(viewDir(), dist));
    return true;
  }
  function recenter() {
    if (destroyed) return;
    const home = new THREE.Vector3(...HOME_POS), origin = new THREE.Vector3(0, 0, 0);
    if (transparent) { flight = null; camera.position.copy(home); controls.target.copy(origin); markActive(); return; }
    flyCamera(origin, home);
  }

  // ===================================================================== loop and frugality
  let fpsMode = 'auto', raf = 0, nextDue = 0, lastPulse = -1e9, lastActive = -1e9, needRender = true, destroyed = false;
  const renderTimes = [];
  const clock = new THREE.Clock(); let clockT = 0;
  function markActive() { lastActive = performance.now(); wake(); }
  function requestRender() { needRender = true; wake(); }
  function isPaused() { return destroyed || fpsMode === 'paused' || document.hidden; }
  function currentMode(now) {
    if (isPaused()) return 'paused';
    return fx.length > 0 || flight || now - lastPulse < IDLE_MS || now - lastActive < IDLE_MS || now - lastInteract < IDLE_MS ? 'active' : 'idle';
  }
  function wake() { if (!raf && !isPaused()) { clock.getDelta(); nextDue = 0; raf = requestAnimationFrame(loop); } }
  function stop() { if (raf) cancelAnimationFrame(raf); raf = 0; }
  function loop(now) {
    raf = 0;
    if (isPaused()) return;
    raf = requestAnimationFrame(loop);
    const interval = 1000 / (currentMode(now) === 'active' ? FPS_ACTIVE : FPS_IDLE);
    if (now < nextDue - 2 && !needRender) return;
    nextDue = Math.max(nextDue + interval, now + interval * 0.5);
    needRender = false;
    frame(now);
    renderTimes.push(now); while (renderTimes.length && now - renderTimes[0] > 2000) renderTimes.shift();
  }
  const onVisibility = () => { if (document.hidden) stop(); else wake(); };
  document.addEventListener('visibilitychange', onVisibility);
  function setFps(mode) { fpsMode = mode === 'paused' ? 'paused' : 'auto'; if (fpsMode === 'paused') stop(); else wake(); }

  function frame(now) {
    const dt = Math.min(clock.getDelta(), 0.1); clockT += dt; const t = clockT;
    // core dynamics
    activity *= Math.exp(-dt * 0.55); coreFlash *= Math.exp(-dt * 3.5);
    const act = Math.min(1, activity);
    if (activity < 0.15) targetCoreColor.lerp(IDLE_COLOR, Math.min(1, dt * 0.8));
    coreColor.lerp(targetCoreColor, Math.min(1, dt * 6));
    mascot.update(dt, act);
    coreGlow.visible = mascot.drawn;
    coreGlow.material.opacity = 0.05 + act * 0.07 + coreFlash * 0.12; coreGlow.scale.setScalar(130 + act * 30 + coreFlash * 30);
    rings.forEach((r) => { r.rotation.z += dt * r.userData.speed * (1 + activity * 2); if (r.material.color) r.material.color.copy(coreColor); });
    rings[rings.length - 1].rotation.y += dt * 0.05;
    bloom.strength = 0.85 + act * 0.3 + coreFlash * 0.2;

    // grid
    gridMat.uniforms.uTime.value = t;
    waves.forEach((w) => { w.r += dt * 520; w.s *= Math.exp(-dt * 0.9); });
    while (waves.length && waves[0].r > 1600) waves.shift();
    gridMat.uniforms.uWaves.value.forEach((v, i) => v.set(waves[i] ? waves[i].r : 0, waves[i] ? waves[i].s : 0));

    // ring, satellites, nodes, effects
    ringGroup.rotation.y += dt * 0.04;
    for (const r of ringItems.values()) { r.flash = Math.max(0, r.flash - dt * 0.8); r.sprite.material.opacity = 0.55 + r.flash * 0.45; r.sprite.scale.setScalar(10 + r.flash * 14); }
    placeSatellites(t);
    nodeMat.uniforms.uTime.value = t;
    updateNodeBuffers(dt, now);
    // impacts can create new effects during the traversal: work on a copy
    const live = fx.splice(0), alive = [];
    for (const e of live) { if (e.update(dt)) alive.push(e); else e.dispose(); }
    fx.unshift(...alive); while (fx.length > MAX_FX) fx.shift().dispose();
    if (highlighted) { const nd = nodeIndex.get(highlighted); hlRing.position.copy(nd.pos); hlRing.quaternion.copy(camera.quaternion); hlRing.scale.setScalar(9 + nd.size * 3 + Math.sin(t * 4) * 1.5); }

    if (!controls.autoRotate && !flight && !highlighted && now - lastInteract > 7000) controls.autoRotate = true;
    controls.autoRotateSpeed = 0.35 + act * 0.6;
    stepFlight(dt);
    controls.update();
    composer.render();
    if (hoverDirty) { hoverDirty = false; setHovered(hoverAt ? nodeAt(hoverAt.x, hoverAt.y) : null); }   // one raycast per frame
    updateLabels(now);
  }
  wake();

  function debug() {
    const now = performance.now();
    while (renderTimes.length && now - renderTimes[0] > 2000) renderTimes.shift();   // when stopped, the counter falls back to 0
    const n = renderTimes.length;
    const fps = n > 1 ? (n - 1) / ((renderTimes[n - 1] - renderTimes[0]) / 1000) : 0;
    const positions = {};
    for (const nd of nodes) positions[nd.id] = [nd.pos.x, nd.pos.y, nd.pos.z];
    const { geometries, textures } = renderer.info.memory;
    return { fps: Math.round(fps * 10) / 10, mode: currentMode(now), positions, nodeCount: nodes.length, fxCount: fx.length, geometries, textures };
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true; stop();
    document.removeEventListener('visibilitychange', onVisibility);
    ro.disconnect();
    canvas.removeEventListener('pointerdown', onPointerDown);
    canvas.removeEventListener('pointerup', onPointerUp);
    canvas.removeEventListener('pointermove', onPointerMove);
    canvas.removeEventListener('pointerleave', onPointerLeave);
    canvas.removeEventListener('wheel', onWheel);
    controls.dispose();
    pickers.clear(); hoverers.clear(); flight = null;
    while (fx.length) fx.pop().dispose();
    scene.traverse((o) => {
      if (o.geometry) o.geometry.dispose();
      if (o.material) (Array.isArray(o.material) ? o.material : [o.material]).forEach((m) => m.dispose());
    });
    mascot.dispose(); ringGeo.dispose(); GLOW.dispose(); NEB.dispose();
    composer.passes.forEach((p) => p.dispose && p.dispose());
    composer.dispose(); renderer.dispose();
    labelsEl.remove(); labels.clear();
  }

  return { setMascot, setGraph, setRing, lightRing, setSatellites, pulse, highlight, onPick, offPick, setLabels, setFps, debug, destroy,
    flyTo, frameGroup, recenter, setHoverLabels, onHover };
}
