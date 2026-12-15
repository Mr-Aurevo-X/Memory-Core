//! Browser mode: the same UI served on `http://127.0.0.1:<port>/` (loopback only), with the Tauri
//! commands of `API_ALLOW` as `POST /api/<command>` and the live events as server-sent events on
//! `GET /api/events`. Every request needs `Host` = `127.0.0.1:<port>` or `localhost:<port>` (no DNS
//! rebinding); an `Origin`, when sent, must be this very origin; `POST` needs a JSON content type (a
//! cross-site form or `no-cors` fetch cannot send one).

use crate::commands::{api, CodeEventDto, GraphDto, HealthDto, SettingsDto, TreeDiffDto, TreeDto};
use crate::live::{log, Emit, Live};
use memcore_core::events::MemEvent;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Default port of `memory-core --browser`.
pub const DEFAULT_PORT: u16 = 3636;

/// The commands the UI calls (and only those); everything else is 404.
pub const API_ALLOW: &[&str] = &[
    "get_graph",
    "get_health",
    "get_memory",
    "run_backfill",
    "hooks_status",
    "hooks_info",
    "hooks_install",
    "hooks_uninstall",
    "open_in_editor",
    "get_settings",
    "set_hidden_projects",
    "set_code_roots",
    "set_mascot",
    "get_mascot",
    "list_mascots",
    "brain_online",
    "search",
    "get_tree",
    "get_code_scan",
    "switch_mode",
];

/// Same policy as the app windows (`tauri.conf.json`), with `connect-src 'self'` for fetch and SSE.
pub const CSP: &str = "default-src 'self'; img-src 'self' data:; connect-src 'self'; \
    style-src 'self' 'unsafe-inline'; script-src 'self'; object-src 'none'; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";

const MAX_BODY: u64 = 1 << 20;
const MAX_IN_FLIGHT: usize = 16;
const MAX_SSE_CLIENTS: usize = 8;
/// Frames queued for one slow client before it is dropped (its `EventSource` reconnects).
const SSE_QUEUE: usize = 256;
const HEARTBEAT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------- pure checks

/// Host / Origin / method / content type check, before anything else is read.
pub fn request_allowed(host: Option<&str>, origin: Option<&str>, method: &str, content_type: Option<&str>, port: u16) -> bool {
    let Some(host) = host.map(|h| h.trim().to_ascii_lowercase()) else { return false };
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return false;
    }
    if let Some(o) = origin {
        if o.trim().to_ascii_lowercase() != format!("http://{host}") {
            return false;
        }
    }
    match method {
        "GET" | "HEAD" => true,
        "POST" => content_type.is_some_and(|c| {
            c.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("application/json")
        }),
        _ => false,
    }
}

/// One server-sent event; a payload line break starts a new `data:` line (the client joins them back).
pub fn sse_frame(name: &str, json: &str) -> String {
    let mut out = format!("event: {name}\n");
    for line in json.split('\n') {
        out.push_str("data: ");
        out.push_str(line.strip_suffix('\r').unwrap_or(line));
        out.push('\n');
    }
    out.push('\n');
    out
}

/// `Sec-Fetch-Site` check for `/api/*` (stream included): a browser that sends the header must say
/// `same-origin`, so a cross-site `<img>`/`<iframe>` (no Origin header) cannot reach the API or hold
/// stream slots. No header (non-browser clients) stays allowed; pages and files are not concerned.
pub fn fetch_site_allowed(path: &str, sec_fetch_site: Option<&str>) -> bool {
    if !path.starts_with("/api/") {
        return true;
    }
    sec_fetch_site.is_none_or(|v| v.trim().eq_ignore_ascii_case("same-origin"))
}

/// Asset name for a URL path: `/` = `index.html`; `None` for anything that is not a plain relative name.
fn asset_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/')?;
    if name.is_empty() {
        return Some("index.html");
    }
    let bad = name.contains(['\\', ':', '%']) || name.split('/').any(|s| s.is_empty() || s == "." || s == "..");
    (!bad).then_some(name)
}

// ---------------------------------------------------------------- events

