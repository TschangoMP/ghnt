//! Opt-in LAN / homelab authentication (Bearer Token + HTTP Basic Auth) with constant-time
//! SHA-256 verification and zero plaintext secret storage in runtime state.

use crate::config::AuthConfig;
use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::fs;
use subtle::ConstantTimeEq;

#[derive(Clone, Default)]
pub struct ResolvedAuth {
    bearer_sha256: Option<[u8; 32]>,
    basic_sha256: Option<[u8; 32]>,
    pub protect_proxy: bool,
    pub public_health: bool,
}

impl std::fmt::Debug for ResolvedAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedAuth")
            .field("bearer_configured", &self.bearer_sha256.is_some())
            .field("basic_configured", &self.basic_sha256.is_some())
            .field("protect_proxy", &self.protect_proxy)
            .field("public_health", &self.public_health)
            .finish()
    }
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(input);
    h.finalize().into()
}

fn ct_eq_digest(expected: &[u8; 32], candidate: &[u8]) -> bool {
    let cand = sha256_bytes(candidate);
    bool::from(expected.ct_eq(&cand))
}

impl ResolvedAuth {
    /// Resolve authentication secrets from environment variables / token file.
    /// Fails closed if an auth source is explicitly configured but missing, empty, or malformed.
    pub fn from_config(cfg: &AuthConfig) -> Result<Self, String> {
        let mut bearer_raw: Option<String> = None;

        if !cfg.bearer_token_env.trim().is_empty() {
            let var = cfg.bearer_token_env.trim();
            let val = std::env::var(var).map_err(|_| {
                format!(
                    "auth bearer_token_env {var:?} is configured but the environment variable is not set"
                )
            })?;
            let trimmed = val.trim();
            if trimmed.is_empty() {
                return Err(format!(
                    "auth bearer_token_env {var:?} is set but empty (refusing to start unauthenticated)"
                ));
            }
            if trimmed.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "auth bearer_token_env {var:?} contains invalid control characters"
                ));
            }
            bearer_raw = Some(trimmed.to_string());
        } else if let Some(ref path) = cfg.bearer_token_file {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(path) {
                    if meta.permissions().mode() & 0o004 != 0 {
                        eprintln!(
                            "ghnt warning: bearer_token_file {} is world-readable (recommend: chmod 600)",
                            path.display()
                        );
                    }
                }
            }
            let content = fs::read_to_string(path).map_err(|e| {
                format!(
                    "failed reading auth bearer_token_file {}: {e}",
                    path.display()
                )
            })?;
            let trimmed = content.trim();
            if trimmed.is_empty() {
                return Err(format!(
                    "auth bearer_token_file {} is empty (refusing to start unauthenticated)",
                    path.display()
                ));
            }
            if trimmed.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "auth bearer_token_file {} contains invalid control characters",
                    path.display()
                ));
            }
            bearer_raw = Some(trimmed.to_string());
        }

        let mut basic_raw: Option<String> = None;
        if !cfg.basic_auth_env.trim().is_empty() {
            let var = cfg.basic_auth_env.trim();
            let val = std::env::var(var).map_err(|_| {
                format!(
                    "auth basic_auth_env {var:?} is configured but the environment variable is not set"
                )
            })?;
            let trimmed = val.trim_end_matches(['\r', '\n']);
            let Some((user, pass)) = trimmed.split_once(':') else {
                return Err(format!(
                    "auth basic_auth_env {var:?} must be formatted as \"username:password\""
                ));
            };
            if user.is_empty() || pass.is_empty() {
                return Err(format!(
                    "auth basic_auth_env {var:?} requires both non-empty username and password"
                ));
            }
            if trimmed.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "auth basic_auth_env {var:?} contains invalid control characters"
                ));
            }
            basic_raw = Some(trimmed.to_string());
        }

        Ok(Self {
            bearer_sha256: bearer_raw.map(|s| sha256_bytes(s.as_bytes())),
            basic_sha256: basic_raw.map(|s| sha256_bytes(s.as_bytes())),
            protect_proxy: cfg.protect_proxy,
            public_health: cfg.public_health,
        })
    }

    #[cfg(test)]
    pub fn from_raw_for_test(
        bearer: Option<&str>,
        basic: Option<&str>,
        protect_proxy: bool,
        public_health: bool,
    ) -> Self {
        Self {
            bearer_sha256: bearer.map(|s| sha256_bytes(s.as_bytes())),
            basic_sha256: basic.map(|s| sha256_bytes(s.as_bytes())),
            protect_proxy,
            public_health,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.bearer_sha256.is_some() || self.basic_sha256.is_some()
    }

    pub fn proxy_auth_enabled(&self) -> bool {
        self.is_enabled() && self.protect_proxy
    }

    pub fn mode_summary(&self) -> &'static str {
        match (self.bearer_sha256.is_some(), self.basic_sha256.is_some()) {
            (true, true) => "bearer+basic",
            (true, false) => "bearer",
            (false, true) => "basic",
            (false, false) => "none",
        }
    }

    /// Verify incoming HTTP headers against configured Bearer and/or Basic credentials.
    pub fn verify_headers(&self, headers: &HeaderMap, allow_proxy_header: bool) -> bool {
        if !self.is_enabled() {
            return true;
        }
        if allow_proxy_header {
            if let Some(ref expected) = self.bearer_sha256 {
                if let Some(v) = headers
                    .get("x-ghnt-proxy-key")
                    .and_then(|h| h.to_str().ok())
                {
                    if ct_eq_digest(expected, v.trim().as_bytes()) {
                        return true;
                    }
                }
            }
        }
        let Some(auth_val) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        let trimmed = auth_val.trim();
        let Some((scheme, cred)) = trimmed.split_once(' ') else {
            return false;
        };
        let cred = cred.trim();
        if cred.is_empty() {
            return false;
        }

        if scheme.eq_ignore_ascii_case("bearer") {
            if let Some(ref expected) = self.bearer_sha256 {
                return ct_eq_digest(expected, cred.as_bytes());
            }
            return false;
        }
        if scheme.eq_ignore_ascii_case("basic") {
            if let Some(ref expected) = self.basic_sha256 {
                if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(cred) {
                    return ct_eq_digest(expected, &decoded);
                }
            }
            return false;
        }
        false
    }

    /// True if `Authorization` header carries GHNT's own credential (so the proxy must strip
    /// it before forwarding to an upstream provider).
    pub fn authorization_matches_ghnt(&self, headers: &HeaderMap) -> bool {
        if !self.is_enabled() {
            return false;
        }
        self.verify_headers(headers, false)
    }

    /// Build a `401 Unauthorized` response with appropriate `WWW-Authenticate` challenge.
    pub fn unauthorized_response(&self) -> Response {
        let challenge = if self.basic_sha256.is_some() {
            "Basic realm=\"GHNT\", charset=\"UTF-8\""
        } else {
            "Bearer realm=\"GHNT\""
        };
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            [
                (header::WWW_AUTHENTICATE, challenge),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Json(serde_json::json!({ "error": "authentication required" })),
        )
            .into_response();
        let h = resp.headers_mut();
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_bearer_basic_and_proxy_key_in_constant_time() {
        let auth = ResolvedAuth::from_raw_for_test(
            Some("super-secret-token"),
            Some("admin:p@ss"),
            true,
            false,
        );
        assert!(auth.is_enabled());
        assert_eq!(auth.mode_summary(), "bearer+basic");

        // Reject missing header
        let empty = HeaderMap::new();
        assert!(!auth.verify_headers(&empty, false));

        // Accept valid Bearer
        let mut h_bearer = HeaderMap::new();
        h_bearer.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer super-secret-token"),
        );
        assert!(auth.verify_headers(&h_bearer, false));

        // Reject wrong Bearer
        let mut h_bad = HeaderMap::new();
        h_bad.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer wrong-token"),
        );
        assert!(!auth.verify_headers(&h_bad, false));

        // Accept valid Basic
        let b64 = base64::engine::general_purpose::STANDARD.encode("admin:p@ss");
        let mut h_basic = HeaderMap::new();
        h_basic.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Basic {b64}")).unwrap(),
        );
        assert!(auth.verify_headers(&h_basic, false));

        // Reject wrong Basic
        let b64_bad = base64::engine::general_purpose::STANDARD.encode("admin:wrong");
        let mut h_basic_bad = HeaderMap::new();
        h_basic_bad.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Basic {b64_bad}")).unwrap(),
        );
        assert!(!auth.verify_headers(&h_basic_bad, false));

        // X-GHNT-Proxy-Key accepted only when allow_proxy_header=true
        let mut h_px = HeaderMap::new();
        h_px.insert(
            "x-ghnt-proxy-key",
            HeaderValue::from_static("super-secret-token"),
        );
        assert!(!auth.verify_headers(&h_px, false));
        assert!(auth.verify_headers(&h_px, true));
    }

    #[test]
    fn fails_closed_when_configured_env_or_file_is_missing_or_malformed() {
        let missing_env = AuthConfig {
            bearer_token_env: "GHNT_TEST_NONEXISTENT_TOKEN_98765".into(),
            ..Default::default()
        };
        assert!(ResolvedAuth::from_config(&missing_env).is_err());

        let tmp = tempfile::NamedTempFile::new().unwrap();
        let empty_file = AuthConfig {
            bearer_token_file: Some(tmp.path().to_path_buf()),
            ..Default::default()
        };
        assert!(ResolvedAuth::from_config(&empty_file).is_err());

        fs::write(tmp.path(), "valid-file-token\n").unwrap();
        let ok_file = ResolvedAuth::from_config(&empty_file).unwrap();
        assert!(ok_file.is_enabled());
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer valid-file-token"),
        );
        assert!(ok_file.verify_headers(&h, false));
    }
}
