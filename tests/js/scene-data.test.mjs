import test from 'node:test';
import assert from 'node:assert/strict';
import { overviewGraph, galaxyGraph, createReplayQueue } from '../../ui/scene-data.js';

const graph = {
  projects: [{ slug: 'Alpha', count: 2 }, { slug: 'Beta', count: 1 }],
  spine: ['Beta', 'Alpha'],
  nodes: [
    { id: 'a/MEMORY.md', project: 'Alpha', isIndex: true, mtype: 'unknown' },
    { id: 'a/x.md', project: 'Alpha', mtype: 'user' },
    { id: 'a/y.md', project: 'Alpha', mtype: 'feedback' },
    { id: 'ghost:Alpha:z', project: 'Alpha', ghost: 'missing', mtype: 'unknown' },
    { id: 'b/w.md', project: 'Beta', mtype: 'user' },
  ],
  edges: [{ from: 'a/x.md', to: 'a/y.md' }, { from: 'a/x.md', to: 'b/w.md' }, { from: 'a/y.md', to: 'ghost:Alpha:z' }],
  claudeMd: ['c'], sessions: ['s1'],
};

test('overview: a hidden project loses its vertebra, ribs and its place in the spine', () => {
  const g = overviewGraph(graph, { hidden: new Set(['Alpha']) });
  assert.deepEqual(g.projects.map((p) => p.slug), ['Beta']);
  assert.deepEqual(g.spine, ['Beta']);
  assert.deepEqual(g.nodes.map((n) => n.id), ['b/w.md']);
  assert.deepEqual(g.claudeMd, ['c']);
  assert.deepEqual(g.sessions, ['s1']);
});

test('overview: the type filter removes ribs but never the index (vertebra body)', () => {
  const g = overviewGraph(graph, { keep: (n) => n.mtype !== 'unknown' });
  assert.deepEqual(g.nodes.map((n) => n.id), ['a/MEMORY.md', 'a/x.md', 'a/y.md', 'b/w.md']);
  assert.deepEqual(g.spine, ['Beta', 'Alpha']);
});

test('overview: empty or partial graph accepted', () => {
  assert.deepEqual(overviewGraph(null), { projects: [], spine: [], nodes: [], edges: [] });
  assert.deepEqual(overviewGraph({ nodes: [] }).spine, []);
});

test('galaxy: a single project, internal links only (ghosts included)', () => {
  const g = galaxyGraph(graph, 'Alpha');
  assert.deepEqual(g.nodes.map((n) => n.id), ['a/MEMORY.md', 'a/x.md', 'a/y.md', 'ghost:Alpha:z']);
  assert.deepEqual(g.edges, [{ from: 'a/x.md', to: 'a/y.md' }, { from: 'a/y.md', to: 'ghost:Alpha:z' }]);
  const f = galaxyGraph(graph, 'Alpha', (n) => n.mtype !== 'feedback');
  assert.deepEqual(f.edges, []);
  assert.deepEqual(galaxyGraph(graph, 'Absent'), { nodes: [], edges: [] });
});

test('replay queue: closed, nothing is held; open, replays in order then closes', () => {
  const q = createReplayQueue();
  assert.equal(q.offer(1), false);
  q.hold();
  assert.equal(q.offer(1), true);
  assert.equal(q.offer(2), true);
  const out = [];
  q.release((x) => out.push(x));
  assert.deepEqual(out, [1, 2]);
  assert.equal(q.held, false);
  assert.equal(q.size, 0);
  assert.equal(q.offer(3), false);
});

test('replay queue: bounded in count and age', () => {
  let t = 0;
  const q = createReplayQueue({ max: 3, maxAgeMs: 100, now: () => t });
  q.hold();
  for (let i = 0; i < 5; i++) q.offer(i);
  assert.equal(q.size, 3);
  t = 50; q.offer('late');
  t = 120;
  const out = [];
  q.release((x) => out.push(x));
  assert.deepEqual(out, ['late']);
});

test('replay queue: a replay that triggers a new swap can reopen the queue', () => {
  const q = createReplayQueue();
  q.hold(); q.offer('a'); q.offer('b');
  const out = [];
  q.release((x) => { out.push(x); if (x === 'a') { q.hold(); } });
  // 'b' is still replayed (it had already left the queue); the queue is reopened for what follows
  assert.deepEqual(out, ['a', 'b']);
  assert.equal(q.held, true);
});