/// Browser-mode event clients (at most `MAX_SSE_CLIENTS`, newest kept). Each one is a bounded queue
/// read by its connection thread.
#[derive(Default)]
pub struct SseHub {
    clients: Mutex<Vec<SyncSender<Arc<str>>>>,
}

impl SseHub {
    fn clients(&self) -> std::sync::MutexGuard<'_, Vec<SyncSender<Arc<str>>>> {
        self.clients.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_empty(&self) -> bool {
        self.clients().is_empty()
    }

    /// A new client, or `None` when the client limit is reached.
    /// A new client. At the limit the oldest one is evicted: its sender is dropped, so its stream
    /// thread ends and closes the connection (a live page reconnects); the newest clients always win.
    fn subscribe(&self) -> Receiver<Arc<str>> {
        let mut clients = self.clients();
        if clients.len() >= MAX_SSE_CLIENTS {
            let excess = clients.len() + 1 - MAX_SSE_CLIENTS;
            clients.drain(..excess);
        }
        let (tx, rx) = sync_channel(SSE_QUEUE);
        clients.push(tx);
        rx
    }

    /// Serialized once, queued for every client; closed or saturated clients are dropped.
    pub fn send(&self, name: &str, payload: &impl Serialize) {
        if self.is_empty() {
            return;
        }
        let Ok(json) = serde_json::to_string(payload) else { return };
        let frame: Arc<str> = sse_frame(name, &json).into();
        self.clients().retain(|c| c.try_send(frame.clone()).is_ok());
    }
}

/// The `Emit` side of browser mode: every emission goes to the SSE clients.
pub struct WebEmit(pub Arc<SseHub>);

impl Emit for WebEmit {
    fn graph(&self, g: &GraphDto) {
        self.0.send("mem://graph", g);
    }
    fn event(&self, e: &MemEvent) {
        self.0.send("mem://event", e);
    }
    fn brain(&self, online: bool) {
        self.0.send("mem://brain", &online);
    }
    fn health(&self, h: &HealthDto) {
        self.0.send("mem://health", h);
    }
    fn tree(&self, t: &TreeDto) {
        self.0.send("mem://tree", t);
    }
    fn tree_diff(&self, d: &TreeDiffDto) {
        self.0.send("mem://tree-diff", d);
    }
    fn code(&self, c: &CodeEventDto) {
        self.0.send("mem://code", c);
    }
    fn scan(&self, s: &memcore_core::codescan::CodeScan) {
        self.0.send("mem://scan", s);
    }
    fn settings(&self, s: &SettingsDto) {
        self.0.send("mem://settings", s);
    }
}

// ---------------------------------------------------------------- commands

fn arg<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null)).map_err(|e| format!("invalid argument `{key}`: {e}"))
}

