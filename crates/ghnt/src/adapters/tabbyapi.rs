//! Async TabbyAPI adapter (ExLlamaV2/ExLlamaV3). TabbyAPI exposes an
//! OpenAI-compatible `/v1/models` endpoint plus its own `/api/v1/model` for status.

use crate::models::ActiveModel;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct TabbyApiAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    api_key: Option<String>,
}

impl TabbyApiAdapter {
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
        // /api/v1/model carries metadata (model name, status, max_seq_len) that the
        // models list does not. Merge them instead of returning early on one.
        let models_url = format!("{}/v1/models", self.url);
        let model_url = format!("{}/api/v1/model", self.url);
        let (models_resp, model_resp) = tokio::join!(
            get_json(client, &models_url, self.timeout, key),
            get_json(client, &model_url, self.timeout, key)
        );
        if models_resp.is_none() && model_resp.is_none() {
            return (false, Vec::new());
        }

        let mut active = Vec::new();
        let mut ctx_from_model: Option<i64> = None;
        let mut status_from_model: Option<String> = None;
        let mut name_from_model: Option<String> = None;
        if let Some(m) = &model_resp {
            ctx_from_model = m.get("max_seq_len").and_then(|v| v.as_i64());
            status_from_model = m
                .get("model_status")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            name_from_model = m
                .get("model_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }

        if let Some(arr) = models_resp
            .as_ref()
            .and_then(|d| d.get("data"))
            .and_then(|v| v.as_array())
        {
            for entry_m in arr {
                let id = entry_m
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let mut entry = ActiveModel::new(id, self.name.clone(), "tabbyapi");
                entry.state = status_from_model
                    .clone()
                    .unwrap_or_else(|| "loaded".to_string());
                if arr.len() == 1 {
                    entry.context = ctx_from_model;
                }
                active.push(entry);
            }
        } else if let Some(model_name) = name_from_model {
            let mut entry = ActiveModel::new(model_name, self.name.clone(), "tabbyapi");
            entry.state = status_from_model.unwrap_or_else(|| "loaded".to_string());
            entry.context = ctx_from_model;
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
    async fn probe_merges_models_and_model_status() {
        let app = Router::new()
            .route(
                "/v1/models",
                get(|| async move {
                    Json(json!({
                        "data": [{ "id": "tabby-model" }]
                    }))
                }),
            )
            .route(
                "/api/v1/model",
                get(|| async move {
                    Json(json!({
                        "max_seq_len": 16384,
                        "model_status": "ready",
                        "model_name": "tabby-model"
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

        let adapter = TabbyApiAdapter::new(url, "tabby".into(), 1.0, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "tabby-model");
        assert_eq!(models[0].engine, "tabbyapi");
        assert_eq!(models[0].state, "ready");
        assert_eq!(models[0].context, Some(16384));

        srv.abort();
    }

    #[tokio::test]
    async fn probe_falls_back_to_model_endpoint_only() {
        let app = Router::new().route(
            "/api/v1/model",
            get(|| async move {
                Json(json!({
                    "max_seq_len": 8192,
                    "model_status": "ready",
                    "model_name": "model-only"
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

        let adapter = TabbyApiAdapter::new(url, "tabby".into(), 1.0, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "model-only");
        assert_eq!(models[0].context, Some(8192));

        srv.abort();
    }
}
