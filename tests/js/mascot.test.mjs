import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parseSprite, createMascot } from '../../ui/engine/mascot.js';

const load = (name) => JSON.parse(readFileSync(new URL(`../../ui/mascots/${name}.json`, import.meta.url), 'utf8'));
const ok = () => ({ frames: { idle: ['.X.', 'XXX'] }, palette: { X: '#112233' } });

test('robot sprite is accepted with the three frames', () => {
  const s = parseSprite(load('robot'));
  assert.ok(s);
  assert.deepEqual(Object.keys(s.frames).sort(), ['blink', 'hop', 'idle']);
  assert.equal(s.frames.idle.length, 8);
  assert.equal(s.frames.idle[0].length, 9);
  assert.equal(s.frames.blink[3], '.BBBBBBB.');
  assert.equal(s.frames.hop[7], '.D.....D.');
});

test('a minimal sprite is accepted, scale defaults to 1', () => {
  const s = parseSprite(ok());
  assert.equal(s.scale, 1);
  assert.equal(parseSprite({ ...ok(), scale: 2 }).scale, 2);
});

test('rejects ragged rows', () => {
  assert.equal(parseSprite({ frames: { idle: ['.X.', 'XX'] }, palette: { X: '#000000' } }), null);
});

test('rejects frames of different widths', () => {
  assert.equal(parseSprite({ frames: { idle: ['.X.'], blink: ['.X'] }, palette: { X: '#000000' } }), null);
});

test('rejects a char missing from the palette', () => {
  assert.equal(parseSprite({ frames: { idle: ['.XY'] }, palette: { X: '#000000' } }), null);
});

test('rejects empty frames, missing idle, bad colors and non-objects', () => {
  assert.equal(parseSprite({ frames: { idle: [] }, palette: { X: '#000000' } }), null);
  assert.equal(parseSprite({ frames: { idle: [''] }, palette: { X: '#000000' } }), null);
  assert.equal(parseSprite({ frames: { blink: ['X'] }, palette: { X: '#000000' } }), null);
  assert.equal(parseSprite({ frames: { idle: ['X'] }, palette: { X: 'red' } }), null);
  assert.equal(parseSprite({ frames: { idle: ['X'] }, palette: { '.': '#000000' } }), null);
  assert.equal(parseSprite({ frames: { idle: ['X'] }, palette: { X: '#000000' }, scale: 0 }), null);
  assert.equal(parseSprite(null), null);
  assert.equal(parseSprite('x'), null);
});

test('createMascot(null) gives an empty group with inert methods', () => {
  const THREE = { Group: class { constructor() { this.children = []; } add(o) { this.children.push(o); } remove() {} } };
  const m = createMascot(THREE, null, { scale: 30 });
  assert.equal(m.object3d.children.length, 0);
  m.update(0.1, 0); m.hop(); m.dispose();
});

test('grid size is free: 9x8 robot and 11x5 sprite both parse', () => {
  const r = parseSprite(load('robot'));
  assert.equal(r.frames.hop.length, 8);
  const wide = parseSprite({ frames: { idle: ['XXXXXXXXXXX', 'XXXXXXXXXXX'] }, palette: { X: '#000000' } });
  assert.equal(wide.frames.idle[0].length, 11);
});

test('createMascot reports drawn: false for null and for an invalid sprite', () => {
  const THREE = { Group: class { constructor() { this.children = []; } add(o) { this.children.push(o); } remove() {} } };
  assert.equal(createMascot(THREE, null).drawn, false);
  assert.equal(createMascot(THREE, { kind: 'sprite', sprite: { frames: {}, palette: {} } }).drawn, false);
});