fn to_json(v: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// Runs one allowed command with the same handlers as the Tauri commands (blocking ones included:
/// each request has its own thread).
fn call(live: &Live, cmd: &str, args: &Value) -> Result<Value, String> {
    match cmd {
        "get_graph" => to_json(live.graph()),
        "get_health" => to_json(live.health()),
        "get_memory" => to_json(api::get_memory(live, &arg::<String>(args, "path")?)?),
        "run_backfill" => to_json(live.backfill_now()),
        "hooks_status" => to_json(api::hooks_status(live)?),
        "hooks_info" => to_json(api::hooks_info(live)?),
        "hooks_install" => to_json(api::hooks_install(live)?),
        "hooks_uninstall" => to_json(api::hooks_uninstall(live)?),
        "open_in_editor" => {
            let path: String = arg(args, "path")?;
            api::open_in_editor(live, &path, |p| {
                tauri_plugin_opener::open_path(p, None::<&str>).map_err(|e| format!("cannot open: {e}"))
            })?;
            Ok(Value::Null)
        }
        "get_settings" => to_json(api::get_settings(live)),
        "set_hidden_projects" => to_json(api::set_hidden_projects(live, arg(args, "slugs")?)?),
        "set_code_roots" => to_json(api::set_code_roots(live, arg(args, "roots")?)?),
        "set_mascot" => to_json(api::set_mascot(live, arg(args, "value")?)?),
        "get_mascot" => to_json(api::get_mascot(live)?),
        "list_mascots" => to_json(api::list_mascots()),
        "brain_online" => to_json(live.lock().brain_online),
        "search" => to_json(api::search(live, &arg::<String>(args, "query")?)),
        "get_tree" => to_json(live.tree()),
        "get_code_scan" => to_json(live.code_scan()),
        // The page navigates by itself (web-shim.js); only the mode name is checked here.
        "switch_mode" => {
            let mode: String = arg(args, "mode")?;
            crate::tray::Mode::parse(&mode).ok_or_else(|| format!("unknown mode: {mode}"))?;
            Ok(Value::Null)
        }
        _ => Err(format!("unknown command: {cmd}")),
    }
}

// ---------------------------------------------------------------- server

type Assets = Arc<Mutex<dyn Fn(&str) -> Option<(Vec<u8>, String)> + Send>>;

fn header<'a>(req: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

fn h(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("static header")
}

fn respond(req: tiny_http::Request, status: u16, content_type: Option<&str>, body: Vec<u8>) {
    let mut res = tiny_http::Response::from_data(body)
        .with_status_code(status)
        .with_header(h("Content-Security-Policy", CSP))
        .with_header(h("X-Content-Type-Options", "nosniff"))
        .with_header(h("Cache-Control", "no-store"))
        .with_header(h("Referrer-Policy", "no-referrer"))
        .with_header(h("Cross-Origin-Resource-Policy", "same-origin"));
    if let Some(ct) = content_type {
        res = res.with_header(h("Content-Type", ct));
    }
    let _ = req.respond(res);
}

fn respond_json(req: tiny_http::Request, status: u16, v: &Value) {
    respond(req, status, Some("application/json"), serde_json::to_vec(v).unwrap_or_default());
}

fn path_of(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or_default()
}

/// Listens on `127.0.0.1:<port>` (0 = ephemeral) and returns the bound port. `assets` maps a name
/// (`index.html`, `engine/engine.js`, …) to its bytes and MIME type.
pub fn start_web(
    live: Live,
    assets: impl Fn(&str) -> Option<(Vec<u8>, String)> + Send + 'static,
    port: u16,
) -> io::Result<u16> {
    let server = tiny_http::Server::http(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).map_err(io::Error::other)?;
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(port);
    let assets: Assets = Arc::new(Mutex::new(assets));
    let in_flight = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new().name("memcore-web".into()).spawn(move || {
        for req in server.incoming_requests() {
            // Event streams live long: they are bounded by the client limit, not by `in_flight`.
            let stream = path_of(req.url()) == "/api/events";
            if !stream && in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
                in_flight.fetch_sub(1, Ordering::SeqCst);
                respond(req, 503, None, Vec::new());
                continue;
            }
            let (live, assets, slot) = (live.clone(), assets.clone(), in_flight.clone());
            let spawned = std::thread::Builder::new().name("memcore-web-req".into()).spawn(move || {
                handle(req, &live, &assets, port);
                if !stream {
                    slot.fetch_sub(1, Ordering::SeqCst);
                }
            });
            if spawned.is_err() {
                if !stream {
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                }
                log("browser-mode request ignored: thread unavailable");
            }
        }
    })?;
    Ok(port)
}

