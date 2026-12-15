// Overview: a living silhouette. Head = the code tree inside a Neural Core style brain (antimatter orb
// at the center, two stringy eyes plugged into it); short neck and fibrous cord; holographic ribcage
// = the memory (one project = one vertebra + its rib pair, one memory = one bead on its ribs); Claude = the heart.
// It knows nothing about Tauri, files or the network: the page pushes the tree, the graph and the events into it.
//
//   const ov = createOverview(canvas, { palette, transparent });
//   ov.setTree(treeDto); ov.setSpine(graphDto); ov.codeActivity({ id, kind }); ov.memoryEvent(memEvent);
//
// Modules: brain-layout.js (pure), spine-layout.js (pure), brain.js (brain decor, orb), eyes.js, body.js.
// Same frugality contract as engine.js (15 fps idle, 60 when active, paused when hidden or setFps('paused')).
import * as THREE from '../vendor/three/build/three.module.js';
import { OrbitControls } from '../vendor/three/addons/controls/OrbitControls.js';
import { EffectComposer } from '../vendor/three/addons/postprocessing/EffectComposer.js';
import { RenderPass } from '../vendor/three/addons/postprocessing/RenderPass.js';
import { UnrealBloomPass } from '../vendor/three/addons/postprocessing/UnrealBloomPass.js';
import { OutputPass } from '../vendor/three/addons/postprocessing/OutputPass.js';
import { ShaderPass } from '../vendor/three/addons/postprocessing/ShaderPass.js';
import { easeInOut } from './nav-math.js';
import { DEFAULT_PALETTE, colorOf, hrand, glowTexture } from './engine.js';
import { layoutBrainTree, BRAIN_HUB, STEM, STEM_TOP } from './brain-layout.js';
import { skeleton, projectAnchor, spineZ, createSlotAllocator, beadU, MAX_PROJECTS } from './spine-layout.js';
import { createBrainDeco } from './brain.js';
import { createEyes } from './eyes.js';
import { createBody } from './body.js';
import { routeMemoryPath, isIndexPath, normPath as norm, slugOfMemoryPath } from './overview-route.js';

// code activity colors, like Neural Core
const CODE_COLORS = { read: '#00e5ff', write: '#ff8a1f', bash: '#b84dff', think: '#e6e6ff' };
const MEM_KIND_KEY = { recall: 'cyan', write: 'orange', create: 'green', delete: 'grey' };
const MEM_KINDS = new Set(['recall', 'write', 'create', 'delete']);
const MAX_TREE = 2500;
const LAYER_COLORS = ['#cfe8ff', '#ffb84d', '#ff4fd8', '#3ddcff', '#6dff9c', '#8a7dff'];   // one color per folder layer (NC)
const BLOOM_STRENGTH = 0.5, BLOOM_RADIUS = 0.55, BLOOM_THRESHOLD = 0.18;
const FOG_DENSITY = 0.0009;
const AUTO_ROTATE = 0.35;
const CAM_AZIMUTH = 0.6, CAM_ELEV = 0.06;      // initial 3/4 front view
const SCENE_TOP = 190, SCENE_HALF_W = 200, FIT = 1.1;   // the brain, in front of the target, looks taller than its top (133)
const MEMORY_COLOR = '#ffd0b8';
const IDLE_MS = 10000;
const FPS_ACTIVE = 60, FPS_IDLE = 15;
const EVENT_LABEL_MS = 4000;
const MAX_FX = 64;
const BEAD_PICK_PX = 7, PROJECT_PICK_PX = 10, TREE_PICK_PX = 8;
const FLY_S = 0.6;
const OPTIC_GAP_MS = 400;                      // at most one optic nerve pulse every 400 ms
const CLAUDE_SAT_R = 36;            // orbit of the session satellites around Claude (base of the brain)

