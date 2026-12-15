//! Mascot slot: a bundled pixel sprite (`builtin:<name>`) or a user file (png gif svg webp json).

use serde::Serialize;
use serde_json::Value;
use std::path::Path;

/// Largest mascot file accepted.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;
const EXTENSIONS: [&str; 5] = ["png", "gif", "svg", "webp", "json"];

/// What the UI draws: a pixel sprite (`sprite` = parsed JSON) or an image (`url` = data URL).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MascotDto {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprite: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

fn parse_sprite(bytes: &[u8]) -> Result<MascotDto, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("mascot JSON is invalid: {e}"))?;
    if !v.is_object() {
        return Err("mascot JSON must be an object".into());
    }
    Ok(MascotDto { kind: "sprite".into(), sprite: Some(v), url: None })
}

static UI_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Remembers where the bundled mascots live: the Tauri resource dir when it has `mascots/`,
/// else the repo's `ui/` folder (development).
pub fn set_ui_dir(resource_dir: Option<&Path>) {
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("ui");
    let dir = resource_dir
        .filter(|d| d.join("mascots").is_dir())
        .map(Path::to_path_buf)
        .unwrap_or(dev);
    let _ = UI_DIR.set(dir);
}

/// Folder holding `mascots/`; before `set_ui_dir`, the development `ui/` folder.
pub fn ui_dir() -> std::path::PathBuf {
    UI_DIR.get().cloned().unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("ui"))
}

/// Names of the bundled mascots (`<ui_dir>/mascots/*.json`), sorted.
pub fn list_builtin(ui_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(ui_dir.join("mascots"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("json")).then(|| p.file_stem()?.to_str().map(String::from))?
        })
        .collect();
    v.sort();
    v
}

/// `builtin:<name>` or a file path -> what to draw. Every failure is a message for Settings.
pub fn load_mascot(value: &str, ui_dir: &Path) -> Result<MascotDto, String> {
    if let Some(name) = value.strip_prefix("builtin:") {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(format!("unknown built-in mascot: {name}"));
        }
        let file = ui_dir.join("mascots").join(format!("{name}.json"));
        let bytes = std::fs::read(&file).map_err(|_| format!("unknown built-in mascot: {name}"))?;
        return parse_sprite(&bytes);
    }
    let path = std::fs::canonicalize(value).map_err(|e| format!("mascot file not readable: {e}"))?;
    let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return Err("mascot file type not allowed (png, gif, svg, webp or json)".into());
    }
    let meta = std::fs::metadata(&path).map_err(|e| format!("mascot file not readable: {e}"))?;
    if !meta.is_file() {
        return Err("mascot path is not a file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err("mascot file is too big (2 MB at most)".into());
    }
    // Read through `take`: a file that grew after the size check is still capped.
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_BYTES + 1), &mut bytes))
        .map_err(|e| format!("mascot file not readable: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("mascot file is too big (2 MB at most)".into());
    }
    let mime = match ext.as_str() {
        "png" => "image/png",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => return parse_sprite(&bytes),
    };
    Ok(MascotDto { kind: "image".into(), sprite: None, url: Some(format!("data:{mime};base64,{}", base64(&bytes))) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn ui() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("mascots")).unwrap();
        fs::write(d.path().join("mascots").join("robot.json"), r##"{"frames":{"idle":["X"]},"palette":{"X":"#000000"}}"##).unwrap();
        d
    }

    #[test]
    fn builtin_reads_the_bundled_json() {
        let d = ui();
        let m = load_mascot("builtin:robot", d.path()).unwrap();
        assert_eq!(m.kind, "sprite");
        assert!(m.sprite.unwrap()["frames"]["idle"].is_array());
    }

    #[test]
    fn builtin_name_cannot_escape_the_folder() {
        let d = ui();
        assert!(load_mascot("builtin:../x", d.path()).is_err());
        assert!(load_mascot("builtin:a/b", d.path()).is_err());
        assert!(load_mascot("builtin:nope", d.path()).is_err());
    }

    #[test]
    fn rejects_wrong_extension_missing_and_big_files() {
        let d = ui();
        let exe = d.path().join("a.exe");
        fs::write(&exe, b"MZ").unwrap();
        assert!(load_mascot(exe.to_str().unwrap(), d.path()).unwrap_err().contains("type"));
        assert!(load_mascot(d.path().join("none.png").to_str().unwrap(), d.path()).is_err());
        let big = d.path().join("big.png");
        fs::write(&big, vec![0u8; MAX_BYTES as usize + 1]).unwrap();
        assert!(load_mascot(big.to_str().unwrap(), d.path()).unwrap_err().contains("big"));
    }

    #[test]
    fn images_become_data_urls_with_the_right_mime() {
        let d = ui();
        let svg = d.path().join("m.svg");
        fs::write(&svg, "<svg/>").unwrap();
        let m = load_mascot(svg.to_str().unwrap(), d.path()).unwrap();
        assert_eq!(m.kind, "image");
        assert!(m.url.unwrap().starts_with("data:image/svg+xml;base64,"));
        for (ext, mime) in [("png", "image/png"), ("gif", "image/gif"), ("webp", "image/webp")] {
            let p = d.path().join(format!("m.{ext}"));
            fs::write(&p, [1u8, 2, 3]).unwrap();
            let u = load_mascot(p.to_str().unwrap(), d.path()).unwrap().url.unwrap();
            assert!(u.starts_with(&format!("data:{mime};base64,")), "{u}");
        }
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"a"), "YQ==");
    }

    #[test]
    fn json_file_must_parse() {
        let d = ui();
        let ok = d.path().join("s.json");
        fs::write(&ok, r##"{"frames":{"idle":["X"]},"palette":{"X":"#000000"}}"##).unwrap();
        assert_eq!(load_mascot(ok.to_str().unwrap(), d.path()).unwrap().kind, "sprite");
        let bad = d.path().join("b.json");
        fs::write(&bad, "{nope").unwrap();
        assert!(load_mascot(bad.to_str().unwrap(), d.path()).is_err());
    }

    #[test]
    fn list_gives_builtin_names() {
        let d = ui();
        assert_eq!(list_builtin(d.path()), vec!["robot".to_string()]);
    }
}
