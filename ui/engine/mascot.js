// Mascot at the base of the brain: a pixel sprite (JSON grid + palette) or an image, as a crisp sprite.
// No clock of its own: everything advances through update(dt). A null spec draws nothing.

const HOP_DURATION = 0.35;
const BLINK_DURATION = 0.15;
const FRAME_NAMES = ['idle', 'blink', 'hop'];
const HEX = /^#[0-9a-fA-F]{6}$/;

/**
 * Validates a pixel sprite: { frames: { idle, blink?, hop? }, palette: { <char>: '#rrggbb' }, scale? }.
 * A row is a string, '.' = empty, any other char = its palette color; every row of every frame has the
 * same width. Returns { frames, palette, scale } or null.
 */
export function parseSprite(obj) {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null;
  const { frames, palette } = obj;
  if (!frames || typeof frames !== 'object' || !palette || typeof palette !== 'object') return null;
  const pal = {};
  for (const [ch, color] of Object.entries(palette)) {
    if (ch.length !== 1 || ch === '.' || typeof color !== 'string' || !HEX.test(color)) return null;
    pal[ch] = color;
  }
  let scale = 1;
  if (obj.scale !== undefined) {
    if (typeof obj.scale !== 'number' || !Number.isFinite(obj.scale) || obj.scale <= 0) return null;
    scale = obj.scale;
  }
  const out = {};
  let width = 0;
  let height = 0;
  for (const name of FRAME_NAMES) {
    const rows = frames[name];
    if (rows === undefined) { if (name === 'idle') return null; continue; }
    if (!Array.isArray(rows) || rows.length === 0) return null;
    for (const r of rows) {
      if (typeof r !== 'string' || r.length === 0) return null;
      if (!width) width = r.length;
      if (r.length !== width) return null;
      for (const ch of r) if (ch !== '.' && !(ch in pal)) return null;
    }
    if (!height) height = rows.length;
    if (rows.length !== height) return null;
    out[name] = rows.slice();
  }
  return { frames: out, palette: pal, scale };
}

function drawFrame(rows, palette) {
  const h = rows.length, w = rows[0].length;
  const c = document.createElement('canvas');
  c.width = w; c.height = h;
  const x = c.getContext('2d');
  for (let j = 0; j < h; j++) {
    for (let i = 0; i < w; i++) {
      const ch = rows[j][i];
      if (ch === '.') continue;
      x.fillStyle = palette[ch];
      x.fillRect(i, j, 1, 1);
    }
  }
  return c;
}

const EMPTY = () => ({ drawn: false, hop() {}, update() {}, dispose() {} });

/**
 * spec: MascotDto { kind: 'sprite', sprite } | { kind: 'image', url } | null.
 * Returns { object3d, hop, update(dt, activity01), dispose, drawn } where `drawn` says whether something is on screen
 * (false for null, an invalid sprite, or an image that is loading or failed). A spec that does not validate draws nothing.
 */
export function createMascot(THREE, spec, { scale = 30 } = {}) {
  const group = new THREE.Group();
  if (!spec) return { object3d: group, ...EMPTY() };
  if (spec.kind === 'image') return createImage(THREE, group, spec.url, scale);
  const sprite = spec.kind === 'sprite' ? parseSprite(spec.sprite) : null;
  if (!sprite) return { object3d: group, ...EMPTY() };

  const textures = {};
  for (const [name, rows] of Object.entries(sprite.frames)) {
    const t = new THREE.CanvasTexture(drawFrame(rows, sprite.palette));
    t.magFilter = THREE.NearestFilter;
    t.minFilter = THREE.NearestFilter;
    t.generateMipmaps = false;
    t.colorSpace = THREE.SRGBColorSpace;
    textures[name] = t;
  }
  const rows = sprite.frames.idle;
  const aspect = rows.length / rows[0].length;
  const mat = new THREE.SpriteMaterial({ map: textures.idle, color: '#b0b0b0', transparent: true, opacity: 0.85, depthWrite: false, fog: false });
  const spr = new THREE.Sprite(mat);
  spr.renderOrder = 2;
  group.add(spr);

  let time = 0, hopT = -1, blinkT = -1, nextBlink = 3 + Math.random() * 5;
  const baseW = scale * sprite.scale, baseH = baseW * aspect;

  function hop() { hopT = 0; }

  function update(dt) {
    time += dt;
    nextBlink -= dt;
    if (nextBlink <= 0 && blinkT < 0) { blinkT = 0; nextBlink = 3 + Math.random() * 5; }
    if (blinkT >= 0) { blinkT += dt; if (blinkT >= BLINK_DURATION) blinkT = -1; }
    let lift = 0;
    if (hopT >= 0) {
      hopT += dt;
      if (hopT >= HOP_DURATION) hopT = -1;
      else lift = Math.sin((hopT / HOP_DURATION) * Math.PI) * baseH * 0.6;
    }
    const breath = 1 + 0.03 * Math.sin((time / 4) * Math.PI * 2);
    spr.scale.set(baseW * breath, baseH * breath, 1);
    spr.position.y = lift;
    const want = hopT >= 0 ? 'hop' : blinkT >= 0 ? 'blink' : 'idle';
    const frame = textures[want] ? want : 'idle';
    if (mat.map !== textures[frame]) { mat.map = textures[frame]; mat.needsUpdate = true; }
  }

  function dispose() {
    for (const t of Object.values(textures)) t.dispose();
    mat.dispose();
    group.remove(spr);
  }

  update(0, 0);
  return { object3d: group, drawn: true, hop, update, dispose };
}

function createImage(THREE, group, url, scale) {
  const mat = new THREE.SpriteMaterial({ color: '#ffffff', transparent: true, opacity: 0.9, depthWrite: false, fog: false });
  const spr = new THREE.Sprite(mat);
  spr.renderOrder = 2;
  spr.visible = false;               // until the image has loaded
  group.add(spr);
  let tex = null, aspect = 1, time = 0, hopT = -1, gone = false, loaded = false;
  const img = new Image();
  img.onload = () => {
    if (gone) return;
    aspect = (img.naturalHeight || 1) / (img.naturalWidth || 1);
    tex = new THREE.Texture(img);
    tex.colorSpace = THREE.SRGBColorSpace;
    tex.needsUpdate = true;
    mat.map = tex; mat.needsUpdate = true;
    spr.visible = true;
    loaded = true;
  };
  img.onerror = () => { if (!gone) console.warn('Memory Core: the mascot image could not be loaded'); };
  if (typeof url === 'string') img.src = url;

  function hop() { hopT = 0; }
  function update(dt) {
    time += dt;
    let lift = 0;
    if (hopT >= 0) {
      hopT += dt;
      if (hopT >= HOP_DURATION) hopT = -1;
      else lift = Math.sin((hopT / HOP_DURATION) * Math.PI) * scale * aspect * 0.6;
    }
    const breath = 1 + 0.03 * Math.sin((time / 4) * Math.PI * 2);
    spr.scale.set(scale * breath, scale * aspect * breath, 1);
    spr.position.y = lift;
  }
  function dispose() {
    gone = true;
    if (tex) tex.dispose();
    mat.dispose();
    group.remove(spr);
  }
  update(0);
  return { object3d: group, get drawn() { return loaded; }, hop, update, dispose };
}
