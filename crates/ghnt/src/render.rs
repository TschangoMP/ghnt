//! Embedded Svelte 5 + uPlot web asset renderer (`rust-embed`) powering dual delivery:
//! - Live mode (`render_live_html` + `/assets/*`): tiny HTML shell + immutable hashed JS/CSS under strict `script-src 'self'` CSP.
//! - Offline export (`render_export_html`): zero-CDN single-file HTML built via `vite-plugin-singlefile` working over `file://`.

use base64::Engine as _;
use rust_embed::RustEmbed;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(RustEmbed)]
#[folder = "web-dist/"]
pub struct WebAssets;

const FAVICON_SVG: &[u8] = include_bytes!("../assets/favicon.svg");

pub fn safe_json_for_script<T: Serialize>(payload: &T) -> Result<String, String> {
    let raw = serde_json::to_string(payload).map_err(|e| format!("json serialize failed: {e}"))?;
    Ok(raw
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029"))
}

fn asset_text(name: &str) -> Result<String, String> {
    let f = WebAssets::get(name).ok_or_else(|| {
        format!("missing embedded web asset {name:?} (run: cd web && npm run build)")
    })?;
    String::from_utf8(f.data.into_owned()).map_err(|e| format!("invalid utf-8 in {name}: {e}"))
}

fn favicon_data_uri() -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(FAVICON_SVG);
    format!("data:image/svg+xml;base64,{b64}")
}

/// Render the live dashboard HTML shell referencing cacheable `/assets/*` bundles (strict CSP: no inline JS).
pub fn render_live_html<T: Serialize>(payload: &T) -> Result<String, String> {
    let html = asset_text("live/index.html")?;
    let embedded = safe_json_for_script(payload)?;
    Ok(html
        .replace("__USAGE_FAVICON_DATA_URI__", &favicon_data_uri())
        .replace("__USAGE_DATA_JSON__", &embedded))
}

/// Render a completely self-contained zero-CDN single-file offline HTML report (`ghnt export`).
pub fn render_export_html<T: Serialize>(payload: &T) -> Result<String, String> {
    let html = asset_text("export/index.html")?;
    let embedded = safe_json_for_script(payload)?;
    Ok(html
        .replace("__USAGE_FAVICON_DATA_URI__", &favicon_data_uri())
        .replace("__USAGE_DATA_JSON__", &embedded))
}

pub fn get_static_asset(path: &str) -> Option<(Vec<u8>, &'static str, String)> {
    let clean = path.strip_prefix('/').unwrap_or(path);
    if clean.is_empty()
        || clean.contains("..")
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains('\0')
    {
        return None;
    }
    let mime = match clean.rsplit('.').next().unwrap_or("") {
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        _ => return None,
    };
    let f = WebAssets::get(&format!("live/assets/{clean}"))?;
    let bytes = f.data.into_owned();
    let mut h = Sha256::new();
    h.update(&bytes);
    let etag = format!("W/\"{}\"", hex::encode(&h.finalize()[..8]));
    Some((bytes, mime, etag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_and_export_builds_satisfy_dual_delivery_and_zero_cdn_invariants() {
        let payload = serde_json::json!({
            "live": true,
            "tz": "UTC",
            "models": ["demo"],
            "clients": ["vibe"],
            "engines": ["basalt"],
            "vias": ["proxy"],
            "finishes": ["stop"],
            "records": [],
        });

        let live_html = render_live_html(&payload).expect("render live");
        assert!(!live_html.contains("__USAGE_"));
        assert!(live_html.contains("GHNT"));
        assert!(live_html.contains("/assets/ghnt-"));
        assert!(!live_html.contains("http://") && !live_html.contains("https://"));

        // Verify referenced JS and CSS assets are embedded and resolvable via get_static_asset
        let mut found_js = false;
        let mut found_css = false;
        for token in live_html.split('"') {
            if let Some(rest) = token.strip_prefix("/assets/") {
                let (bytes, mime, etag) = get_static_asset(rest).expect("embedded asset exists");
                assert!(!bytes.is_empty());
                assert!(etag.starts_with("W/\""));
                if rest.ends_with(".js") {
                    assert!(mime.starts_with("application/javascript"));
                    found_js = true;
                } else if rest.ends_with(".css") {
                    assert!(mime.starts_with("text/css"));
                    found_css = true;
                }
            }
        }
        assert!(
            found_js && found_css,
            "both hashed JS and CSS assets must be embedded"
        );

        // Verify offline single-file export has no external asset tags or CDN references
        let export_html = render_export_html(&payload).expect("render export");
        assert!(!export_html.contains("__USAGE_"));
        assert!(export_html.contains("GHNT"));
        assert!(!export_html.contains("<script src="));
        assert!(!export_html.contains("<link rel=\"stylesheet\""));
        assert!(!export_html.contains("href=\"http"));
        assert!(!export_html.contains("src=\"http"));
        assert!(!export_html.contains("unpkg.com"));
        assert!(!export_html.contains("jsdelivr.net"));
        assert!(!export_html.contains("cdnjs.cloudflare.com"));
        assert!(!export_html.contains("fonts.googleapis.com"));

        // Verify MIT notices for bundled uPlot and Svelte are preserved in export & live bundles
        assert!(export_html.contains("Leon Sorokin"));
        assert!(export_html.contains("Svelte Contributors"));

        // Reject HTML serving and sibling path traversal on /assets/*
        assert!(get_static_asset("index.html").is_none());
        assert!(get_static_asset("../export/index.html").is_none());
        assert!(get_static_asset("../live/index.html").is_none());
        assert!(get_static_asset("sub/foo.js").is_none());

        // HTML5 script-data escaping prevents </script> and <!--<script> breakouts
        let escaped = safe_json_for_script(&serde_json::json!({
            "x": "<!--<script></script>&>"
        }))
        .unwrap();
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('&'));
    }
}
