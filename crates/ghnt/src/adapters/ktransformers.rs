//! Async ktransformers adapter. ktransformers exposes an OpenAI-compatible
//! `/v1/models` endpoint for model discovery.

use crate::models::ActiveModel;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub struct KTransformersAdapter {
    pub name: String,
    pub url: String,
    timeout: Duration,
    api_key: Option<String>,
}

impl KTransformersAdapter {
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

        // ktransformers uses OpenAI-compatible /v1/models
        let resp = get_json(
            client,
            &format!("{}/v1/models", self.url),
            self.timeout,
            key,
        )
        .await;
        let Some(data) = resp else {
            return (false, Vec::new());
        };
        let Some(arr) = data.get("data").and_then(|v| v.as_array()) else {
            return (true, Vec::new());
        };

        let mut active = Vec::new();
        for m in arr {
            let id = m
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let mut entry = ActiveModel::new(id, self.name.clone(), "ktransformers");
            entry.state = "loaded".to_string();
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
    async fn probe_discovers_models() {
        let app = Router::new().route(
            "/v1/models",
            get(|| async move {
                Json(json!({
                    "data": [{ "id": "kt-model" }]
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

        let adapter = KTransformersAdapter::new(url, "kt".into(), 1.0, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(up);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "kt-model");
        assert_eq!(models[0].engine, "ktransformers");

        srv.abort();
    }

    #[tokio::test]
    async fn probe_returns_down_when_unreachable() {
        let client = Client::builder().no_proxy().build().unwrap();
        // Port 1 is never listening
        let adapter =
            KTransformersAdapter::new("http://127.0.0.1:1".into(), "kt".into(), 0.5, None);
        let (up, models) = adapter.probe(&client).await;
        assert!(!up);
        assert!(models.is_empty());
    }
}
