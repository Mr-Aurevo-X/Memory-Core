// Browser mode (`memory-core --browser`): outside Tauri there is no `window.__TAURI__`, so this
// classic script, loaded before the page modules, provides the two calls the pages use:
//   core.invoke(cmd, args) -> POST /api/<cmd> with the args as JSON (rejects with the error string)
//   event.listen(name, cb) -> one shared EventSource on /api/events, cb({ event, payload }),
//                             reopened with a backoff when the browser gives up on it
// `switch_mode` navigates between index.html and compact.html. Inside the app it does nothing.
(function (w) {
  'use strict';
  if (w.__TAURI__) return;

  const PAGES = { full: 'index.html', compact: 'compact.html' };
  const RETRY_MIN_MS = 1000;
  const RETRY_MAX_MS = 15000;
  const handlers = new Map(); // event name -> Set of EventSource listeners
  let source = null;
  let retryMs = RETRY_MIN_MS;
  let retryPending = false;

  // One stream per page. A transient error is retried by the browser itself (CONNECTING); a stream
  // it gave up on (CLOSED: non-200 answer, e.g. 403/503) is reopened here after a growing delay.
  function openSource() {
    if (source) source.close();
    const src = new w.EventSource('/api/events');
    source = src;
    for (const [name, set] of handlers) for (const fn of set) src.addEventListener(name, fn);
    src.addEventListener('open', () => { retryMs = RETRY_MIN_MS; });
    src.addEventListener('error', () => {
      if (src !== source || src.readyState !== 2 || retryPending) return;
      retryPending = true;
      const delay = retryMs;
      retryMs = Math.min(retryMs * 2, RETRY_MAX_MS);
      w.setTimeout(() => {
        retryPending = false;
        if (src === source) openSource();
      }, delay);
    });
    return src;
  }

  function closeSource() {
    if (source) source.close();
    source = null;
  }

  async function invoke(cmd, args) {
    if (cmd === 'switch_mode') {
      const page = PAGES[args && args.mode];
      if (!page) throw `unknown mode: ${args && args.mode}`;
      closeSource(); // free the server slot now rather than when the old page is torn down
      w.location.assign(page);
      return null;
    }
    const res = await w.fetch('/api/' + encodeURIComponent(cmd), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(args ?? {}),
    });
    const text = await res.text();
    let data = null;
    if (text) {
      try { data = JSON.parse(text); } catch (_) { data = text; }
    }
    if (!res.ok) {
      throw (data && typeof data === 'object' && typeof data.error === 'string') ? data.error : `HTTP ${res.status}`;
    }
    return data;
  }

  function listen(name, cb) {
    const fn = (ev) => {
      let payload;
      try { payload = JSON.parse(ev.data); } catch (_) { return; }
      cb({ event: name, payload });
    };
    if (!handlers.has(name)) handlers.set(name, new Set());
    handlers.get(name).add(fn);
    if (source) source.addEventListener(name, fn);
    else openSource();
    return Promise.resolve(() => {
      handlers.get(name)?.delete(fn);
      source?.removeEventListener(name, fn);
    });
  }

  w.__TAURI__ = { core: { invoke }, event: { listen } };

  // The compact page has a transparent background (desktop overlay); a browser tab needs a dark one.
  if (/compact\.html$/.test(w.location.pathname)) {
    w.document.documentElement.style.background = '#05070b';
  }
})(globalThis);
