//! Async KoboldCpp adapter. KoboldCpp exposes an OpenAI-compatible `/v1/models`
//! endpoint in recent versions, plus its own `/api/v1/config` for metadata.

use crate::models::ActiveModel;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct KoboldCppAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    api_key: Option<String>,
}

impl KoboldCppAdapter {
    pub fn new(url: String, name: String, timeout_s: f64, api_key: Option<String>) -> Self {
        Self {
            name,
            url: url.trim_end_matches('/').to_string(),
            timeout: Duration::from_secs_f64(timeout_s.max(0.1)),
            api_key,
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        let key = self.api_key.as_deref();

        // Fetch both endpoints: /v1/models gives the OpenAI-compatible model list,
        // /api/v1/config carries metadata (model name, max_context_length) that the
        // models list does not. Merge them instead of returning early on one.
        let models_url = format!("{}/v1/models", self.url);
        let config_url = format!("{}/api/v1/config", self.url);
        let (models_resp, config_resp) = tokio::join!(
            get_json(client, &models_url, self.timeout, key),
            get_json(client, &config_url, self.timeout, key)
        );
        if models_resp.is_none() && config_resp.is_none() {
            return (false, Vec::new());
        }

        let mut active = Vec::new();
        let mut ctx_from_config: Option<i64> = None;
        let mut model_from_config: Option<String> = None;
        if let Some(config) = &config_resp {
            ctx_from_config = config.get("max_context_length").and_then(|v| v.as_i64());
            model_from_config = config
                .get("model")
                .and_then(|v| v.as_str())
                .filter(|m| !m.is_empty() && *m != "None")
                .map(str::to_string);
        }

        if let Some(arr) = models_resp
            .as_ref()
            .and_then(|d| d.get("data"))
            .and_then(|v| v.as_array())
        {
            for m in arr {
                let id = m
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let mut entry = ActiveModel::new(id, self.name.clone(), "koboldcpp");
                entry.state = "loaded".to_string();
                // Attach the configured context length when there is a single model.
                if arr.len() == 1 {
                    entry.context = ctx_from_config;
                }
                active.push(entry);
            }
        } else if let Some(model) = model_from_config {
            let mut entry = ActiveModel::new(model, self.name.clone(), "koboldcpp");
            entry.state = "loaded".to_string();
            entry.context = ctx_from_config;
            active.push(entry);
        }

        (true, active)
    }
}

async fn get_json(
    client: &Client,
    url: &str,
    timeout: Duration,
    api_key: Option<&str>,
) -> Option<Value> {
    let mut req = client.get(url).timeout(timeout);
    if let Some(k) = api_key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use serde_json::json;

    #[tokio::test]
    async fn probe_merges_models_and_config() {
        let app = Router::new()
            .route(
                "/v1/models",
                get(|| async move {
                    Json(json!({
                        "data": [{ "id": "kobold-model" }]
                    }))
                }),
            )
            .route(
                "/api/v1/config",
                get(|| async move {
                    Json(json!({
                        "max_context_length": 8192,
                        "model": "kobold-model"
                    }))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}");

        let adapter = KoboldCppAdapter::new(url, "kobold".into(), 1.0, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "kobold-model");
        assert_eq!(models[0].engine, "koboldcpp");
        assert_eq!(models[0].context, Some(8192));

        srv.abort();
    }

    #[tokio::test]
    async fn probe_falls_back_to_config_only() {
        let app = Router::new().route(
            "/api/v1/config",
            get(|| async move {
                Json(json!({
                    "max_context_length": 4096,
                    "model": "config-only-model"
                }))
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}");

        let adapter = KoboldCppAdapter::new(url, "kobold".into(), 1.0, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "config-only-model");
        assert_eq!(models[0].context, Some(4096));

        srv.abort();
    }
}