fn handle(mut req: tiny_http::Request, live: &Live, assets: &Assets, port: u16) {
    let method = req.method().as_str().to_ascii_uppercase();
    if !request_allowed(header(&req, "Host"), header(&req, "Origin"), &method, header(&req, "Content-Type"), port) {
        respond(req, 403, None, Vec::new());
        return;
    }
    let path = path_of(req.url()).to_string();
    if !fetch_site_allowed(&path, header(&req, "Sec-Fetch-Site")) {
        respond(req, 403, None, Vec::new());
        return;
    }
    if path == "/api/events" {
        if method == "GET" {
            serve_events(req, &live.web);
        } else {
            respond(req, 405, None, Vec::new());
        }
        return;
    }
    if let Some(cmd) = path.strip_prefix("/api/") {
        if !API_ALLOW.contains(&cmd) {
            respond_json(req, 404, &json!({ "error": "unknown command" }));
            return;
        }
        if method != "POST" {
            respond(req, 405, None, Vec::new());
            return;
        }
        let mut body = Vec::new();
        let args = match req.as_reader().take(MAX_BODY + 1).read_to_end(&mut body) {
            Err(e) => Err((400, format!("body not read: {e}"))),
            Ok(n) if n as u64 > MAX_BODY => Err((413, "body too large".to_string())),
            Ok(_) if body.iter().all(u8::is_ascii_whitespace) => Ok(json!({})),
            Ok(_) => match serde_json::from_slice::<Value>(&body) {
                Ok(v @ Value::Object(_)) => Ok(v),
                Ok(_) => Err((400, "the body must be a JSON object".to_string())),
                Err(e) => Err((400, format!("invalid JSON: {e}"))),
            },
        };
        match args.and_then(|a| call(live, cmd, &a).map_err(|e| (400, e))) {
            Ok(v) => respond_json(req, 200, &v),
            Err((status, e)) => respond_json(req, status, &json!({ "error": e })),
        }
        return;
    }
    if method == "POST" {
        respond(req, 405, None, Vec::new());
        return;
    }
    let found = asset_name(&path).and_then(|name| (assets.lock().unwrap_or_else(|p| p.into_inner()))(name));
    match found {
        Some((bytes, mime)) => respond(req, 200, Some(&mime), bytes),
        None => respond(req, 404, None, Vec::new()),
    }
}

/// `text/event-stream`, written by hand so that every frame is flushed at once.
fn serve_events(req: tiny_http::Request, hub: &SseHub) {
    let rx = hub.subscribe();
    let mut w = req.into_writer();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
        Content-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
        Cross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n\r\nretry: 3000\n\n"
    );
    let mut send = |text: &str| w.write_all(text.as_bytes()).and_then(|_| w.flush()).is_ok();
    if !send(&head) {
        return;
    }
    loop {
        let ok = match rx.recv_timeout(HEARTBEAT) {
            Ok(frame) => send(&frame),
            Err(RecvTimeoutError::Timeout) => send(": ping\n\n"),
            Err(RecvTimeoutError::Disconnected) => false,
        };
        if !ok {
            return; // dropping `rx`: the hub forgets this client at its next send
        }
    }
}

// ---------------------------------------------------------------- app side

/// Browser-mode server of the running app: started once, on the first request for it.
#[derive(Default)]
pub struct WebState {
    port: Mutex<Option<u16>>,
}

