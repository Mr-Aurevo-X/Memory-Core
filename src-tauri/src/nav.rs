//! Navigation guard: webviews never leave the app origin (100 % local).

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime, Url};

/// The app origin: `tauri://localhost` or `http(s)://tauri.localhost` (Windows), without a port;
/// under `cargo tauri dev`, also the exact origin (scheme, host, port) of the dev server, `dev_url`.
/// `about:blank` is still allowed (empty local page, no request).
pub fn is_app_url(url: &Url, dev_url: Option<&Url>) -> bool {
    if url.as_str() == "about:blank" {
        return true;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if let Some(dev) = dev_url {
        if url.origin() == dev.origin() {
            return true;
        }
    }
    if url.port().is_some() {
        return false;
    }
    matches!(
        (url.scheme(), url.host_str()),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    )
}

/// Plugin that refuses (and reports) any navigation outside the app origin.
pub fn guard<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("memcore-nav-guard")
        .on_navigation(|webview, url| {
            let dev_url = if tauri::is_dev() { webview.config().build.dev_url.clone() } else { None };
            let ok = is_app_url(url, dev_url.as_ref());
            if !ok {
                eprintln!("[memcore] navigation refused: {url}");
            } else if cfg!(debug_assertions) {
                eprintln!("[memcore] navigation: {url}");
            }
            ok
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str, dev: Option<&str>) -> bool {
        let dev = dev.map(|d| Url::parse(d).unwrap());
        is_app_url(&Url::parse(s).unwrap(), dev.as_ref())
    }

    const EXTERNAL: [&str; 12] = [
        "https://evil.example/p",
        "http://evil.example/",
        "http://tauri.localhost.evil.example/",
        "http://tauri.localhost:8080/",
        "http://user@tauri.localhost/",
        "http://localhost/",
        "http://127.0.0.1:3333/",
        "tauri://evil.example/",
        "file:///C:/Windows/win.ini",
        "javascript:alert(1)",
        "data:text/html,<b>x</b>",
        "about:srcdoc",
    ];

    #[test]
    fn app_origin_only() {
        for s in [
            "tauri://localhost",
            "tauri://localhost/index.html",
            "http://tauri.localhost/",
            "https://tauri.localhost/index.html#x",
            "about:blank",
        ] {
            assert!(ok(s, None), "{s}");
        }
        for s in EXTERNAL {
            assert!(!ok(s, None), "{s}");
        }
        assert!(!ok("http://127.0.0.1:1430/", None), "dev server without dev_url");
    }

    #[test]
    fn dev_url_allows_only_its_exact_origin() {
        let dev = Some("http://127.0.0.1:1430/");
        assert!(ok("http://127.0.0.1:1430/", dev));
        assert!(ok("http://127.0.0.1:1430/dev/full-dev.html", dev));
        assert!(ok("tauri://localhost/", dev));
        for s in ["http://127.0.0.1:1431/", "https://127.0.0.1:1430/", "http://localhost:1430/", "http://u@127.0.0.1:1430/"] {
            assert!(!ok(s, dev), "{s}");
        }
        for s in EXTERNAL {
            assert!(!ok(s, dev), "{s}");
        }
    }
}
