import test from 'node:test';
import assert from 'node:assert/strict';
import { routeMemoryPath, slugOfMemoryPath, isIndexPath, normPath } from '../../ui/engine/overview-route.js';

const ROOT = 'C:\\Users\\demo\\.claude\\projects\\';
const P = (slug, file) => `${ROOT}${slug}\\memory\\${file}`;
const ribs = new Set([normPath(P('D--Demo', 'a.md'))]);
const index = new Map([[normPath(P('D--Demo', 'MEMORY.md')), 'D--Demo']]);
const ctx = {
  hasRib: (n) => ribs.has(n),
  indexSlug: (n) => index.get(n),
  hasVertebra: (slug) => ['d--demo', 'd--demo-studio'].includes(slug.toLowerCase()),
};

test('known MEMORY.md: write / create / recall -> vertebra body, never a provisional rib', () => {
  for (const kind of ['write', 'create', 'recall', 'delete']) {
    assert.deepEqual(routeMemoryPath(kind, P('D--Demo', 'MEMORY.md'), ctx), { type: 'body', slug: 'D--Demo' }, kind);
  }
});

test('MEMORY.md absent from the graph but vertebra known (different case) -> body', () => {
  assert.deepEqual(routeMemoryPath('write', P('D--Demo-Studio', 'memory.MD'), ctx), { type: 'body', slug: 'd--demo-studio' });
});

test('MEMORY.md of an unknown project -> the mascot alone', () => {
  assert.deepEqual(routeMemoryPath('write', P('D--Other', 'MEMORY.md'), ctx), { type: 'hop' });
});

test('known memory -> its rib (normalized path)', () => {
  assert.deepEqual(routeMemoryPath('recall', P('D--Demo', 'a.md').toUpperCase(), ctx), { type: 'rib', key: normPath(P('D--Demo', 'a.md')) });
});

test('unknown memory: write/create -> provisional rib; recall/delete -> the mascot alone', () => {
  assert.deepEqual(routeMemoryPath('create', P('D--Demo', 'new.md'), ctx), { type: 'provisional', slug: 'd--demo' });
  assert.deepEqual(routeMemoryPath('write', P('D--Demo', 'new.md'), ctx), { type: 'provisional', slug: 'd--demo' });
  assert.deepEqual(routeMemoryPath('recall', P('D--Demo', 'new.md'), ctx), { type: 'hop' });
  assert.deepEqual(routeMemoryPath('delete', P('D--Demo', 'new.md'), ctx), { type: 'hop' });
});

test('unknown project, empty path or outside memory -> the mascot alone', () => {
  assert.deepEqual(routeMemoryPath('create', P('D--Other', 'x.md'), ctx), { type: 'hop' });
  assert.deepEqual(routeMemoryPath('write', null, ctx), { type: 'hop' });
  assert.deepEqual(routeMemoryPath('write', 'D:\\Demo\\src\\x.md', ctx), { type: 'hop' });
});

test('helpers: slugOfMemoryPath, isIndexPath', () => {
  assert.equal(slugOfMemoryPath(P('D--Demo', 'x.md')), 'd--demo');
  assert.equal(slugOfMemoryPath('D:/a/b.md'), null);
  assert.ok(isIndexPath(P('x', 'MEMORY.md')) && isIndexPath('a/memory.md') && !isIndexPath('a/memory-notes.md'));
});