/// Starts the server if needed (on `port`; an already running one keeps its own), then opens
/// `http://127.0.0.1:<port>/` in the default browser when `open`. Returns the port in use.
pub fn serve_and_open(app: &AppHandle, port: u16, open: bool) -> Result<u16, String> {
    let state = app.state::<WebState>();
    let mut current = state.port.lock().unwrap_or_else(|p| p.into_inner());
    let port = match *current {
        Some(p) => p,
        None => {
            let live = app.state::<Live>().inner().clone();
            let handle = app.clone();
            let p = start_web(
                live,
                move |name| handle.asset_resolver().get(name.to_string()).map(|a| (a.bytes, a.mime_type)),
                port,
            )
            .map_err(|e| format!("browser mode unavailable on 127.0.0.1:{port}: {e}"))?;
            log(&format!("browser mode on http://127.0.0.1:{p}/"));
            *current = Some(p);
            p
        }
    };
    drop(current);
    if open {
        tauri_plugin_opener::open_url(format!("http://127.0.0.1:{port}/"), None::<&str>)
            .map_err(|e| format!("browser not opened: {e}"))?;
    }
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{CodeEventDto, GraphDto, HealthDto, TreeDiffDto, TreeDto};
    use crate::live::{Core, Emit, Paths};
    use memcore_core::events::MemEvent;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const P: u16 = 3636;

    #[test]
    fn request_allowed_table() {
        let json = Some("application/json");
        // Good host, both spellings, any case; GET with no Origin.
        assert!(request_allowed(Some("127.0.0.1:3636"), None, "GET", None, P));
        assert!(request_allowed(Some("localhost:3636"), None, "GET", None, P));
        assert!(request_allowed(Some("LocalHost:3636"), None, "GET", None, P));
        // Same-origin page requests.
        assert!(request_allowed(Some("127.0.0.1:3636"), Some("http://127.0.0.1:3636"), "POST", json, P));
        assert!(request_allowed(Some("localhost:3636"), Some("http://localhost:3636"), "GET", None, P));
        assert!(request_allowed(Some("127.0.0.1:3636"), None, "POST", Some("application/json; charset=utf-8"), P));
        // Evil host (DNS rebinding), wrong port, missing host.
        assert!(!request_allowed(Some("evil.example:3636"), None, "GET", None, P));
        assert!(!request_allowed(Some("127.0.0.1:3535"), None, "GET", None, P));
        assert!(!request_allowed(Some("127.0.0.1"), None, "GET", None, P));
        assert!(!request_allowed(None, None, "GET", None, P));
        // Evil or mismatched Origin, on every method.
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("https://evil.example"), "GET", None, P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("https://evil.example"), "POST", json, P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("null"), "POST", json, P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("http://localhost:3636"), "POST", json, P), "origin host != Host");
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("https://127.0.0.1:3636"), "GET", None, P), "https is another origin");
        assert!(!request_allowed(Some("127.0.0.1:3636"), Some("http://127.0.0.1:3636.evil.example"), "GET", None, P));
        // POST without a JSON content type (form posts, text/plain).
        assert!(!request_allowed(Some("127.0.0.1:3636"), None, "POST", None, P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), None, "POST", Some("text/plain"), P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), None, "POST", Some("application/x-www-form-urlencoded"), P));
        // Other methods are refused.
        assert!(!request_allowed(Some("127.0.0.1:3636"), None, "PUT", json, P));
        assert!(!request_allowed(Some("127.0.0.1:3636"), None, "DELETE", None, P));
    }

    #[test]
    fn allow_list_covers_the_ui_and_nothing_else() {
        let ui: Vec<String> = ["full.js", "compact.js"]
            .iter()
            .map(|f| std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../ui/").to_string() + f).unwrap())
            .collect();
        let mut called: Vec<String> = Vec::new();
        for src in &ui {
            for part in src.split("invoke(").skip(1) {
                let q = part.chars().next().unwrap();
                if q == '\'' || q == '"' {
                    let name: String = part[1..].chars().take_while(|c| *c != q).collect();
                    called.push(name);
                }
            }
        }
        // `hooks_install` / `hooks_uninstall` are called through a ternary; `hooks_status` is the
        // read-only half of `hooks_info`, kept for scripts.
        called.extend(["hooks_install", "hooks_uninstall", "hooks_status"].map(String::from));
        called.sort();
        called.dedup();
        let mut allow: Vec<String> = API_ALLOW.iter().map(|s| s.to_string()).collect();
        allow.sort();
        assert_eq!(allow, called, "API_ALLOW must be exactly what the UI invokes");
        assert_eq!(API_ALLOW.len(), 20);
    }

    #[test]
    fn every_allowed_command_has_a_handler() {
        let (_tmp, live) = test_live();
        for cmd in API_ALLOW {
            // Empty args: commands with parameters fail on the argument, never as unknown.
            if let Err(e) = call(&live, cmd, &serde_json::json!({})) {
                assert!(!e.starts_with("unknown command"), "{cmd}: {e}");
            }
        }
        assert!(call(&live, "nope", &serde_json::json!({})).unwrap_err().starts_with("unknown command"));
        assert!(!live.lock().paths.settings.exists(), "no hook written without the relay");
    }

    #[test]
    fn sse_hub_evicts_the_oldest_client_when_full() {
        let hub = SseHub::default();
        let rxs: Vec<_> = (0..MAX_SSE_CLIENTS + 3).map(|_| hub.subscribe()).collect();
        assert_eq!(hub.clients().len(), MAX_SSE_CLIENTS);
        hub.send("mem://brain", &true);
        for (i, rx) in rxs.iter().enumerate() {
            let got = rx.try_recv();
            if i < 3 {
                // Evicted: its sender is gone, so its stream thread ends and closes the connection.
                assert_eq!(got, Err(std::sync::mpsc::TryRecvError::Disconnected), "client {i}");
            } else {
                assert_eq!(got.as_deref(), Ok("event: mem://brain\ndata: true\n\n"), "client {i}");
            }
        }
    }

    #[test]
    fn fetch_site_table() {
        assert!(fetch_site_allowed("/api/events", None), "non-browser clients send none");
        assert!(fetch_site_allowed("/api/events", Some("same-origin")));
        assert!(fetch_site_allowed("/api/get_graph", Some("Same-Origin")));
        for site in ["cross-site", "same-site", "none", ""] {
            assert!(!fetch_site_allowed("/api/events", Some(site)), "{site}");
            assert!(!fetch_site_allowed("/api/get_settings", Some(site)), "{site}");
        }
        // Pages and files: typing the address sends `none`, which must keep working.
        assert!(fetch_site_allowed("/", Some("none")));
        assert!(fetch_site_allowed("/full.js", Some("cross-site")));
    }

    #[test]
    fn asset_names() {
        assert_eq!(asset_name("/"), Some("index.html"));
        assert_eq!(asset_name("/engine/engine.js"), Some("engine/engine.js"));
        for bad in ["", "x", "/../a", "/a/../b", "/a//b", "/./a", "/a\\b", "/C:/x", "/%2e%2e/x"] {
            assert_eq!(asset_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn sse_frame_format() {
        assert_eq!(sse_frame("mem://brain", "true"), "event: mem://brain\ndata: true\n\n");
        // A payload with a newline is split over several data lines (never ends the frame early).
        assert_eq!(sse_frame("mem://x", "{\"a\":\n1}"), "event: mem://x\ndata: {\"a\":\ndata: 1}\n\n");
        assert_eq!(sse_frame("mem://x", "a\r\nb"), "event: mem://x\ndata: a\ndata: b\n\n");
    }

    struct NoEmit;
    impl Emit for NoEmit {
        fn graph(&self, _: &GraphDto) {}
        fn event(&self, _: &MemEvent) {}
        fn brain(&self, _: bool) {}
        fn health(&self, _: &HealthDto) {}
        fn tree(&self, _: &TreeDto) {}
        fn tree_diff(&self, _: &TreeDiffDto) {}
        fn code(&self, _: &CodeEventDto) {}
    }

    fn test_live() -> (tempfile::TempDir, Live) {
        let tmp = tempfile::tempdir().unwrap();
        let projects = tmp.path().join(".claude").join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let paths = Paths {
            projects,
            settings: tmp.path().join("settings.json"),
            data: tmp.path().join("data"),
            hook_exe: tmp.path().join("memcore-hook.exe"),
            port: 0,
        };
        let (core, _) = Core::open(paths).unwrap();
        (tmp, Live::new(core, Arc::new(NoEmit)))
    }

    fn fake_assets(path: &str) -> Option<(Vec<u8>, String)> {
        match path {
            "index.html" => Some((b"<!doctype html><title>t</title>".to_vec(), "text/html".into())),
            "full.js" => Some((b"export {}".to_vec(), "text/javascript".into())),
            _ => None,
        }
    }

    /// One raw HTTP/1.1 request; returns (status, headers, body).
    fn http(port: u16, raw: &str) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut buf = String::new();
        let _ = s.read_to_string(&mut buf);
        let (head, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
        let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    fn get(port: u16, path: &str, extra: &str) -> (u16, String, String) {
        http(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}Connection: close\r\n\r\n"))
    }

    fn post(port: u16, cmd: &str, body: &str, extra: &str) -> (u16, String, String) {
        http(
            port,
            &format!(
                "POST /api/{cmd} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    #[test]
    fn web_server_routes() {
        let (_tmp, live) = test_live();
        let port = start_web(live, fake_assets, 0).unwrap();
        assert_ne!(port, 0);

        let (status, head, body) = get(port, "/", "");
        assert_eq!(status, 200, "{head}");
        assert!(body.contains("<title>t</title>"));
        assert!(head.to_ascii_lowercase().contains("content-security-policy: default-src 'self'"), "{head}");
        assert!(head.to_ascii_lowercase().contains("connect-src 'self'"), "{head}");
        assert_eq!(get(port, "/full.js", "").0, 200);
        assert_eq!(get(port, "/nope.js", "").0, 404);
        assert_eq!(get(port, "/../secret", "").0, 404);

        let (status, head, body) = post(port, "get_settings", "{}", "");
        assert_eq!(status, 200, "{head}{body}");
        assert!(head.to_ascii_lowercase().contains("content-type: application/json"), "{head}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["shortcut"], "Ctrl+Alt+M");

        // An empty body is an empty args object.
        assert_eq!(post(port, "brain_online", "", "").0, 200);
        assert_eq!(post(port, "not_allowed", "{}", "").0, 404);
        assert_eq!(post(port, "get_memory", "{\"path\":\"C:\\\\nope.md\"}", "").0, 400);
        let (status, _, body) = post(port, "get_memory", "{}", "");
        assert_eq!(status, 400);
        assert!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["error"].is_string(), "{body}");
        assert_eq!(post(port, "get_settings", "{not json", "").0, 400);
        let (status, _, body) = post(port, "switch_mode", "{\"mode\":\"compact\"}", "");
        assert_eq!((status, body.as_str()), (200, "null"));
        assert_eq!(post(port, "switch_mode", "{\"mode\":\"other\"}", "").0, 400);

        // Settings writes go through the same handlers.
        let (status, _, _) = post(port, "set_hidden_projects", "{\"slugs\":[\"B\",\"A\",\"A\"]}", "");
        assert_eq!(status, 200);
        let v: serde_json::Value = serde_json::from_str(&post(port, "get_settings", "{}", "").2).unwrap();
        assert_eq!(v["hiddenProjects"], serde_json::json!(["A", "B"]));

        // Foreign pages and rebound hosts: 403 everywhere, SSE included.
        let evil = "Origin: https://evil.example\r\n";
        assert_eq!(get(port, "/", evil).0, 403);
        assert_eq!(post(port, "get_settings", "{}", evil).0, 403);
        assert_eq!(get(port, "/api/events", evil).0, 403);
        let rebound = |path: &str| http(port, &format!("GET {path} HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n")).0;
        assert_eq!(rebound("/"), 403);
        assert_eq!(rebound("/api/events"), 403);
        // POST without JSON: refused before any handler runs.
        let form = http(port, &format!("POST /api/get_settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"));
        assert_eq!(form.0, 403);
        // A cross-site <img>/<iframe> to the API or the stream (no Origin sent): refused.
        assert_eq!(get(port, "/api/events", "Sec-Fetch-Site: cross-site\r\n").0, 403);
        assert_eq!(post(port, "get_settings", "{}", "Sec-Fetch-Site: same-site\r\n").0, 403);
        assert_eq!(post(port, "get_settings", "{}", "Sec-Fetch-Site: same-origin\r\n").0, 200);
        assert_eq!(get(port, "/", "Sec-Fetch-Site: none\r\n").0, 200);
        // GET on a command, POST on a file.
        assert_eq!(get(port, "/api/get_settings", "").0, 405);
        assert_eq!(post(port, "../index.html", "{}", "").0, 404);
    }

    #[test]
    fn sse_receives_emitted_events() {
        let (_tmp, live) = test_live();
        let port = start_web(live.clone(), fake_assets, 0).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "GET /api/events HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nAccept: text/event-stream\r\n\r\n").unwrap();
        let mut r = BufReader::new(s);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line);
        }
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.to_ascii_lowercase().contains("content-type: text/event-stream"), "{head}");
        let lower = head.to_ascii_lowercase();
        for h in ["content-security-policy: default-src 'self'", "referrer-policy: no-referrer", "cross-origin-resource-policy: same-origin"] {
            assert!(lower.contains(h), "{h} in {head}");
        }
        // The client is registered once the headers are out: emit until the frame shows up.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = String::new();
        let mut toggle = true;
        while Instant::now() < deadline && !seen.contains("event: mem://brain\ndata: true\n\n") {
            live.set_brain(toggle);
            toggle = !toggle;
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            seen.push_str(&line);
        }
        assert!(seen.contains("event: mem://brain\ndata: true\n\n"), "{seen:?}");
    }
}
