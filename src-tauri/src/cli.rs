//! Command line: `memory-core roots list|add <path>|remove <path>`. Runs before Tauri starts, edits
//! `settings.json` in the data folder and tells a running app to reload it.
//! Launch options: `memory-core [--compact] [--browser [--port N] [--no-open]]`.

use crate::code::{normalize_roots, vet_roots};
use crate::commands::SettingsDto;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

const USAGE: &str = "usage:\n  memory-core roots list\n  memory-core roots add <path>\n  memory-core roots remove <path>\n  memory-core --browser [--port N] [--no-open]";

/// How the app starts (everything not listed here is ignored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// `--compact`: open in compact mode (launch at startup).
    pub compact: bool,
    /// `--browser`: no window; serve the UI on `127.0.0.1:<port>` and open it in the default browser.
    pub browser: bool,
    /// `--port N` (1-65535), default 3636; also used by the tray's "Open in browser".
    pub port: u16,
    /// `--no-open`: serve without opening the browser.
    pub no_open: bool,
}

/// Launch options from the arguments (program name excluded).
pub fn parse_launch(args: &[String]) -> Result<Launch, String> {
    let mut launch = Launch { compact: false, browser: false, port: crate::web::DEFAULT_PORT, no_open: false };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let port_value = match a.as_str() {
            "--compact" => {
                launch.compact = true;
                continue;
            }
            "--browser" => {
                launch.browser = true;
                continue;
            }
            "--no-open" => {
                launch.no_open = true;
                continue;
            }
            "--port" => it.next().map(String::as_str),
            other => match other.strip_prefix("--port=") {
                Some(v) => Some(v),
                None => continue,
            },
        };
        launch.port = port_value
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or_else(|| format!("--port needs a number from 1 to 65535, got {}", port_value.unwrap_or("nothing")))?;
    }
    Ok(launch)
}

/// `Some(exit code)` when the arguments are a CLI command (the app must then exit), `None` to start the app.
pub fn run(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) != Some("roots") {
        if let Err(e) = parse_launch(args) {
            attach_parent_console();
            let mut out = console_out();
            let _ = writeln!(out, "{e}\n{USAGE}");
            return Some(2);
        }
        return None;
    }
    attach_parent_console();
    let paths = crate::live::Paths::from_env();
    let mut out = console_out();
    Some(run_with(args, &paths.data, paths.port, &mut out))
}

/// The command itself, with the data folder, the receiver port and the output injected.
pub fn run_with(args: &[String], data: &Path, port: u16, out: &mut dyn Write) -> i32 {
    let usage = |out: &mut dyn Write| {
        let _ = writeln!(out, "{USAGE}");
        2
    };
    let (Some("roots"), Some(sub)) = (args.first().map(String::as_str), args.get(1).map(String::as_str)) else {
        return usage(out);
    };
    let arg = args.get(2).map(String::as_str);
    if args.len() > 3 || (sub == "list") != arg.is_none() {
        return usage(out);
    }
    let mut settings = SettingsDto::load(data);
    match (sub, arg) {
        ("list", None) => {
            if settings.code_roots.is_empty() {
                let _ = writeln!(out, "no code roots");
            }
            for r in &settings.code_roots {
                let _ = writeln!(out, "{r}");
            }
            0
        }
        ("add", Some(path)) => {
            let (own, mut own_notices) = normalize_roots(&[path.to_string()]);
            // A new root must be an existing folder on a local drive (a saved duplicate is reported below).
            let (own, vet_notices) = vet_roots(own, &settings.code_roots, crate::live::drive_is_local);
            own_notices.extend(vet_notices);
            if own.is_empty() {
                for n in own_notices {
                    let _ = writeln!(out, "{n}");
                }
                return 1;
            }
            let mut list = settings.code_roots.clone();
            list.push(path.to_string());
            let (kept, notices) = normalize_roots(&list);
            for n in &notices {
                let _ = writeln!(out, "{n}");
            }
            let dup = settings.code_roots.iter().any(|r| loose_key(r) == loose_key(&own[0].to_string_lossy()));
            if dup || !kept.iter().any(|k| loose_key(&k.to_string_lossy()) == loose_key(&own[0].to_string_lossy())) {
                let _ = writeln!(out, "not added: {path}");
                return 1;
            }
            settings.code_roots = kept.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            finish(&settings, data, port, out, &format!("added: {}", own[0].display()))
        }
        ("remove", Some(path)) => {
            let key = loose_key(path);
            let before = settings.code_roots.len();
            settings.code_roots.retain(|r| loose_key(r) != key);
            if settings.code_roots.len() == before {
                let _ = writeln!(out, "not in the list: {path}");
                return 1;
            }
            finish(&settings, data, port, out, &format!("removed: {path}"))
        }
        _ => usage(out),
    }
}

fn finish(settings: &SettingsDto, data: &Path, port: u16, out: &mut dyn Write, done: &str) -> i32 {
    if let Err(e) = settings.save(data) {
        let _ = writeln!(out, "settings not saved: {e}");
        return 1;
    }
    let _ = writeln!(out, "{done}");
    if notify_running_app(port) {
        let _ = writeln!(out, "the running app reloaded its settings");
    } else {
        let _ = writeln!(out, "the app is not running: it will pick this up at next start");
    }
    0
}

fn loose_key(p: &str) -> String {
    let t = p.trim().trim_end_matches(['\\', '/']);
    if cfg!(windows) { t.to_lowercase().replace('/', "\\") } else { t.to_string() }
}

