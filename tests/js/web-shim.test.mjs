import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const SRC = readFileSync(new URL('../../ui/web-shim.js', import.meta.url), 'utf8');

class FakeEventSource {
  static all = [];
  constructor(url) {
    this.url = url;
    this.handlers = new Map();
    this.readyState = 0;
    this.closed = false;
    FakeEventSource.all.push(this);
  }
  close() { this.closed = true; this.readyState = 2; }
  addEventListener(name, fn) {
    if (!this.handlers.has(name)) this.handlers.set(name, new Set());
    this.handlers.get(name).add(fn);
  }
  removeEventListener(name, fn) { this.handlers.get(name)?.delete(fn); }
  fire(name, data) {
    if (this.closed) return; // a closed EventSource dispatches nothing
    for (const fn of this.handlers.get(name) ?? []) fn({ type: name, data });
  }
}

function load({ tauri, path = '/index.html', reply } = {}) {
  FakeEventSource.all = [];
  const calls = [];
  const nav = [];
  const html = { style: {} };
  const timers = [];
  const win = {
    setTimeout: (fn, ms) => { timers.push({ fn, ms }); return timers.length; },
    __TAURI__: tauri,
    EventSource: FakeEventSource,
    location: { pathname: path, assign: (u) => nav.push(u) },
    document: { documentElement: html },
    fetch: async (url, opts) => {
      calls.push({ url, opts });
      const r = reply?.(url, opts) ?? { status: 200, body: 'null' };
      return { ok: r.status >= 200 && r.status < 300, status: r.status, text: async () => r.body };
    },
  };
  vm.runInNewContext(SRC, { globalThis: win, window: win, JSON, Promise, Error, encodeURIComponent });
  return { win, calls, nav, html, timers };
}

test('leaves an existing Tauri bridge alone', () => {
  const tauri = { core: { invoke: () => 'real' } };
  const { win } = load({ tauri });
  assert.equal(win.__TAURI__, tauri);
  assert.equal(FakeEventSource.all.length, 0);
});

test('invoke posts the args as JSON and returns the parsed reply', async () => {
  const { win, calls } = load({ reply: () => ({ status: 200, body: '{"shortcut":"Ctrl+Alt+M"}' }) });
  const out = await win.__TAURI__.core.invoke('get_memory', { path: 'C:\\a.md' });
  assert.deepEqual(out, { shortcut: 'Ctrl+Alt+M' });
  assert.equal(calls[0].url, '/api/get_memory');
  assert.equal(calls[0].opts.method, 'POST');
  assert.equal(calls[0].opts.headers['Content-Type'], 'application/json');
  assert.equal(calls[0].opts.body, '{"path":"C:\\\\a.md"}');
  await win.__TAURI__.core.invoke('get_graph');
  assert.equal(calls[1].opts.body, '{}', 'no args = empty object');
});

test('invoke rejects with the error string, like Tauri', async () => {
  const { win } = load({ reply: () => ({ status: 400, body: '{"error":"memory not found"}' }) });
  await assert.rejects(win.__TAURI__.core.invoke('get_memory', {}), (e) => e === 'memory not found');
  const { win: w2 } = load({ reply: () => ({ status: 403, body: '' }) });
  await assert.rejects(w2.__TAURI__.core.invoke('get_graph'), (e) => String(e).includes('403'));
});

test('listen shares one EventSource and passes { payload }', async () => {
  const { win } = load();
  const got = [];
  const un1 = await win.__TAURI__.event.listen('mem://brain', (e) => got.push(['a', e.payload]));
  await win.__TAURI__.event.listen('mem://graph', (e) => got.push(['b', e.payload]));
  assert.equal(FakeEventSource.all.length, 1);
  assert.equal(FakeEventSource.all[0].url, '/api/events');
  const es = FakeEventSource.all[0];
  es.fire('mem://brain', 'true');
  es.fire('mem://graph', '{"nodes":[]}');
  es.fire('mem://brain', 'not json');
  assert.deepEqual(got, [['a', true], ['b', { nodes: [] }]]);
  un1();
  es.fire('mem://brain', 'false');
  assert.equal(got.length, 2, 'unlisten removes the handler');
});

test('switch_mode navigates between the two pages without a request', async () => {
  const { win, calls, nav } = load();
  assert.equal(await win.__TAURI__.core.invoke('switch_mode', { mode: 'compact' }), null);
  await win.__TAURI__.core.invoke('switch_mode', { mode: 'full' });
  assert.deepEqual(nav, ['compact.html', 'index.html']);
  assert.equal(calls.length, 0);
  await assert.rejects(win.__TAURI__.core.invoke('switch_mode', { mode: 'x' }));
});

test('compact page gets a dark background in a browser', () => {
  assert.ok(load({ path: '/compact.html' }).html.style.background);
  assert.equal(load({ path: '/index.html' }).html.style.background, undefined);
});

test('switch_mode closes the stream before leaving the page', async () => {
  const { win, nav } = load();
  await win.__TAURI__.event.listen('mem://brain', () => {});
  await win.__TAURI__.core.invoke('switch_mode', { mode: 'compact' });
  assert.equal(FakeEventSource.all[0].closed, true);
  assert.deepEqual(nav, ['compact.html']);
});

test('a stream closed by the server is reopened after a backoff, with every listener', async () => {
  const { win, timers } = load();
  const got = [];
  await win.__TAURI__.event.listen('mem://brain', (e) => got.push(e.payload));
  await win.__TAURI__.event.listen('mem://graph', (e) => got.push(e.payload));
  const first = FakeEventSource.all[0];
  // A transient error while the browser retries by itself (CONNECTING): nothing to do.
  first.readyState = 0;
  first.fire('error', undefined);
  assert.equal(timers.length, 0);
  // Given up (CLOSED, e.g. a 503 or 403): one reopen is scheduled after a short delay.
  first.readyState = 2;
  first.fire('error', undefined);
  first.fire('error', undefined);
  assert.equal(timers.length, 1, 'one pending reopen at a time');
  assert.ok(timers[0].ms >= 500 && timers[0].ms <= 30000, `backoff ${timers[0].ms}`);
  timers[0].fn();
  assert.equal(FakeEventSource.all.length, 2);
  assert.equal(first.closed, true);
  const second = FakeEventSource.all[1];
  second.fire('mem://brain', 'true');
  second.fire('mem://graph', '{"n":1}');
  first.fire('mem://brain', 'false');
  assert.deepEqual(got, [true, { n: 1 }], 'listeners moved to the new stream only');
  // The backoff grows on repeated failures, and resets once the stream opens.
  second.readyState = 2;
  second.fire('error', undefined);
  assert.ok(timers[1].ms > timers[0].ms, 'grows');
  timers[1].fn();
  const third = FakeEventSource.all[2];
  third.readyState = 1;
  third.fire('open', undefined);
  third.readyState = 2;
  third.fire('error', undefined);
  assert.equal(timers[2].ms, timers[0].ms, 'reset after a successful open');
});
