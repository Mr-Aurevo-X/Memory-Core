# Security policy: Memory Core

## Scope

Memory Core is a local Windows desktop app (Tauri v2, Rust, WebView2). It runs with normal user rights.
There is no server, no account, no telemetry and no update check: it makes no connection outside the
machine.

Local network use, always on `127.0.0.1`:

- `3535`: receiver for the events sent by `memcore-hook.exe` (the Claude Code hook relay) and for the
  settings reload asked by `memory-core roots …`;
- `3636` (or the `--port` you give): the page served in browser mode, only while browser mode is on;
- `3333`: client connection to a Neural Core brain, only if one is running.

Files written: `%LOCALAPPDATA%\MemoryCore\` and, only when you install, repair or remove the hooks,
`~/.claude/settings.json` (after a backup). Memory files, `CLAUDE.md` files and code folders are read only.

Covered: the source in <https://github.com/Mr-Aurevo-X/Memory-Core> and builds made from it. Modified copies
distributed by others are not covered.

## Reporting

Please report security problems **privately** with a GitHub Security Advisory:
<https://github.com/Mr-Aurevo-X/Memory-Core/security/advisories/new>

Do not open a public issue with exploit details. This is a one-person project: expect a first answer within a
few weeks.

## Hardening

- Browser mode binds `127.0.0.1` only. Every request needs a `Host` of `127.0.0.1:<port>` or
  `localhost:<port>` (against DNS rebinding); a request with an `Origin` must come from that same origin;
  `POST` needs `Content-Type: application/json`; on `/api/*`, a `Sec-Fetch-Site` header, when sent, must be `same-origin`.
  Only an allow-list of app commands is reachable.
- The hook receiver binds `127.0.0.1` only and refuses any request that carries an `Origin` header (that
  is, from a web page) or a `Host` other than the loopback address and its port.
- The interface is loaded from the app itself, under a Content Security Policy that blocks remote scripts;
  the app window cannot navigate away from it.
- Hook install changes only Memory Core's own entries in `~/.claude/settings.json`, after a backup, and
  refuses to touch a file that is not valid JSON.
- Mascot files: png, gif, svg, webp or json only, 2 MB at most; images are shown as data URLs, never run.
- From session transcripts, only paths, timestamps, session and tool ids and session titles are read, never
  message content.
