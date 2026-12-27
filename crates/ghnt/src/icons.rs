//! Safe user-local custom icon loader (`~/.config/ghnt/icons/`).
//!
//! Allows users to drop local `.svg`, `.png`, or `.webp` files for models, harnesses,
//! or engines without GHNT redistributing third-party trademarks in its MIT binary.
//! Files are base64-encoded as `data:` URIs and rendered strictly inside `<img>` tags,
//! satisfying `img-src 'self' data:` CSP and working offline in `ghnt export`.

use crate::config::expand_tilde;
use base64::Engine as _;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_ICON_BYTES: u64 = 64 * 1024;
const MAX_ICONS: usize = 128;

pub fn default_icons_dir() -> PathBuf {
    if let Ok(ov) = env::var("GHNT_ICONS_DIR") {
        if !ov.trim().is_empty() {
            return expand_tilde(ov.trim());
        }
    }
    let base = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| expand_tilde(s.trim()))
        .unwrap_or_else(|| expand_tilde("~/.config"));
    base.join("ghnt").join("icons")
}

fn normalize_slug(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn is_safe_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    if !lower.contains("<svg") {
        return false;
    }
    if lower.contains("<script")
        || lower.contains("javascript:")
        || lower.contains("<foreignobject")
        || lower.contains("onload=")
        || lower.contains("onerror=")
        || lower.contains("onclick=")
        || lower.contains("onmouseover=")
    {
        return false;
    }
    true
}

fn encode_icon_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let bytes = fs::read(path).ok()?;
    let mime = match ext.as_str() {
        "svg" => {
            if !is_safe_svg(&bytes) {
                return None;
            }
            "image/svg+xml"
        }
        "png" => {
            if !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
                return None;
            }
            "image/png"
        }
        "webp" => {
            if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
                return None;
            }
            "image/webp"
        }
        _ => return None,
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{mime};base64,{b64}"))
}

fn scan_dir(dir: &Path, prefix: Option<&str>, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for p in paths {
        if out.len() >= MAX_ICONS {
            break;
        }
        if !p.is_file() {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let slug = normalize_slug(stem);
        if slug.is_empty() {
            continue;
        }
        let Some(uri) = encode_icon_file(&p) else {
            continue;
        };
        let key = match prefix {
            Some(ns) => format!("{ns}/{slug}"),
            None => slug,
        };
        out.insert(key, uri);
    }
}

/// Load user-local custom icons from `dir` (flat `*.svg|png|webp` plus `models/`, `harnesses/`, `engines/`).
pub fn load_custom_icons(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !dir.is_dir() {
        return out;
    }
    for ns in ["models", "harnesses", "engines"] {
        let sub = dir.join(ns);
        if sub.is_dir() {
            scan_dir(&sub, Some(ns), &mut out);
        }
    }
    scan_dir(dir, None, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = env::temp_dir().join(format!("ghnt-icons-{tag}-{nanos}"));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn loads_valid_svgs_and_rejects_scripted_or_oversized_files() {
        let dir = tmp_dir("valid");
        fs::create_dir_all(dir.join("models")).unwrap();
        fs::create_dir_all(dir.join("harnesses")).unwrap();

        fs::write(
            dir.join("models/Mistral.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24"/></svg>"#,
        )
        .unwrap();
        fs::write(
            dir.join("harnesses/opencode.svg"),
            r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="8"/></svg>"#,
        )
        .unwrap();
        fs::write(
            dir.join("flat-custom.svg"),
            r#"<svg viewBox="0 0 16 16"><path d="M0 0h16v16H0z"/></svg>"#,
        )
        .unwrap();
        // Unsafe script SVG must be rejected
        fs::write(
            dir.join("models/evil.svg"),
            r#"<svg viewBox="0 0 24 24"><script>alert(1)</script></svg>"#,
        )
        .unwrap();
        // Unsafe onload SVG must be rejected
        fs::write(
            dir.join("models/evil2.svg"),
            r#"<svg onload="alert(1)" viewBox="0 0 24 24"></svg>"#,
        )
        .unwrap();
        // Oversized SVG (>64 KiB) must be rejected
        let big = format!("<svg>{}</svg>", "a".repeat(70 * 1024));
        fs::write(dir.join("models/huge.svg"), big).unwrap();

        let icons = load_custom_icons(&dir);
        assert!(icons.contains_key("models/mistral"));
        assert!(icons["models/mistral"].starts_with("data:image/svg+xml;base64,"));
        assert!(icons.contains_key("harnesses/opencode"));
        assert!(icons.contains_key("flat-custom"));
        assert!(!icons.contains_key("models/evil"));
        assert!(!icons.contains_key("models/evil2"));
        assert!(!icons.contains_key("models/huge"));

        let _ = fs::remove_dir_all(&dir);
    }
}
