//! Async parallel RuntimeCoordinator + zero-config local engine auto-discovery.

pub mod basalt;
pub mod hardware;
pub mod koboldcpp;
pub mod ktransformers;
pub mod llamacpp;
pub mod lmstudio;
pub mod ollama;
pub mod tabbyapi;
pub mod vllm;

use crate::config::{GhntConfig, RuntimeConfig};
use crate::models::{ActiveModel, AdapterStatus, HardwareSnapshot, LiveRuntime};
use basalt::BasaltAdapter;
use chrono::Utc;
use futures_util::future::join_all;
use hardware::HardwareProber;
use koboldcpp::KoboldCppAdapter;
use ktransformers::KTransformersAdapter;
use llamacpp::LlamaCppAdapter;
use lmstudio::{LmStudioAdapter, MlxLmAdapter};
use ollama::OllamaAdapter;
use reqwest::Client;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tabbyapi::TabbyApiAdapter;
use vllm::VllmAdapter;

pub enum Adapter {
    Basalt(BasaltAdapter),
    Ollama(OllamaAdapter),
    LlamaCpp(LlamaCppAdapter),
    Vllm(VllmAdapter),
    LmStudio(LmStudioAdapter),
    MlxLm(MlxLmAdapter),
    KoboldCpp(KoboldCppAdapter),
    TabbyApi(TabbyApiAdapter),
    KTransformers(KTransformersAdapter),
}

impl Adapter {
    pub fn from_config(rc: &RuntimeConfig) -> Result<Self, String> {
        match rc.kind.as_str() {
            "basalt" | "strata" => Ok(Self::Basalt(BasaltAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
            ))),
            "ollama" => Ok(Self::Ollama(OllamaAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
            ))),
            "llamacpp" | "llama.cpp" | "llama" => Ok(Self::LlamaCpp(LlamaCppAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
                rc.probe_slots,
                rc.resolve_api_key(),
            ))),
            "ik_llama" | "ik-llama" | "ik_llama.cpp" => Ok(Self::LlamaCpp(
                LlamaCppAdapter::new(
                    rc.url.clone(),
                    rc.name.clone(),
                    rc.timeout_s,
                    rc.probe_slots,
                    rc.resolve_api_key(),
                )
                .with_engine("ik_llama.cpp"),
            )),
            "vllm" | "sglang" => Ok(Self::Vllm(VllmAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
            ))),
            "lmstudio" | "lm-studio" => Ok(Self::LmStudio(LmStudioAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
            ))),
            "mlx" | "mlx_lm" | "mlx-lm" => Ok(Self::MlxLm(MlxLmAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
            ))),
            "koboldcpp" | "kobold" => Ok(Self::KoboldCpp(KoboldCppAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
                rc.resolve_api_key(),
            ))),
            "tabbyapi" | "tabby" | "exllama" | "exllamav2" | "exllamav3" => {
                Ok(Self::TabbyApi(TabbyApiAdapter::new(
                    rc.url.clone(),
                    rc.name.clone(),
                    rc.timeout_s,
                    rc.resolve_api_key(),
                )))
            }
            "ktransformers" | "ktransformer" => Ok(Self::KTransformers(KTransformersAdapter::new(
                rc.url.clone(),
                rc.name.clone(),
                rc.timeout_s,
                rc.resolve_api_key(),
            ))),
            other => Err(format!("unsupported runtime adapter kind: {other:?}")),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Basalt(a) => &a.name,
            Self::Ollama(a) => &a.name,
            Self::LlamaCpp(a) => &a.name,
            Self::Vllm(a) => &a.name,
            Self::LmStudio(a) => &a.name,
            Self::MlxLm(a) => &a.name,
            Self::KoboldCpp(a) => &a.name,
            Self::TabbyApi(a) => &a.name,
            Self::KTransformers(a) => &a.name,
        }
    }

    pub fn kind(&self) -> &str {
        match self {
            Self::Basalt(_) => "basalt",
            Self::Ollama(_) => "ollama",
            Self::LlamaCpp(a) => {
                if a.engine == "ik_llama.cpp" {
                    "ik_llama"
                } else {
                    "llamacpp"
                }
            }
            Self::Vllm(_) => "vllm",
            Self::LmStudio(_) => "lmstudio",
            Self::MlxLm(_) => "mlx_lm",
            Self::KoboldCpp(_) => "koboldcpp",
            Self::TabbyApi(_) => "tabbyapi",
            Self::KTransformers(_) => "ktransformers",
        }
    }

    pub fn url(&self) -> &str {
        match self {
            Self::Basalt(a) => &a.url,
            Self::Ollama(a) => &a.url,
            Self::LlamaCpp(a) => &a.url,
            Self::Vllm(a) => &a.url,
            Self::LmStudio(a) => &a.url,
            Self::MlxLm(a) => &a.url,
            Self::KoboldCpp(a) => &a.url,
            Self::TabbyApi(a) => &a.url,
            Self::KTransformers(a) => &a.url,
        }
    }

    pub async fn probe(&self, client: &Client) -> (bool, Vec<ActiveModel>) {
        match self {
            Self::Basalt(a) => a.probe(client).await,
            Self::Ollama(a) => a.probe(client).await,
            Self::LlamaCpp(a) => a.probe(client).await,
            Self::Vllm(a) => a.probe(client).await,
            Self::LmStudio(a) => a.probe(client).await,
            Self::MlxLm(a) => a.probe(client).await,
            Self::KoboldCpp(a) => a.probe(client).await,
            Self::TabbyApi(a) => a.probe(client).await,
            Self::KTransformers(a) => a.probe(client).await,
        }
    }
}