const AlphaFromGlowShader = {
  uniforms: { tDiffuse: { value: null } },
  vertexShader: 'varying vec2 vUv; void main(){ vUv=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }',
  fragmentShader: 'uniform sampler2D tDiffuse; varying vec2 vUv; void main(){ vec3 c=clamp(texture2D(tDiffuse,vUv).rgb*0.7,0.,1.);' +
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

const baseName = (p) => String(p ?? '').split(/[\\/]/).filter(Boolean).pop() || String(p ?? '');
const stem = (p) => baseName(p).replace(/\.md$/i, '');
const sessionKey = (s) => (s ? String(s).slice(0, 8) : null);
/** Claude Code project slug of a folder: every non-alphanumeric character becomes "-". */
const slugOfCwd = (p) => String(p ?? '').replace(/[^A-Za-z0-9]/g, '-').toLowerCase();
const V = (p) => new THREE.Vector3(p.x, p.y, p.z);

/** Buffers of a point cloud with growing capacity (power of 2). */
function pointBuffers(points) {
  const b = { cap: 0, pos: null, col: null, size: null };
  b.ensure = (n) => {
    if (n <= b.cap) return;
    b.cap = Math.max(32, 1 << Math.ceil(Math.log2(n)));
    b.pos = new Float32Array(b.cap * 3); b.col = new Float32Array(b.cap * 3); b.size = new Float32Array(b.cap);
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(b.pos, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('aColor', new THREE.BufferAttribute(b.col, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('aSize', new THREE.BufferAttribute(b.size, 1).setUsage(THREE.DynamicDrawUsage));
    points.geometry.dispose(); points.geometry = g;
  };
  b.commit = (n) => {
    const g = points.geometry; g.setDrawRange(0, n);
    for (const k of ['position', 'aColor', 'aSize']) g.attributes[k].needsUpdate = true;
  };
  b.ensure(1);
  return b;
}
/** Segment buffers (2 vertices per segment) with growing capacity. */
function segmentBuffers(lines) {
  const b = { cap: 0, pos: null, col: null };
  b.ensure = (n) => {
    if (n <= b.cap) return;
    b.cap = Math.max(32, 1 << Math.ceil(Math.log2(n)));
    b.pos = new Float32Array(b.cap * 6); b.col = new Float32Array(b.cap * 6);
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(b.pos, 3).setUsage(THREE.DynamicDrawUsage));
    g.setAttribute('color', new THREE.BufferAttribute(b.col, 3).setUsage(THREE.DynamicDrawUsage));
    lines.geometry.dispose(); lines.geometry = g;
  };
  b.commit = (n) => {
    const g = lines.geometry; g.setDrawRange(0, n * 2);
    g.attributes.position.needsUpdate = true; g.attributes.color.needsUpdate = true;
  };
  b.ensure(1);
  return b;
}

export function createOverview(canvas, opts = {}) {
  const pal = { ...DEFAULT_PALETTE };
  for (const [k, v] of Object.entries(opts.palette || {})) if (v && String(v).trim()) pal[k] = String(v).trim();
  const C = {};
  for (const [k, v] of Object.entries(pal)) C[k] = new THREE.Color(v);
  const colorFor = (key) => C[key] || C.grey;
  const cssFor = (key) => pal[key] || pal.grey;
  const CODE_C = {};
  for (const [k, v] of Object.entries(CODE_COLORS)) CODE_C[k] = new THREE.Color(v);
  const LAYER_C = LAYER_COLORS.map((c) => new THREE.Color(c));
  const HOT = new THREE.Color('#ff7a14'), HOT2 = new THREE.Color('#fff0b0'), PINK = new THREE.Color('#ff4fd8');
  const MEM_C = new THREE.Color(MEMORY_COLOR).multiplyScalar(1.3);
  const HUB = V(BRAIN_HUB);
  const transparent = !!opts.transparent;
  const tmpC = new THREE.Color(), tmpV = new THREE.Vector3(), proj = new THREE.Vector3();

  // ===================================================================== setup
  const lite = transparent;           // compact view: same scene, lightened (RAM budget of the screen corner)
  // the composer renders into its own targets: canvas antialiasing only wastes memory in compact mode
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: !lite, alpha: transparent, powerPreference: 'high-performance' });
  renderer.setPixelRatio(lite ? 1 : Math.min(devicePixelRatio, 2));
  const scene = new THREE.Scene();
  if (transparent) {
    renderer.setClearColor(0x000000, 0);
  } else {
    scene.background = new THREE.Color('#030508');
    scene.fog = new THREE.FogExp2('#030508', FOG_DENSITY);
  }
  const camera = new THREE.PerspectiveCamera(55, 1, 1, 6000);
  camera.position.set(Math.sin(CAM_AZIMUTH), CAM_ELEV, Math.cos(CAM_AZIMUTH)).multiplyScalar(900);
  const controls = new OrbitControls(camera, canvas);
  controls.enableDamping = true; controls.dampingFactor = 0.06;
  controls.autoRotate = true; controls.autoRotateSpeed = AUTO_ROTATE;
  controls.minDistance = 60; controls.maxDistance = 2200;
  controls.enablePan = !transparent; controls.zoomToCursor = !transparent;
  // compact view: fixed framing; dragging moves the window (compact.js), it must not rotate the body
  if (transparent) { controls.enableRotate = false; controls.enableZoom = false; }
  let lastInteract = -1e9, autoFrame = true;
  controls.addEventListener('start', () => { controls.autoRotate = false; setFlight(null); autoFrame = false; lastInteract = performance.now(); wake(); });
  controls.addEventListener('end', () => { lastInteract = performance.now(); });

  const composer = new EffectComposer(renderer);
  composer.addPass(new RenderPass(scene, camera));
  // compact view: less halo (on the desktop, it veils the whole screen corner)
  const bloomBase = transparent ? BLOOM_STRENGTH * 0.5 : BLOOM_STRENGTH;
  const bloom = new UnrealBloomPass(new THREE.Vector2(256, 256), bloomBase, BLOOM_RADIUS, transparent ? 0.32 : BLOOM_THRESHOLD);
  composer.addPass(bloom);
  composer.addPass(new OutputPass());
  const dither = new ShaderPass(DitherShader);
  if (!(globalThis.__noDither)) composer.addPass(dither);   // __noDither: before/after comparison (dev)
  if (transparent) composer.addPass(new ShaderPass(AlphaFromGlowShader));

  const host = canvas.parentElement || document.body;
  const hostPosition = host.style.position;          // restored as is on destroy()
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
    if (autoFrame) frameAll(false);
  }
  const ro = new ResizeObserver(() => { resize(); requestRender(); });
  ro.observe(canvas);

  const GLOW = glowTexture([[0, 'rgba(255,255,255,1)'], [0.2, 'rgba(255,255,255,.55)'], [0.5, 'rgba(255,255,255,.12)'], [1, 'rgba(255,255,255,0)']]);
  const pxRatio = renderer.getPixelRatio();

  // ===================================================================== head, eyes, body
  const brain = createBrainDeco(THREE, { glowMap: GLOW, withDust: !transparent, lite });
  scene.add(brain.object3d);
  const eyes = createEyes(THREE, { hub: BRAIN_HUB, lite });
  scene.add(eyes.object3d);
  const body = createBody(THREE, { pxRatio, glowMap: GLOW, lite, mascot: opts.mascot });
  scene.add(body.object3d);
  let sk = skeleton(0);
  body.build(sk); body.setParts(sk);
  let activity = 0;
  function kick(amount = 1) { activity = Math.min(3, activity + amount); }

  // CLAUDE.md: the former collar becomes the heart's halo (same semantics: flash + label)
  let ringItems = new Map();       // normalized path -> { id, label }
  function setRing(paths) {
    ringItems = new Map();
    for (const p of paths) {
      const id = String(p), parts = id.split(/[\\/]/).filter(Boolean);
      ringItems.set(norm(id), { id, label: parts.length > 1 ? `${parts[parts.length - 2]}\\${parts[parts.length - 1]}` : id });
    }
  }
  function lightRing(path) {
    const r = ringItems.get(norm(path)); if (!r) return false;
    body.flashHalo(C.cyan); kick(0.4);
    if (isPaused()) return true;
    markActive();
    ripple(body.claude, C.cyan, 30, 0.8);
    showLabel('r:' + r.id, () => body.claude, r.label, pal.cyan, EVENT_LABEL_MS);
    return true;
  }

  // session satellites: orbiting Claude, at the base of the brain
  const satGroup = new THREE.Group(); scene.add(satGroup);
  let sats = new Map();            // session key -> { id, sprite, dot }
  function addSat(id) {
    if (sats.has(id)) return;
    const sprite = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color: new THREE.Color(colorOf(id)), transparent: true, opacity: 0.55, blending: THREE.AdditiveBlending, depthWrite: false }));
    sprite.scale.setScalar(12);
    const dot = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color: 0xffffff, transparent: true, opacity: 0.85, blending: THREE.AdditiveBlending, depthWrite: false }));
    dot.scale.setScalar(4);
    satGroup.add(sprite, dot);
    sats.set(id, { id, sprite, dot });
  }
  function removeSat(id) {
    const S = sats.get(id); if (!S) return;
    satGroup.remove(S.sprite, S.dot); S.sprite.material.dispose(); S.dot.material.dispose(); sats.delete(id);
  }
  function setSatellites(keys) {
    const want = new Set(keys);
    for (const id of [...sats.keys()]) if (!want.has(id)) removeSat(id);
    for (const id of want) addSat(id);
    placeSatellites(clockT);
  }
  function placeSatellites(t) {
    const h = body.claude;
    for (const S of sats.values()) {
      const a = hrand(S.id, 21) * Math.PI * 2 + t * (0.5 + hrand(S.id, 22) * 0.3), r = CLAUDE_SAT_R * (0.9 + hrand(S.id, 23) * 0.3);
      S.sprite.position.set(h.x + Math.cos(a) * r, h.y + Math.sin(a * 1.3) * 8, h.z + Math.sin(a) * r * 0.7); S.dot.position.copy(S.sprite.position);
    }
  }

  // ===================================================================== code tree (inside the brain)
  let treeRootLabel = '';
  let tree = [];                    // { id, name, isDir, depth, parent, pos, from, target, cw, pulse, pulseColor, heat, born, fresh }
  const treeIndex = new Map();
  let treeMoveT = 1;                // 0..1: position interpolation after a shape change
  let treeActive = true;
  const nodeMat = new THREE.ShaderMaterial({
    transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    uniforms: { uPx: { value: pxRatio } },
    vertexShader: `uniform float uPx; attribute vec3 aColor; attribute float aSize; varying vec3 vC;
      void main(){ vC=aColor; vec4 mv=modelViewMatrix*vec4(position,1.); gl_PointSize=aSize*uPx*(360./max(-mv.z,1e-3)); gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `varying vec3 vC; void main(){ float d=length(gl_PointCoord-.5)*2.; if(d>1.) discard;
      float core=smoothstep(.45,.0,d); float halo=pow(1.-d,2.)*.55; gl_FragColor=vec4(vC*(core*1.6+halo), core+halo); }`,
  });
  const treePoints = new THREE.Points(new THREE.BufferGeometry(), nodeMat); treePoints.frustumCulled = false; scene.add(treePoints);
  const treeLinks = new THREE.LineSegments(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.25, blending: THREE.AdditiveBlending, depthWrite: false }));
  treeLinks.frustumCulled = false; scene.add(treeLinks);
  const tB = pointBuffers(treePoints), tL = segmentBuffers(treeLinks);

  function makeTreeNode(id, isDir) {
    const depth = id === '' ? 0 : id.split('/').length;
    return { id, name: id === '' ? '' : id.split('/').pop(), isDir: id === '' ? true : !!isDir, depth, parent: null, cw: 1,
      pos: new THREE.Vector3(), from: new THREE.Vector3(), target: new THREE.Vector3(),
      pulse: 0, pulseColor: new THREE.Color(), heat: 0, born: performance.now(), fresh: true };
  }
  function parentOf(id) {
    let p = id;
    for (;;) {
      if (p === '') return null;
      const i = p.lastIndexOf('/'); p = i < 0 ? '' : p.slice(0, i);
      if (treeIndex.has(p)) return treeIndex.get(p);
    }
  }
  /** Leaves on the brain surface (Hilbert order), folders pulled inward, root at the hub. */
  function layoutTree(animate) {
    for (const n of tree) n.parent = parentOf(n.id);
    const idx = new Map(tree.map((n, i) => [n, i]));
    const out = layoutBrainTree(tree.map((n) => ({ id: n.id, parent: n.parent ? idx.get(n.parent) : -1, isDir: n.isDir, depth: n.depth })));
    tree.forEach((n, i) => { n.target.set(out.pos[i].x, out.pos[i].y, out.pos[i].z); n.cw = out.cw[i]; });
    for (const n of [...tree].sort((a, b) => a.depth - b.depth)) {   // parents first: a new node starts from its parent
      if (!animate) { n.pos.copy(n.target); n.from.copy(n.target); n.fresh = false; continue; }
      if (n.fresh) { n.pos.copy(n.parent ? n.parent.pos : n.target); n.fresh = false; }
      n.from.copy(n.pos);
    }
    treeMoveT = animate ? 0 : 1;
    tB.ensure(tree.length); tL.ensure(tree.length);
    treeActive = true;
  }
  function setTree(dto = {}) {
    if (destroyed) return false;
    treeRootLabel = String(dto.root ?? '');
    const old = new Map(treeIndex);
    tree = []; treeIndex.clear();
    const add = (id, isDir) => {
      if (treeIndex.has(id) || tree.length >= MAX_TREE) return;
      const n = old.get(id) || makeTreeNode(id, isDir);
      n.isDir = id === '' ? true : !!isDir;
      tree.push(n); treeIndex.set(id, n);
    };
    add('', true);
    for (const d of dto.nodes || []) if (d && typeof d.id === 'string') add(d.id, d.isDir);
    layoutTree(old.size > 0);
    if (hovered?.type === 'tree' && !treeIndex.has(hovered.id)) setHovered(null);
    requestRender();
  }
  function applyTreeDiff(diff = {}) {
    if (destroyed) return false;
    if (!treeIndex.has('')) setTree({ root: treeRootLabel, nodes: [] });
    let changed = false;
    const gone = (diff.removed || []).filter((id) => typeof id === 'string' && id !== '');
    if (gone.length) {
      const set = new Set(gone);
      const dead = (id) => { for (let p = id; p; p = p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '') if (set.has(p)) return true; return false; };
      const keep = tree.filter((n) => !dead(n.id));
      if (keep.length !== tree.length) {
        for (const n of tree) if (dead(n.id)) treeIndex.delete(n.id);
        tree = keep; changed = true;
      }
    }
    for (const d of diff.added || []) {
      if (!d || typeof d.id !== 'string' || d.id === '' || treeIndex.has(d.id) || tree.length >= MAX_TREE) continue;
      const n = makeTreeNode(d.id, d.isDir); tree.push(n); treeIndex.set(d.id, n); changed = true;
    }
    if (!changed) return;
    layoutTree(true);
    if (hovered?.type === 'tree' && !treeIndex.has(hovered.id)) setHovered(null);
    markActive(); requestRender();
  }
  function updateTree(dt, now) {
    if (!treeActive) return;
    if (treeMoveT < 1) treeMoveT = Math.min(1, treeMoveT + dt / 0.8);
    const k = easeInOut(treeMoveT);
    let busy = treeMoveT < 1;
    for (let i = 0; i < tree.length; i++) {
      const n = tree[i];
      n.pulse = Math.max(0, n.pulse - dt * 0.7);
      if (n.heat > 0) { n.heat *= Math.exp(-dt / 3); if (n.heat < 0.05) n.heat = 0; }   // short tail: ~10 s, then no more rewriting
      n.pos.lerpVectors(n.from, n.target, k);
      const heatN = 1 - Math.exp(-n.heat / 2.5);
      const L = n.isDir ? n.depth : n.depth - 1;
      tmpC.copy(LAYER_C[Math.max(0, Math.min(L, LAYER_C.length - 1))]).multiplyScalar(n.isDir ? 0.9 : 0.55);
      if (heatN > 0) { tmpC.lerp(HOT, Math.min(1, heatN * 1.1)); tmpC.lerp(HOT2, Math.max(0, heatN - 0.6)); tmpC.multiplyScalar(1 + heatN * 0.5); }
      if (n.pulse > 0) tmpC.lerp(n.pulseColor, n.pulse).multiplyScalar(1 + n.pulse * 0.8);
      const grow = Math.min(1, (now - n.born) / 800);
      if (n.pulse > 0 || n.heat > 0 || grow < 1) busy = true;
      const size = n.depth === 0 ? 0 : Math.max(2, 44 * Math.pow(0.5, n.depth - 1) * (n.isDir ? n.cw : 0.45)) * (1 + heatN * 0.45 + n.pulse * 0.8);
      tB.pos[i * 3] = n.pos.x; tB.pos[i * 3 + 1] = n.pos.y; tB.pos[i * 3 + 2] = n.pos.z;
      tB.col[i * 3] = tmpC.r; tB.col[i * 3 + 1] = tmpC.g; tB.col[i * 3 + 2] = tmpC.b;
      tB.size[i] = size * grow;
      const o = i * 6, p = n.parent;
      if (p) {
        const from = p.depth === 0 ? tmpV.copy(n.pos).sub(HUB).setLength(10).add(HUB) : p.pos;
        tL.pos[o] = from.x; tL.pos[o + 1] = from.y; tL.pos[o + 2] = from.z;
        tL.pos[o + 3] = n.pos.x; tL.pos[o + 4] = n.pos.y; tL.pos[o + 5] = n.pos.z;
        const lc = LAYER_C[Math.max(0, Math.min(L, LAYER_C.length - 1))], lb = p.depth === 0 ? 0.4 : 0.22;
        tL.col[o] = lc.r * lb; tL.col[o + 1] = lc.g * lb; tL.col[o + 2] = lc.b * lb;
        tL.col[o + 3] = tmpC.r * 0.35; tL.col[o + 4] = tmpC.g * 0.35; tL.col[o + 5] = tmpC.b * 0.35;
      } else tL.pos.fill(0, o, o + 6);
    }
    tB.commit(tree.length); tL.commit(tree.length);
    treeActive = busy;
  }
  function treeLabel(n) { return n.id === '' ? (treeRootLabel || 'racine') : n.id; }

  /** The eyes take the activity color; one pulse per optic nerve up to the orb, which lights up. */
  let lastOptic = -1e9;
  function opticSignal(color) {
    eyes.pulse();
    const now = performance.now();
    if (now - lastOptic < OPTIC_GAP_MS || !eyes.opticPaths.length) return;
    lastOptic = now;
    for (const side of [0, 1]) {
      const path = eyes.opticPaths[side * 3 + Math.floor(Math.random() * 3)].map((p) => p.clone());
      beam(path, color.clone().multiplyScalar(0.7), 1.1 + side * 0.08, [{ at: path.length - 1, fn: (visual) => {
        brain.flashHub(PINK, 0.7);
        if (visual) ripple(HUB, PINK, 18, 0.6);
      } }], 0.2);
    }
  }

  /** Claude's activity on the code: the signal climbs the brainstem to the node, the eyes take on its color. */
  function codeActivity(ev = {}) {
    if (destroyed) return false;
    const kind = CODE_COLORS[ev.kind] ? ev.kind : 'think';
    const col = CODE_C[kind];
    eyes.activity(col); kick(0.6);
    const n = ev.id != null ? treeIndex.get(String(ev.id)) : null;
    if (n) { n.pulseColor.copy(col); n.heat = Math.min(2, n.heat + (kind === 'write' ? 1 : 0.5)); treeActive = true; }
    if (isPaused()) { if (n) n.pulse = 1; return !!n; }
    markActive();
    opticSignal(col);
    if (!n) return false;                                   // id missing: only the eyes and the heart react
    showLabel('c:' + n.id, () => n.pos, n.id === '' ? treeLabel(n) : n.name, CODE_COLORS[kind], EVENT_LABEL_MS);
    const chain = [];
    for (let p = n; p && p.depth > 0; p = p.parent) chain.unshift(p);
    const ox = (Math.random() - 0.5) * 16, oz = (Math.random() - 0.5) * 14, S = V(STEM), ST = V(STEM_TOP);
    const pts = [S.clone().add(tmpV.set(ox * 0.5, 0, oz * 0.5)), S.clone().lerp(ST, 0.5).add(tmpV.set(ox, 0, oz)), ST.clone().add(tmpV.set(ox * 0.8, 0, oz * 0.8)), HUB.clone()];
    const off = pts.length;
    for (const c of chain) pts.push(c.target.clone());
    const marks = [{ at: 3, fn: () => brain.flashHub(col, 0.35) }];
    if (!chain.length) marks[0].fn = () => { brain.flashHub(col, 0.5); n.pulse = 1; treeActive = true; };
    chain.forEach((c, j) => marks.push({ at: off + j, fn: (visual) => {
      c.pulseColor.copy(col); treeActive = true;
      if (c === n) { c.pulse = 1; if (visual) ripple(c.pos, col, 22, 0.8); } else { c.pulse = Math.max(c.pulse, 0.45); if (visual) ripple(c.pos, col, 12, 0.5); }
    } }));
    beam(pts, col, 0.35 + 0.22 * chain.length, marks, 0.29);
    return true;
  }

  // ===================================================================== ribcage (memory)
  let projects = [];                // { slug, label, count, index, anchor, memId, memFlash, memColor, hover, beads, pick, labelAt }
  let projIndex = new Map();        // slug (lowercase) -> project
  let beads = [];                   // { id, name, P, slot, colorKey, size, glow, base, flash, flashColor, write, born, fade, fading, pos }
  let beadById = new Map(), beadByNorm = new Map(), indexByNorm = new Map();   // MEMORY.md -> project
  const slots = createSlotAllocator();
  let beadsDirty = true;
  const beadMat = new THREE.ShaderMaterial({ uniforms: { uPx: { value: pxRatio } }, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending,
    vertexShader: `uniform float uPx; attribute vec3 aColor; attribute float aSize; varying vec3 vC; void main(){ vC=aColor; vec4 mv=modelViewMatrix*vec4(position,1.); gl_PointSize=aSize*uPx*(1100./max(-mv.z,1e-3)); gl_Position=projectionMatrix*mv; }`,
    fragmentShader: `varying vec3 vC; void main(){ float d=length(gl_PointCoord-.5)*2.; if(d>1.) discard; float core=smoothstep(.5,.0,d); float halo=pow(1.-d,2.)*.5; gl_FragColor=vec4(vC*(core*1.5+halo),core+halo); }` });
  const beadPoints = new THREE.Points(new THREE.BufferGeometry(), beadMat); beadPoints.frustumCulled = false; beadPoints.renderOrder = 3; scene.add(beadPoints);
  const bB = pointBuffers(beadPoints);
  const memNodePos = (P, out) => out.set(0, P.anchor.vert.y, P.anchor.vert.body.z + P.anchor.vert.r + 2);
  const beadSize = (b) => 4.5 + (Math.min(3, Math.max(1, b.size)) - 1) / 2 * 5;

  function placeBead(b) { body.beadPosition(b.P.anchor, b.slot, b.pos); }
  function makeBead(id, P, d) {
    const old = beadById.get(id);
    const b = old || { id, flash: 0, flashColor: new THREE.Color(), write: 0, born: performance.now() - 2000, fade: 1, fading: false, base: new THREE.Color(), pos: new THREE.Vector3(), hover: 0 };
    b.name = String(d.name || stem(id)); b.P = P;
    b.colorKey = d.colorKey; b.size = Number.isFinite(d.size) ? d.size : 1; b.glow = Number.isFinite(d.glow) ? d.glow : 1;
    b.base.copy(colorFor(d.colorKey)).multiplyScalar(0.55 + 0.45 * Math.min(1, Math.max(0, b.glow)));
    return b;
  }
  function setSpine(graph = {}) {
    if (destroyed) return false;
    const list = Array.isArray(graph.projects) ? graph.projects : [];
    const pBySlug = new Map(list.map((p) => [String(p.slug), p]));
    let order = Array.isArray(graph.spine) && graph.spine.length ? graph.spine.map(String)
      : [...list].sort((a, b) => b.count - a.count || String(a.slug).localeCompare(String(b.slug))).map((p) => String(p.slug));
    order = [...new Set(order)].slice(0, MAX_PROJECTS);
    sk = skeleton(order.length);
    body.build(sk); body.setParts(sk);
    const oldP = projIndex;
    projects = order.map((slug, i) => {
      const P = oldP.get(slug.toLowerCase()) || { memFlash: 0, memColor: new THREE.Color(), hover: 0 };
      const p = pBySlug.get(slug);
      Object.assign(P, { slug, label: String(p?.label ?? slug), index: i, anchor: projectAnchor(sk, i), memId: null, beads: [] });
      P.pick = body.pickPoints(P.anchor); P.labelAt = body.labelAnchor(P.anchor);
      return P;
    });
    projIndex = new Map(projects.map((P) => [P.slug.toLowerCase(), P]));
    const nodes = Array.isArray(graph.nodes) ? graph.nodes : [];
    const nextBeads = [], nextById = new Map(), want = new Map();
    indexByNorm = new Map();
    for (const d of nodes) {
      if (!d || d.id == null || d.ghost) continue;
      const P = projIndex.get(String(d.project ?? '').toLowerCase()); if (!P) continue;
      const id = String(d.id);
      if (d.isIndex) { P.memId = id; indexByNorm.set(norm(id), P); continue; }
      if (nextById.has(id)) continue;
      const b = makeBead(id, P, d); P.beads.push(b); nextBeads.push(b); nextById.set(id, b);
    }
    for (const P of projects) {
      const s = slots.assign(P.slug.toLowerCase(), P.beads.map((b) => b.id));
      for (const b of P.beads) { b.slot = s.get(b.id); placeBead(b); }
      P.count = pBySlug.get(P.slug)?.count ?? P.beads.length;
    }
    beads = nextBeads; beadById = nextById; beadByNorm = new Map(beads.map((b) => [norm(b.id), b]));
    bB.ensure(projects.length + beads.length);
    setRing((Array.isArray(graph.claudeMd) ? graph.claudeMd : []).map(String));
    setSatellites((Array.isArray(graph.sessions) ? graph.sessions : []).map(sessionKey).filter(Boolean));
    if (hovered && hovered.type !== 'tree' && !(hovered.type === 'bead' ? beadById.has(hovered.id) : projIndex.has(hovered.id.toLowerCase()))) setHovered(null);
    else if (hovered) applyHover(hovered);
    beadsDirty = true;
    if (autoFrame) frameAll(false);
    requestRender();
  }
  /** Memory not yet in the graph (creation): provisional bead, replaced at the next setSpine. */
  function provisionalBead(path) {
    if (isIndexPath(path)) return null;                         // MEMORY.md is the body, never a bead
    const P = projIndex.get(slugOfMemoryPath(path) || ''); if (!P) return null;
    const b = makeBead(String(path), P, { name: stem(path), colorKey: 'grey', size: 1, glow: 1 });
    b.born = performance.now();
    b.slot = slots.add(P.slug.toLowerCase(), b.id); placeBead(b);
    P.beads.push(b); beads.push(b); beadById.set(b.id, b); beadByNorm.set(norm(b.id), b);
    bB.ensure(projects.length + beads.length);
    return b;
  }
  function updateBeads(dt, now) {
    let busy = false;
    for (const P of projects) if (P.memFlash > 0) { P.memFlash = Math.max(0, P.memFlash - dt * 1.2); busy = true; }
    for (const b of beads) if (b.flash > 0 || b.write > 0 || b.fading && b.fade > 0 || now - b.born < 1200) busy = true;
    if (!busy && !beadsDirty) return false;
    beadsDirty = false;
    let i = 0;
    for (const P of projects) {
      memNodePos(P, tmpV);
      tmpC.copy(MEM_C).multiplyScalar(1 + P.hover * 0.6);
      if (P.memFlash > 0) tmpC.lerp(P.memColor, Math.min(1, P.memFlash) * 0.6).multiplyScalar(1 + P.memFlash * 2);
      bB.pos[i * 3] = tmpV.x; bB.pos[i * 3 + 1] = tmpV.y; bB.pos[i * 3 + 2] = tmpV.z;
      bB.col[i * 3] = tmpC.r; bB.col[i * 3 + 1] = tmpC.g; bB.col[i * 3 + 2] = tmpC.b;
      bB.size[i] = P.memId ? 9 * (1 + P.memFlash * 0.5) : 0;
      i++;
    }
    for (const b of beads) {
      b.flash = Math.max(0, b.flash - dt * 0.6);
      if (b.write > 0) b.write = Math.max(0, b.write - dt / 14);   // the write orange lasts ~14 s
      if (b.fading) b.fade = Math.max(0, b.fade - dt);
      const grow = Math.min(1, (now - b.born) / 1200);
      tmpC.copy(b.base).multiplyScalar(1 + b.hover * 1.5 + b.P.hover * 0.5);
      if (b.write > 0) { const w = Math.min(1, b.write * 3); tmpC.lerp(C.orange, w).multiplyScalar(1 + w * 1.5); }
      if (b.flash > 0) tmpC.lerp(b.flashColor, b.flash).multiplyScalar(1 + b.flash * 2.5);
      tmpC.multiplyScalar(b.fade);
      bB.pos[i * 3] = b.pos.x; bB.pos[i * 3 + 1] = b.pos.y; bB.pos[i * 3 + 2] = b.pos.z;
      bB.col[i * 3] = tmpC.r; bB.col[i * 3 + 1] = tmpC.g; bB.col[i * 3 + 2] = tmpC.b;
      bB.size[i] = b.fade > 0 ? beadSize(b) * grow * (1 + b.flash * 0.6) : 0;
      i++;
    }
    bB.commit(i);
    return busy;
  }

  /** Path of a memory pulse: hub -> stem -> cord -> the project's vertebra. */
  function cordPath(P) {
    const v = P.anchor.vert;
    const pts = [HUB.clone(), new THREE.Vector3(0, -28, -36), new THREE.Vector3(0, -52, -40)];
    for (let y = sk.C_TOP; y > v.y; y -= 16) pts.push(new THREE.Vector3(0, y, spineZ(y, sk)));
    pts.push(new THREE.Vector3(0, v.y, v.z));
    return pts;
  }
  const travelTo = (P, u = 0) => 0.6 + (sk.C_TOP - P.anchor.vert.y) / 500 + u * 0.5;
  function flashVertebra(P, col, visual) {
    P.memFlash = 1; P.memColor.copy(col); beadsDirty = true;
    body.flash(P.anchor.vert.part, col);
    if (P.anchor.rib) body.flash(P.anchor.rib.part, col, 0.8);
    if (visual) ripple(V(P.anchor.vert.body), col, 14, 0.6);
  }

  /** Recall / write / create / delete of a memory: brain -> cord -> vertebra -> rib -> bead. */
  function memPulse(b, kind) {
    const key = MEM_KIND_KEY[kind], col = colorFor(key), P = b.P;
    if (kind === 'recall' || kind === 'write') eyes.activity(col);
    kick(kind === 'recall' ? 0.6 : 0.9); body.hop();
    if (kind === 'create') { b.fade = 1; b.fading = false; b.born = performance.now(); }
    beadsDirty = true;
    const hit = (visual) => {
      if (beadById.get(b.id) !== b) return;
      b.flash = 1; b.flashColor.copy(col);
      if (kind === 'write') b.write = 1;
      if (kind === 'delete') { b.fading = true; if (!visual) b.fade = 0; }
      beadsDirty = true;
      if (visual) ripple(b.pos, col, kind === 'write' ? 14 : 10, 0.7);
    };
    if (isPaused()) { hit(false); flashVertebra(P, col, false); return; }
    markActive();
    showLabel('m:' + b.id, () => b.pos, b.name, cssFor(key), EVENT_LABEL_MS);
    const pts = cordPath(P), vAt = pts.length - 1;
    pts.push(...body.beadPath(P.anchor, b.slot), b.pos.clone());
    beam(pts, col, travelTo(P, beadU(b.slot)), [
      { at: vAt, fn: (visual) => flashVertebra(P, col, visual) },
      { at: pts.length - 1, fn: hit },
    ], 0.35);
  }
  /** Vertebra body (MEMORY.md, session opening): pulse along the cord, then flash of the body. */
  function bodyPulse(P, color) {
    kick(0.5);
    if (isPaused()) { flashVertebra(P, color, false); return; }
    markActive();
    showLabel('b:' + P.slug, () => memNodePos(P, tmpV), P.label, '', EVENT_LABEL_MS);
    const pts = cordPath(P);
    beam(pts, color, travelTo(P), [{ at: pts.length - 1, fn: (visual) => flashVertebra(P, color, visual) }], 0.35);
  }

  /** Same shape as `mem://event`: { kind, path, session, ts_ms, ... }. */
  function memoryEvent(e = {}) {
    if (destroyed) return false;
    const kind = e.kind, sk8 = sessionKey(e.session);
    if (sk8 && kind !== 'session_end' && !sats.has(sk8)) addSat(sk8);
    if (MEM_KINDS.has(kind)) {
      const route = routeMemoryPath(kind, e.path, {
        hasRib: (k) => beadByNorm.has(k), indexSlug: (k) => indexByNorm.get(k)?.slug, hasVertebra: (slug) => projIndex.has(slug.toLowerCase()),
      });
      const b = route.type === 'rib' ? beadByNorm.get(route.key) : route.type === 'provisional' ? provisionalBead(e.path) : null;
      if (b) { memPulse(b, kind); return true; }
      const P = route.type === 'body' ? projIndex.get(route.slug.toLowerCase()) : null;
      if (P) {
        if (kind === 'recall' || kind === 'write') eyes.activity(colorFor(MEM_KIND_KEY[kind]));
        bodyPulse(P, colorFor(MEM_KIND_KEY[kind])); return true;
      }
      kick(0.3); if (!isPaused()) markActive();               // hidden or unknown project: only the heart races
      return false;
    }
    if (kind === 'claude_md_load') return e.path ? lightRing(e.path) : false;
    if (kind === 'session_start') {
      const P = e.path ? projIndex.get(slugOfCwd(e.path)) : null;
      if (P) bodyPulse(P, C.violet); else { kick(0.3); if (!isPaused()) markActive(); }
      return !!P;
    }
    if (kind === 'session_end') { if (sk8) removeSat(sk8); requestRender(); return true; }
    return false;
  }

  // ===================================================================== effects
  const fx = [];
  function addFx(e) { fx.push(e); while (fx.length > MAX_FX) fx.shift().dispose(); }
  const beamVS = `varying vec2 vUv; void main(){ vUv=uv; gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.); }`;
  const beamFS = `uniform float uHead; uniform float uFade; uniform vec3 uColor; varying vec2 vUv;
    void main(){ float t=vUv.x; if(t>uHead) discard;
      float head=exp(-pow((uHead-t)*16.,2.)); float body=.3+.7*smoothstep(uHead-.7,uHead,t);
      float edge=1.-abs(vUv.y-.5)*2.;
      vec3 c=uColor*(body*1.1+head*3.5)*(0.6+edge*0.6);
      gl_FragColor=vec4(c,(body*.75+head)*uFade); }`;
  /**
   * Pulse along `pts`; marks = [{ at: index in pts, fn(visual) }]. Each mark is called once,
   * when the head passes, or when the effect is freed (visual = false) if it disappears before.
   */
  function beam(points, color, travel, marks = [], thick = 0.3) {
    const pts = points.length > 1 ? points : [points[0], points[0].clone().add(new THREE.Vector3(0, -1, 0))];
    const curve = new THREE.CatmullRomCurve3(pts, false, 'centripetal');
    let total = 0; const cum = [0];
    for (let i = 1; i < pts.length; i++) { total += pts[i].distanceTo(pts[i - 1]); cum.push(total); }
    const hops = marks.map((m) => ({ at: total > 0 ? cum[Math.min(m.at, cum.length - 1)] / total : 1, fn: m.fn, done: false }));
    const geo = new THREE.TubeGeometry(curve, Math.min(400, pts.length * 12 + 40), thick, 6, false);
    const mat = new THREE.ShaderMaterial({ transparent: true, depthWrite: false, depthTest: false, blending: THREE.AdditiveBlending,
      uniforms: { uHead: { value: 0 }, uFade: { value: 1 }, uColor: { value: color.clone().multiplyScalar(0.4) } }, vertexShader: beamVS, fragmentShader: beamFS });
    const mesh = new THREE.Mesh(geo, mat); mesh.frustumCulled = false; scene.add(mesh);
    const head = new THREE.Sprite(new THREE.SpriteMaterial({ map: GLOW, color, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, depthTest: false }));
    head.scale.setScalar(4.5); scene.add(head);
    const hold = 0.5, fade = 0.9;
    const fire = (visual) => { for (const hp of hops) if (!hp.done) { hp.done = true; hp.fn(visual); } };
    addFx({ t: 0,
      update(dt) {
        this.t += dt;
        const h = Math.min(1, this.t / travel); mat.uniforms.uHead.value = h;
        curve.getPointAt(h, head.position); head.material.opacity = h < 1 ? 0.6 : Math.max(0, 0.6 * (1 - (this.t - travel) / 0.25));
        for (const hp of hops) if (!hp.done && h >= hp.at) { hp.done = true; hp.fn(true); }
        if (this.t > travel + hold) mat.uniforms.uFade.value = Math.max(0, 1 - (this.t - travel - hold) / fade);
        return this.t <= travel + hold + fade;
      },
      dispose() { scene.remove(mesh, head); geo.dispose(); mat.dispose(); head.material.dispose(); fire(false); },
    });
  }
  const ringGeo = new THREE.RingGeometry(0.85, 1, 64);
  function ripple(pos, color, size = 20, dur = 0.9) {
    const m = new THREE.Mesh(ringGeo, new THREE.MeshBasicMaterial({ color, transparent: true, blending: THREE.AdditiveBlending, depthWrite: false, side: THREE.DoubleSide }));
    m.position.copy(pos); scene.add(m);
    addFx({ t: 0,
      update(dt) { this.t += dt; const k = this.t / dur; m.quaternion.copy(camera.quaternion); m.scale.setScalar(2 + k * size); m.material.opacity = Math.max(0, 1 - k); return k < 1; },
      dispose() { scene.remove(m); m.material.dispose(); },
    });
  }

  // ===================================================================== labels
  const labels = new Map();        // key -> { el, at, until }
  function showLabel(key, at, text, color, ms, cls = '') {
    let L = labels.get(key);
    if (!L) { const el = document.createElement('div'); labelsEl.appendChild(el); L = { el }; labels.set(key, L); }
    L.el.className = 'mc-lbl ' + cls; L.el.textContent = text; L.el.style.color = color || '';
    L.at = at; L.until = performance.now() + ms; L.el.style.opacity = 1;
  }
  function removeLabel(key) { const L = labels.get(key); if (L) { L.el.remove(); labels.delete(key); } }
  function updateLabels(now) {
    for (const [k, L] of labels) {
      if (now > L.until) { L.el.style.opacity = 0; if (now > L.until + 500) removeLabel(k); continue; }
      proj.copy(L.at()).project(camera);
      if (proj.z > 1) { L.el.style.display = 'none'; continue; }
      L.el.style.display = 'block';
      L.el.style.left = ((proj.x + 1) / 2 * W) + 'px';
      L.el.style.top = ((1 - proj.y) / 2 * H) + 'px';
    }
  }

  // ===================================================================== selection and hover
  const pickers = new Set(), vertebraCbs = new Set();
  const screenOf = (p) => { proj.copy(p).project(camera); return proj.z > 1 ? null : [(proj.x + 1) / 2 * W, (1 - proj.y) / 2 * H]; };
  /** Element under the screen point (CSS px): bead, then project (ribs, rays, vertebra body), then tree node. */
  function itemAt(mx, my, withTree) {
    let best = null, bd = BEAD_PICK_PX;
    for (const b of beads) {
      if (b.fade <= 0) continue;
      const s = screenOf(b.pos); if (!s) continue;
      const d = Math.hypot(s[0] - mx, s[1] - my); if (d < bd) { bd = d; best = { type: 'bead', id: b.id }; }
    }
    if (best) return best;
    bd = PROJECT_PICK_PX;
    for (const P of projects) {
      for (const p of [...P.pick, memNodePos(P, tmpV).clone()]) {
        const s = screenOf(p); if (!s) continue;
        const d = Math.hypot(s[0] - mx, s[1] - my); if (d < bd) { bd = d; best = { type: 'vertebra', id: P.slug }; }
      }
    }
    if (best || !withTree) return best;
    bd = TREE_PICK_PX;
    for (const n of tree) {
      if (n.depth === 0) continue;
      const s = screenOf(n.pos); if (!s) continue;
      const d = Math.hypot(s[0] - mx, s[1] - my); if (d < bd) { bd = d; best = { type: 'tree', id: n.id }; }
    }
    return best;
  }
  let downAt = null;
  const onPointerDown = (e) => { downAt = { x: e.clientX, y: e.clientY }; markActive(); };
  const onPointerUp = (e) => {
    if (!downAt || Math.hypot(e.clientX - downAt.x, e.clientY - downAt.y) > 5) { downAt = null; return; }
    downAt = null;
    if (e.button !== 0) return;
    const rc = canvas.getBoundingClientRect();
    const it = itemAt(e.clientX - rc.left, e.clientY - rc.top, false);
    if (it?.type === 'vertebra') { for (const cb of [...vertebraCbs]) cb(it.id); return; }
    const id = it?.type === 'bead' ? it.id : null;
    for (const cb of [...pickers]) cb(id);
  };
  const onWheel = () => markActive();
  let hoverAt = null, hoverDirty = false, hovered = null;
  const onPointerMove = (e) => {
    if (transparent) return;
    if (e.buttons) { if (hovered) setHovered(null); hoverAt = null; return; }
    const rc = canvas.getBoundingClientRect();
    hoverAt = { x: e.clientX - rc.left, y: e.clientY - rc.top }; hoverDirty = true; wake();
  };
  const onPointerLeave = () => { hoverAt = null; hoverDirty = false; setHovered(null); };
  /** Hover highlight: bead, project (vertebra + ribs). */
  function applyHover(it) {
    for (const P of projects) P.hover = 0;
    for (const b of beads) b.hover = 0;
    const b = it?.type === 'bead' ? beadById.get(it.id) : null;
    const P = b ? b.P : it?.type === 'vertebra' ? projIndex.get(it.id.toLowerCase()) : null;
    if (b) b.hover = 1;
    if (P) P.hover = 1;
    body.hover(P ? [P.anchor.vert.part, P.anchor.rib?.part] : []);
    beadsDirty = true;
  }
  function setHovered(it) {
    if ((it?.type ?? null) === (hovered?.type ?? null) && (it?.id ?? null) === (hovered?.id ?? null)) return;
    removeLabel('v:hover');
    hovered = it;
    canvas.style.cursor = it && it.type !== 'tree' ? 'pointer' : '';
    applyHover(it);
    if (it?.type === 'bead') { const b = beadById.get(it.id); if (b) showLabel('v:hover', () => b.pos, b.name, cssFor(b.colorKey), Infinity, 'mc-hover'); }
    else if (it?.type === 'vertebra') { const P = projIndex.get(it.id.toLowerCase()); if (P) showLabel('v:hover', () => P.labelAt, `${P.label} · ${P.count} ${P.count === 1 ? 'memory' : 'memories'}`, '', Infinity, 'mc-hover'); }
    else if (it?.type === 'tree') { const n = treeIndex.get(it.id); if (n) showLabel('v:hover', () => n.pos, treeLabel(n), '', Infinity, 'mc-hover'); }
    requestRender();
  }
  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointerup', onPointerUp);
  canvas.addEventListener('pointermove', onPointerMove);
  canvas.addEventListener('pointerleave', onPointerLeave);
  canvas.addEventListener('wheel', onWheel, { passive: true });
  function onPick(cb) { if (typeof cb === 'function') pickers.add(cb); return () => pickers.delete(cb); }
  function onVertebra(cb) { if (typeof cb === 'function') vertebraCbs.add(cb); return () => vertebraCbs.delete(cb); }

  // ===================================================================== framing
  let flight = null;
  /** Replaces the current flight; an interrupted flight notifies its waiter (`done(false)`). */
  function setFlight(f) { const old = flight; flight = f; if (old && old !== f) old.done?.(false); }
  /** Distance that makes a box (half-height, half-width) fit on screen. */
  function fitDistance(halfH, halfW, margin) {
    const tanH = Math.tan(THREE.MathUtils.degToRad(camera.fov / 2));
    return Math.max(halfH / tanH, halfW / (tanH * camera.aspect)) * margin;
  }
  /** Current view direction (keeps the azimuth chosen by the user). */
  const homeDir = () => new THREE.Vector3(Math.sin(CAM_AZIMUTH), CAM_ELEV, Math.cos(CAM_AZIMUTH)).normalize();
  const viewDir = () => { const d = camera.position.clone().sub(controls.target); return d.lengthSq() < 1 ? homeDir() : d.normalize(); };
  /** The whole silhouette: from the top of the brain to the bottom of the spine. */
  /** `home`: also returns to the initial angle (Recenter button), otherwise keeps the current view angle. */
  function frameAll(animate, home = false) {
    if (destroyed) return;
    const bottom = sk.bottom, c = new THREE.Vector3(0, (SCENE_TOP + bottom) / 2, -25);
    const dist = Math.min(controls.maxDistance, fitDistance((SCENE_TOP - bottom) / 2, SCENE_HALF_W, FIT));
    const pos = c.clone().addScaledVector(home ? homeDir() : viewDir(), dist);
    if (animate && !transparent) {
      setFlight({ p0: camera.position.clone(), p1: pos, t0: controls.target.clone(), t1: c, t: 0 });
      controls.autoRotate = false; lastInteract = performance.now();
    } else { setFlight(null); camera.position.copy(pos); controls.target.copy(c); }
    markActive();
  }
  function stepFlight(dt) {
    if (!flight) return;
    flight.t += dt;
    const k = easeInOut(Math.min(1, flight.t / FLY_S));
    camera.position.lerpVectors(flight.p0, flight.p1, k);
    controls.target.lerpVectors(flight.t0, flight.t1, k);
    if (flight.t >= FLY_S) { const f = flight; flight = null; f.done?.(true); }
  }
  /**
   * Flight to a vertebra and its ribs (before the dive into the project's galaxy). Promise: true on arrival,
   * false if the flight is impossible (compact, unknown slug, engine destroyed) or interrupted.
   */
  function flyToVertebra(slug) {
    return new Promise((resolve) => {
      const P = destroyed || transparent ? null : projIndex.get(String(slug ?? '').toLowerCase());
      if (!P) { resolve(false); return; }
      const v = P.anchor.vert, r = P.anchor.rib;
      const c = r ? new THREE.Vector3(0, v.y - r.drop * 0.5, (v.z + r.zc) / 2) : new THREE.Vector3(0, v.y - 14, v.z);
      const dist = Math.min(controls.maxDistance, Math.max(controls.minDistance, r ? fitDistance(r.drop / 2 + 30, r.a + 25, 1.1) : fitDistance(45, v.r * 2.3 + 95, 1.1)));
      autoFrame = false; controls.autoRotate = false; lastInteract = performance.now();
      setFlight({ p0: camera.position.clone(), p1: c.clone().addScaledVector(viewDir(), dist), t0: controls.target.clone(), t1: c, t: 0, done: resolve });
      markActive();
    });
  }
  /** Back to framing the whole silhouette (flight in full mode, immediate in compact). */
  function recenter() { if (destroyed) return; autoFrame = true; frameAll(true, true); }

  // ===================================================================== loop and frugality
  let fpsMode = 'auto', raf = 0, nextDue = 0, lastActive = -1e9, needRender = true, destroyed = false;
  const renderTimes = [];
  const clock = new THREE.Clock(); let clockT = 0;
  function markActive() { lastActive = performance.now(); wake(); }
  function requestRender() { needRender = true; wake(); }
  function isPaused() { return destroyed || fpsMode === 'paused' || document.hidden; }
  function currentMode(now) {
    if (isPaused()) return 'paused';
    return fx.length > 0 || flight || now - lastActive < IDLE_MS || now - lastInteract < IDLE_MS ? 'active' : 'idle';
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
    activity *= Math.exp(-dt * 0.8);
    const act = Math.min(1, activity);
    bloom.strength = bloomBase + act * (transparent ? 0.08 : 0.1);
    brain.update(dt, t, act);
    eyes.update(dt, t);
    body.update(dt, t, activity);
    placeSatellites(t);
    updateTree(dt, now);
    updateBeads(dt, now);
    if (fx.length) {
      const live = fx.splice(0), alive = [];
      for (const e of live) { if (e.update(dt)) alive.push(e); else e.dispose(); }
      fx.unshift(...alive); while (fx.length > MAX_FX) fx.shift().dispose();
    }
    if (!controls.autoRotate && !flight && now - lastInteract > IDLE_MS) controls.autoRotate = true;
    controls.autoRotateSpeed = AUTO_ROTATE + act * 0.6;
    stepFlight(dt);
    controls.update();
    composer.render();
    if (hoverDirty) { hoverDirty = false; setHovered(hoverAt ? itemAt(hoverAt.x, hoverAt.y, true) : null); }
    updateLabels(now);
  }
  resize();
  frameAll(false);
  wake();

  function debug() {
    const now = performance.now();
    while (renderTimes.length && now - renderTimes[0] > 2000) renderTimes.shift();
    const n = renderTimes.length;
    const fps = n > 1 ? (n - 1) / ((renderTimes[n - 1] - renderTimes[0]) / 1000) : 0;
    const screen = (p) => { proj.copy(p).project(camera); return [Math.round((proj.x + 1) / 2 * W), Math.round((1 - proj.y) / 2 * H)]; };
    let vertices = 0;
    scene.traverse((o) => { const g = o.geometry; if (g?.attributes?.position) vertices += (o.isInstancedMesh ? o.count : 1) * g.attributes.position.count; });
    return {
      fps: Math.round(fps * 10) / 10, mode: currentMode(now), treeCount: tree.length, ribCount: beads.length, beadCount: beads.length, fxCount: fx.length,
      geometries: renderer.info.memory.geometries, textures: renderer.info.memory.textures, drawCalls: renderer.info.render.calls, vertices,
      sessions: sats.size, collar: ringItems.size, eyeColor: '#' + eyes.color().getHexString(),
      heart: screen(body.heart.position), claude: screen(body.claude), beadsSample: beads.slice(0, 3).map((b) => ({ id: b.id, screen: screen(b.pos) })),
      vertebrae: projects.map((P) => ({ slug: P.slug, y: P.anchor.vert.y, kind: P.anchor.kind, ribs: P.beads.length, screen: screen(V(P.anchor.vert.body)) })),
    };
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
    canvas.style.cursor = '';
    controls.dispose();
    pickers.clear(); vertebraCbs.clear(); setFlight(null);
    while (fx.length) fx.pop().dispose();
    scene.traverse((o) => {
      if (o.geometry) o.geometry.dispose();
      if (o.material) (Array.isArray(o.material) ? o.material : [o.material]).forEach((m) => m.dispose());
    });
    brain.dispose(); eyes.dispose(); body.dispose();
    ringGeo.dispose(); GLOW.dispose();
    composer.passes.forEach((p) => p.dispose && p.dispose());
    composer.dispose(); renderer.dispose();
    labelsEl.remove(); labels.clear();
    host.style.position = hostPosition;
  }

  return { setMascot: (spec) => body.setMascot(spec), setTree, applyTreeDiff, setSpine, codeActivity, memoryEvent, onVertebra, onPick, setFps, recenter, flyToVertebra, destroy, debug };
}