/// `POST /reload-settings` to the receiver; false when nothing answers 204.
fn notify_running_app(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let req = format!(
        "POST /reload-settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf.starts_with("HTTP/1.1 204")
}

#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: plain Win32 call without pointers; failing (no parent console) is fine.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

/// After `AttachConsole` the standard handles of a GUI-subsystem exe are still unset: write to `CONOUT$`.
fn console_out() -> Box<dyn Write> {
    #[cfg(windows)]
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(std::path::PathBuf::from("CONOUT$")) {
        return Box::new(f);
    }
    Box::new(std::io::stdout())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unused_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    fn cmd(data: &Path, port: u16, args: &[&str]) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::new();
        let code = run_with(&args, data, port, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn cli_roots_add_remove_list() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let port = unused_port();
        let code_dir = tempfile::tempdir().unwrap();
        for d in ["A", "B", "A/sub"] {
            std::fs::create_dir_all(code_dir.path().join(d)).unwrap();
        }
        let (a, b) = (code_dir.path().join("A").to_string_lossy().into_owned(), code_dir.path().join("B").to_string_lossy().into_owned());
        let (a, b) = (a.as_str(), b.as_str());
        assert_eq!(cmd(data, port, &["roots", "list"]).1.trim(), "no code roots");
        let (code, text) = cmd(data, port, &["roots", "add", a]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("will pick this up at next start"), "{text}");
        assert_eq!(cmd(data, port, &["roots", "add", b]).0, 0);
        assert_eq!(SettingsDto::load(data).code_roots, vec![a.to_string(), b.to_string()]);
        // A nested folder or a duplicate is refused with its notice: exit 1, list unchanged, no "added".
        let (code, text) = cmd(data, port, &["roots", "add", &format!("{a}{}sub", std::path::MAIN_SEPARATOR)]);
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("inside") && !text.contains("\nadded:") && !text.starts_with("added:") && !text.contains("next start"), "{text}");
        // Windows compares case-insensitively; everywhere a trailing separator is the same folder.
        let dup = if cfg!(windows) { a.to_lowercase() } else { format!("{a}/") };
        let (code, text) = cmd(data, port, &["roots", "add", &dup]);
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("duplicate") && !text.contains("\nadded:") && !text.starts_with("added:"), "{text}");
        assert_eq!(SettingsDto::load(data).code_roots.len(), 2);
        // A drive root and a relative path are refused with exit 1 and nothing saved.
        let (code, text) = cmd(data, port, &["roots", "add", if cfg!(windows) { r"C:\" } else { "/" }]);
        assert_eq!((code, text.contains("drive root")), (1, true), "{text}");
        assert_eq!(cmd(data, port, &["roots", "add", "rel/dir"]).0, 1);
        // A missing folder, a file and a network share are refused with the reason: exit 1, nothing saved.
        let file = code_dir.path().join("file.txt");
        std::fs::write(&file, "").unwrap();
        let missing = code_dir.path().join("missing").to_string_lossy().into_owned();
        for (bad, reason) in [(missing.as_str(), "not found"), (&*file.to_string_lossy(), "not found"), (if cfg!(windows) { r"\\server\share\code" } else { "//server/share/code" }, "network share")] {
            let (code, text) = cmd(data, port, &["roots", "add", bad]);
            assert_eq!(code, 1, "{bad}: {text}");
            assert!(text.contains(reason) && !text.contains("added:"), "{bad}: {text}");
        }
        assert_eq!(SettingsDto::load(data).code_roots.len(), 2, "nothing saved");
        let listed = cmd(data, port, &["roots", "list"]).1;
        assert_eq!(listed.lines().collect::<Vec<_>>(), vec![a, b]);
        assert_eq!(cmd(data, port, &["roots", "remove", &format!("{dup}{}", std::path::MAIN_SEPARATOR)]).0, 0);
        assert_eq!(SettingsDto::load(data).code_roots, vec![b.to_string()]);
        assert_eq!(cmd(data, port, &["roots", "remove", a]).0, 1, "already gone");
    }

    #[test]
    fn cli_usage_and_non_cli_args() {
        let tmp = tempfile::tempdir().unwrap();
        let port = unused_port();
        for bad in [&["roots"][..], &["roots", "frobnicate"], &["roots", "add"], &["roots", "list", "x"]] {
            let (code, text) = cmd(tmp.path(), port, bad);
            assert_eq!(code, 2, "{bad:?}");
            assert!(text.contains("usage"));
        }
        assert_eq!(run(&["--compact".to_string()]), None);
        assert_eq!(run(&["--browser".to_string(), "--port".to_string(), "3737".to_string()]), None);
        assert_eq!(run(&[]), None);
        assert!(!tmp.path().join("settings.json").exists());
    }

    fn launch(args: &[&str]) -> Result<Launch, String> {
        parse_launch(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn launch_options() {
        let plain = launch(&[]).unwrap();
        assert_eq!(plain, Launch { compact: false, browser: false, port: 3636, no_open: false });
        assert!(launch(&["--compact"]).unwrap().compact);
        let b = launch(&["--browser"]).unwrap();
        assert!(b.browser && b.port == 3636 && !b.no_open);
        assert_eq!(launch(&["--browser", "--port", "3737"]).unwrap().port, 3737);
        assert_eq!(launch(&["--port=4000", "--browser", "--no-open"]).unwrap(), Launch { compact: false, browser: true, port: 4000, no_open: true });
        assert_eq!(launch(&["--something-else", "x"]).unwrap(), plain, "unknown arguments are ignored");
        for bad in [&["--browser", "--port"][..], &["--port", "0"], &["--port", "70000"], &["--port", "abc"], &["--port="]] {
            assert!(launch(bad).is_err(), "{bad:?}");
        }
        assert_eq!(run(&["--browser".to_string(), "--port".to_string(), "x".to_string()]), Some(2));
    }
}