pub struct RuntimeCoordinator {
    client: Client,
    adapters: Vec<Adapter>,
    hardware: Arc<HardwareProber>,
}

impl RuntimeCoordinator {
    pub async fn from_config(cfg: &GhntConfig) -> Result<Self, String> {
        let client = Client::builder()
            .no_proxy()
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("reqwest client init failed: {e}"))?;

        let mut runtime_cfgs = cfg.runtimes.clone();
        if runtime_cfgs.is_empty() && cfg.auto_discover {
            runtime_cfgs = discover_local_runtimes(&client).await;
        }

        let mut adapters = Vec::with_capacity(runtime_cfgs.len());
        for rc in &runtime_cfgs {
            adapters.push(Adapter::from_config(rc)?);
        }
        let hardware = Arc::new(HardwareProber::new(&cfg.hardware));
        Ok(Self {
            client,
            adapters,
            hardware,
        })
    }

    pub fn adapter_summary(&self) -> Vec<(String, String)> {
        self.adapters
            .iter()
            .map(|a| (a.name().to_string(), a.kind().to_string()))
            .collect()
    }

    pub fn resolved_runtimes(&self) -> Vec<(String, String, String)> {
        self.adapters
            .iter()
            .map(|a| {
                (
                    a.name().to_string(),
                    a.kind().to_string(),
                    a.url().to_string(),
                )
            })
            .collect()
    }

    pub fn hardware_prober(&self) -> Arc<HardwareProber> {
        self.hardware.clone()
    }

    pub async fn probe(&self) -> LiveRuntime {
        let now_wall = Utc::now().timestamp();
        let hw_prober = self.hardware.clone();
        let hw_fut = tokio::task::spawn_blocking(move || hw_prober.probe());
        let adapter_futs = self.adapters.iter().map(|a| async move {
            (
                a.name().to_string(),
                a.kind().to_string(),
                a.probe(&self.client).await,
            )
        });

        let (hw_res, adapter_results) = tokio::join!(hw_fut, join_all(adapter_futs));
        let mut hw_snap: HardwareSnapshot = hw_res.unwrap_or_default();

        let mut active_models = Vec::new();
        let mut statuses = BTreeMap::new();
        let mut strata_up = false;
        let mut llama_up = false;

        for (name, kind, (is_up, mut models)) in adapter_results {
            if kind == "basalt" && is_up {
                strata_up = true;
            }
            if kind == "llamacpp" && is_up {
                llama_up = true;
            }
            statuses.insert(
                name,
                AdapterStatus {
                    kind,
                    up: is_up,
                    models: models.len(),
                    error: None,
                },
            );
            for m in &mut models {
                if let Some(ref mhw) = m.hardware {
                    hw_snap.merge_engine_vram_parts(mhw);
                }
            }
            active_models.extend(models);
        }

        if hw_snap.has_any() {
            for m in &mut active_models {
                match m.hardware.as_mut() {
                    Some(existing) => existing.merge_fallback(&hw_snap),
                    None => m.hardware = Some(hw_snap.clone()),
                }
            }
        }

        LiveRuntime {
            ts: now_wall,
            demo: None,
            strata_up,
            llama_up,
            adapters: statuses,
            hardware: if hw_snap.has_any() {
                Some(hw_snap)
            } else {
                None
            },
            active_models,
        }
    }
}

/// Fast non-intrusive parallel check of standard local inference ports (250ms timeout each).
pub async fn discover_local_runtimes(client: &Client) -> Vec<RuntimeConfig> {
    let candidates = [
        ("ollama", "ollama", "http://127.0.0.1:11434", "/api/ps"),
        ("basalt", "strata", "http://127.0.0.1:8081", "/health"),
        ("llamacpp", "llama.cpp", "http://127.0.0.1:8080", "/models"),
        ("vllm", "vllm", "http://127.0.0.1:8000", "/v1/models"),
        (
            "lmstudio",
            "lmstudio",
            "http://127.0.0.1:1234",
            "/api/v0/models",
        ),
        (
            "koboldcpp",
            "koboldcpp",
            "http://127.0.0.1:5001",
            "/api/v1/config",
        ),
        (
            "tabbyapi",
            "tabbyapi",
            "http://127.0.0.1:5000",
            "/api/v1/model",
        ),
        // NOTE: ktransformers is intentionally not auto-discovered: it serves the same
        // OpenAI-compatible /v1/models as vLLM on the default port 8000 and cannot be
        // distinguished from it. Configure it explicitly in config.toml instead.
    ];
    let timeout = Duration::from_millis(250);
    let checks = candidates
        .into_iter()
        .map(|(kind, name, url, path)| async move {
            let ok = client
                .get(format!("{url}{path}"))
                .timeout(timeout)
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            if ok {
                Some(RuntimeConfig {
                    kind: kind.to_string(),
                    url: url.to_string(),
                    name: name.to_string(),
                    timeout_s: 0.6,
                    probe_slots: false,
                    api_key_env: String::new(),
                    api_key_file: None,
                })
            } else {
                None
            }
        });
    join_all(checks).await.into_iter().flatten().collect()
}
