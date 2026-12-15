import test from 'node:test';
import assert from 'node:assert/strict';
import { badgeCount, itemsOf, consigne, reasonOf, KINDS } from '../../ui/health-panel.js';

const h = (active) => ({
  items: [
    { kind: 'notRecalled', id: 'C:\\x\\a.md', name: 'a', project: 'p', detail: '', other: null },
    { kind: 'brokenLink', id: 'C:\\x\\b.md', name: 'b', project: 'p', detail: 'zz', other: null },
  ],
  coverageDays: active ? 45 : 12, notRecalledActive: active,
  counts: { notRecalled: 1, brokenLink: 1, orphan: 0, notInIndex: 0, duplicate: 0, missingPath: 0 },
});

test('the badge excludes "never recalled" when the history is too short', () => {
  assert.equal(badgeCount(h(false)), 1);
  assert.equal(badgeCount(h(true)), 2);
  assert.equal(badgeCount(null), 0);
});
test('notRecalled rows are hidden when inactive', () => {
  assert.equal(itemsOf(h(false), 'notRecalled').length, 0);
  assert.equal(itemsOf(h(true), 'notRecalled').length, 1);
});
test('one prompt per kind, with name and path', () => {
  for (const { kind } of KINDS) {
    const it = { kind, id: 'C:\\x\\a.md', name: 'a', project: 'p', detail: 'd', other: 'C:\\x\\o.md' };
    const c = consigne(it);
    assert.ok(c.includes('`a`') && c.includes('C:\\x\\a.md'), kind);
    assert.ok(reasonOf(it).length > 0);
  }
  assert.match(consigne({ kind: 'brokenLink', id: 'i', name: 'a', detail: 'zz' }), /\[\[zz\]\]/);
});
