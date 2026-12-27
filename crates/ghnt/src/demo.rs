//! Zero-setup synthetic history and live GPU/runtime generator for `ghnt demo`.

use crate::bench::{
    build_hardware_label, compute_hardware_fingerprint, BenchGpuInfo, BenchPoint, BenchRun,
    BenchRunDetail, BENCH_SCHEMA_VERSION,
};
use crate::config::{CostConfig, GhntConfig};
use crate::models::{
    ActiveModel, AdapterStatus, GpuTelemetry, HardwareSnapshot, LivePhase, LiveRuntime,
    ModelTotals, RequestRecord, VramParts,
};
use crate::pricing::ModelPrice;
use crate::store::UsageStore;
use chrono::Utc;
use std::collections::BTreeMap;

struct DemoModelSpec {
    id: &'static str,
    engine: &'static str,
    quant: &'static str,
    context: i64,
    decode_base: f64,
    reason_share: f64,
    cache_share: f64,
    reference: &'static str,
    usd_in: f64,
    usd_cached: f64,
    usd_out: f64,
}

const DEMO_MODELS: &[DemoModelSpec] = &[
    DemoModelSpec {
        id: "qwen3-coder-32b-q4",
        engine: "ollama",
        quant: "Q4_K_M",
        context: 131_072,
        decode_base: 96.0,
        reason_share: 0.48,
        cache_share: 0.89,
        reference: "qwen/qwen3-coder",
        usd_in: 0.20,
        usd_cached: 0.05,
        usd_out: 0.80,
    },
    DemoModelSpec {
        id: "mistral-5-nano-mxfp4",
        engine: "basalt",
        quant: "MXFP4",
        context: 262_144,
        decode_base: 88.0,
        reason_share: 0.62,
        cache_share: 0.94,
        reference: "mistralai/mistral-medium",
        usd_in: 0.40,
        usd_cached: 0.10,
        usd_out: 2.00,
    },
    DemoModelSpec {
        id: "llama-3.3-70b-fp8",
        engine: "vllm",
        quant: "FP8",
        context: 65_536,
        decode_base: 44.0,
        reason_share: 0.12,
        cache_share: 0.72,
        reference: "meta-llama/llama-3.3-70b-instruct",
        usd_in: 0.12,
        usd_cached: 0.06,
        usd_out: 0.30,
    },
];

/// Tiny deterministic xorshift64* PRNG (zero extra crate dependencies).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn f01(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f01()
    }

    fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        lo + ((self.next_u64() as i64).unsigned_abs() % ((hi - lo + 1).max(1) as u64)) as i64
    }

    fn gauss(&mut self, mean: f64, std: f64) -> f64 {
        let u1 = self.f01().max(1e-9);
        let u2 = self.f01();
        let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
        mean + std * z
    }
}

pub fn demo_config(host: String, port: u16, poll_interval: f64) -> GhntConfig {
    let mut mappings = BTreeMap::new();
    for m in DEMO_MODELS {
        mappings.insert(
            m.id.to_string(),
            ModelPrice {
                reference: m.reference.to_string(),
                input_per_1m: m.usd_in,
                cached: m.usd_cached,
                cached_fallback: false,
                out: m.usd_out,
            },
        );
    }
    GhntConfig {
        host,
        port,
        poll_interval,
        in_memory: true,
        timezone: "auto".to_string(),
        auto_discover: false,
        cost: CostConfig {
            currency: "USD".to_string(),
            currency_symbol: "$".to_string(),
            fx_per_usd: 1.0,
            pricing_snapshot: "demo-reference".to_string(),
            cost_model_path: None,
            prices_path: None,
            mappings,
        },
        ..Default::default()
    }
}

fn pick_client(rng: &mut Rng) -> &'static str {
    let r = rng.f01();
    if r < 0.36 {
        "opencode"
    } else if r < 0.64 {
        "vibe"
    } else if r < 0.78 {
        "claude"
    } else if r < 0.90 {
        "hermes"
    } else {
        "eval"
    }
}

fn make_demo_record(
    rng: &mut Rng,
    ts: i64,
    seq: usize,
    forced: Option<&DemoModelSpec>,
) -> RequestRecord {
    let spec = forced.unwrap_or_else(|| {
        let r = rng.f01();
        if r < 0.46 {
            &DEMO_MODELS[0]
        } else if r < 0.84 {
            &DEMO_MODELS[1]
        } else {
            &DEMO_MODELS[2]
        }
    });
    let client = pick_client(rng);
    let sess_num = (seq % 14) + 1;
    let session_key = format!("{client}-task-{sess_num:02}");
    let is_err = rng.f01() < 0.025;

    let inp = ((14_000.0_f64.ln() + rng.gauss(0.0, 0.72)).exp() as i64).clamp(600, 140_000);
    let cached = if is_err {
        0
    } else {
        ((inp as f64) * rng.gauss(spec.cache_share, 0.08).clamp(0.0, 0.985)) as i64
    };
    let fresh = (inp - cached).max(1);

    if is_err {
        return RequestRecord {
            ts,
            source: "demo".to_string(),
            model: spec.id.to_string(),
            client: client.to_string(),
            engine: spec.engine.to_string(),
            via: "proxy".to_string(),
            status: 500,
            input_tokens: inp,
            output_tokens: 0,
            cached_tokens: cached,
            reasoning_tokens: 0,
            duration_ms: Some(rng.range_i64(180, 1400)),
            ttft_ms: None,
            ttfa_ms: None,
            decode_x10: None,
            finish: "error".to_string(),
            trace_id: format!("demo-{seq:05}"),
            session_key,
            raw_ts: format!("{ts}.{seq:05}"),
        };
    }

    let out = ((480.0_f64.ln() + rng.gauss(0.0, 0.68)).exp() as i64).clamp(48, 4200);
    let reason = ((out as f64) * rng.gauss(spec.reason_share, 0.14).clamp(0.0, 0.90)) as i64;
    let answer = (out - reason).max(12);
    let prefill_tps = rng.gauss(1450.0, 320.0).max(350.0);
    let decode_tps = rng
        .gauss(spec.decode_base, spec.decode_base * 0.12)
        .max(18.0);
    let ttft_s = (fresh as f64 / prefill_tps).max(0.07);
    let think_s = reason as f64 / decode_tps;
    let answer_s = answer as f64 / decode_tps;
    let ttfa_s = ttft_s + think_s;
    let dur_s = ttfa_s + answer_s;

    RequestRecord {
        ts,
        source: "demo".to_string(),
        model: spec.id.to_string(),
        client: client.to_string(),
        engine: spec.engine.to_string(),
        via: "proxy".to_string(),
        status: 200,
        input_tokens: inp,
        output_tokens: out,
        cached_tokens: cached,
        reasoning_tokens: reason,
        duration_ms: Some((dur_s * 1000.0).round() as i64),
        ttft_ms: Some((ttft_s * 1000.0).round() as i64),
        ttfa_ms: Some((ttfa_s * 1000.0).round() as i64),
        decode_x10: Some((decode_tps * 10.0).round() as i64),
        finish: if rng.f01() > 0.08 {
            "stop"
        } else {
            "tool_calls"
        }
        .to_string(),
        trace_id: format!("demo-{seq:05}"),
        session_key,
        raw_ts: format!("{ts}.{seq:05}"),
    }
}

pub fn seed_demo_store(
    store: &UsageStore,
    count: usize,
    hours: i64,
    seed: u64,
) -> Result<usize, String> {
    let mut rng = Rng::new(seed);
    let now_ts = Utc::now().timestamp();
    let start_ts = now_ts - hours * 3600;
    let span = (now_ts - start_ts - 15).max(60) as f64;
    let mut records = Vec::with_capacity(count);
    for i in 0..count {
        let frac = rng.f01().powf(0.72);
        let ts = start_ts + (frac * span) as i64;
        records.push(make_demo_record(&mut rng, ts, i + 1, None));
    }
    records.sort_by_key(|r| r.ts);
    let inserted = store.insert_many(&records)?;
    let _ = seed_demo_benchmarks(store);
    Ok(inserted)
}

#[allow(clippy::too_many_arguments)]
fn make_demo_bench_run(
    id: &str,
    ts: i64,
    suite_id: &str,
    model: &str,
    quant: &str,
    kv_quant: &str,
    ctx: i64,
    engine: &str,
    engine_version: &str,
    gpus: Vec<BenchGpuInfo>,
    cpu: &str,
    ram_gb: i64,
    base_pp: f64,
    base_tg: f64,
    vram_gib: f64,
    power_w: f64,
    thinking: bool,
    notes: &str,
) -> BenchRunDetail {
    let ram_total = ram_gb * 1024 * 1024 * 1024;
    let os = "linux-x86_64".to_string();
    let hw_fp = compute_hardware_fingerprint(&gpus, cpu, ram_total, &os);
    let hw_label = build_hardware_label(&gpus, cpu, ram_total);
    let vram_bytes = (vram_gib * 1024.0 * 1024.0 * 1024.0).round() as i64;

    let specs: &[(&str, i64, i64, &str, i64, f64)] = match suite_id {
        "quick" => &[
            ("pp512", 512, 128, "cold", 2, 1.0),
            ("pp2048", 2048, 128, "cold", 2, 0.96),
        ],
        "context-sweep" => &[
            ("pp512", 512, 128, "cold", 2, 1.0),
            ("pp4096", 4096, 128, "cold", 2, 0.94),
            ("pp8192", 8192, 128, "cold", 2, 0.89),
            ("pp16384", 16384, 128, "cold", 1, 0.81),
            ("pp32768", 32768, 128, "cold", 1, 0.70),
        ],
        "agent-cache" => &[
            ("cold (turn 1)", 12288, 192, "cold", 1, 0.87),
            ("warm (turn 2)", 12288, 192, "warm", 1, 0.89),
            ("parked (turn 3)", 12288, 192, "parked", 1, 0.88),
        ],
        _ => &[
            ("pp512", 512, 256, "cold", 3, 1.0),
            ("pp2048", 2048, 256, "cold", 3, 0.96),
            ("pp8192", 8192, 256, "cold", 3, 0.90),
            ("pp8192 (warm)", 8192, 256, "warm", 1, 0.92),
        ],
    };

    let mut points = Vec::with_capacity(specs.len());
    for (seq, &(label, depth, gen, mode, reps, scale)) in specs.iter().enumerate() {
        let is_warm = mode == "warm";
        let is_parked = mode == "parked";
        let pp = (base_pp
            * if is_warm {
                1.32
            } else if is_parked {
                1.22
            } else {
                scale
            })
        .round();
        let tg = ((base_tg * scale) * 10.0).round() / 10.0;
        let ttft_ms = if is_warm {
            135
        } else if is_parked {
            212
        } else {
            ((depth as f64 / pp) * 1000.0).round() as i64
        };
        let ttfa_ms = if thinking {
            Some(ttft_ms + 1140)
        } else {
            Some(ttft_ms + 18)
        };
        let tok_w = ((tg / power_w) * 100.0).round() / 100.0;
        let cache_pct = if is_warm {
            97.2
        } else if is_parked {
            94.6
        } else {
            0.0
        };
        points.push(BenchPoint {
            seq: seq as i64,
            label: label.to_string(),
            target_depth: depth,
            prompt_depth: depth + 8,
            gen_tokens: gen,
            cold_vs_warm: mode.to_string(),
            reps,
            pp_tps: Some(pp),
            pp_stddev: if reps > 1 {
                Some((pp * 0.016).round())
            } else {
                None
            },
            tg_tps: Some(tg),
            tg_stddev: if reps > 1 {
                Some(((tg * 0.011) * 10.0).round() / 10.0)
            } else {
                None
            },
            ttft_ms: Some(ttft_ms),
            ttfa_ms,
            cache_hit_pct: Some(cache_pct),
            peak_vram_bytes: Some(vram_bytes),
            avg_power_w: Some(power_w),
            tok_per_watt: Some(tok_w),
            duration_ms: Some(if is_warm || is_parked { 3100 } else { 11_400 }),
            finish: "stop".to_string(),
            extras: serde_json::json!({
                "itl_p50_ms": ((1000.0 / tg) * 10.0).round() / 10.0,
                "itl_p95_ms": ((1000.0 / tg * 1.15) * 10.0).round() / 10.0,
                "tpot_ms": ((1000.0 / tg) * 10.0).round() / 10.0,
                "ttfa_truncated": false,
            }),
        });
    }

    let cold: Vec<&BenchPoint> = points.iter().filter(|p| p.cold_vs_warm == "cold").collect();
    let warm = points.iter().find(|p| p.cold_vs_warm == "warm");
    let parked = points.iter().find(|p| p.cold_vs_warm == "parked");
    let mean_pp = cold.iter().filter_map(|p| p.pp_tps).sum::<f64>() / cold.len().max(1) as f64;
    let mean_tg = cold.iter().filter_map(|p| p.tg_tps).sum::<f64>() / cold.len().max(1) as f64;
    let mid_cold = cold.get(cold.len() / 2);

    let mut extras = serde_json::json!({
        "reasoning_mode": if thinking { "default" } else { "no_think" },
        "ttfa_truncated": false,
        "temperature": 0.2,
        "seed": 42,
        "validity_warnings": [],
    });
    if let Some(pk) = parked {
        let c_ttft = cold.first().and_then(|p| p.ttft_ms);
        let w_ttft = warm.and_then(|p| p.ttft_ms);
        extras["agent_cache"] = serde_json::json!({
            "cold_ttft_ms": c_ttft,
            "warm_ttft_ms": w_ttft,
            "parked_ttft_ms": pk.ttft_ms,
            "warm_speedup_x": match (c_ttft, w_ttft) {
                (Some(c), Some(w)) if w > 0 => Some(((c as f64 / w as f64) * 10.0).round() / 10.0),
                _ => None,
            },
            "parked_cache_hit_pct": pk.cache_hit_pct,
            "kv_evicted": false,
        });
    }

    BenchRunDetail {
        run: BenchRun {
            id: id.to_string(),
            schema_version: BENCH_SCHEMA_VERSION.to_string(),
            ts,
            status: "completed".to_string(),
            source: "synthetic_runner".to_string(),
            timing_source: "demo_sim".to_string(),
            suite_id: suite_id.to_string(),
            suite_version: 1,
            import_hash: None,
            model: model.to_string(),
            quant: quant.to_string(),
            kv_quant: kv_quant.to_string(),
            flash_attn: Some(true),
            context_len: Some(ctx),
            engine: engine.to_string(),
            engine_version: engine_version.to_string(),
            speculative_mode: String::new(),
            harness: if suite_id == "agent-cache" {
                "sim:agent-cache".to_string()
            } else {
                "none".to_string()
            },
            session_key: String::new(),
            hardware_fingerprint: hw_fp,
            hardware_label: hw_label,
            gpus,
            cpu_model: cpu.to_string(),
            ram_total_bytes: ram_total,
            os_arch: os,
            pp_tps: Some(mean_pp.round()),
            pp_stddev: Some((mean_pp * 0.016).round()),
            tg_tps: Some((mean_tg * 10.0).round() / 10.0),
            tg_stddev: Some(((mean_tg * 0.011) * 10.0).round() / 10.0),
            ttft_ms: mid_cold.and_then(|p| p.ttft_ms),
            ttfa_ms: mid_cold.and_then(|p| p.ttfa_ms),
            cache_hit_pct: warm.and_then(|p| p.cache_hit_pct),
            warm_ttft_ms: warm.and_then(|p| p.ttft_ms),
            peak_vram_bytes: Some(vram_bytes),
            peak_ram_bytes: Some(48_200 * 1024 * 1024),
            peak_temp_c: Some(61),
            avg_power_w: Some(power_w),
            tok_per_watt: Some(((mean_tg / power_w) * 100.0).round() / 100.0),
            duration_ms: Some(match suite_id {
                "quick" => 18_400,
                "context-sweep" => 186_000,
                "agent-cache" => 52_000,
                _ => 64_200,
            }),
            notes: notes.to_string(),
            tags: vec![],
            extras,
        },
        points,
    }
}

pub fn seed_demo_benchmarks(store: &UsageStore) -> Result<usize, String> {
    let now = Utc::now().timestamp();
    let main_gpus = vec![
        BenchGpuInfo {
            name: "NVIDIA GeForce RTX 5080".to_string(),
            vram_bytes: Some(16 * 1024 * 1024 * 1024),
        },
        BenchGpuInfo {
            name: "NVIDIA GeForce RTX 4090".to_string(),
            vram_bytes: Some(24 * 1024 * 1024 * 1024),
        },
    ];
    let alt_gpus = vec![BenchGpuInfo {
        name: "NVIDIA GeForce RTX 3090".to_string(),
        vram_bytes: Some(24 * 1024 * 1024 * 1024),
    }];

    let runs = vec![
        make_demo_bench_run(
            "demo-bench-01",
            now - 1800,
            "standard",
            "qwen3-coder-32b-q4",
            "Q4_K_M",
            "fp8",
            131_072,
            "ollama",
            "",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2920.0,
            98.4,
            18.5,
            248.0,
            false,
            "stock power limit",
        ),
        make_demo_bench_run(
            "demo-bench-02",
            now - 4200,
            "standard",
            "mistral-5-nano-mxfp4",
            "MXFP4",
            "fp8",
            262_144,
            "basalt",
            "0.10.0",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2580.0,
            92.6,
            14.8,
            214.0,
            true,
            "fp8 KV cache, MoE offload",
        ),
        make_demo_bench_run(
            "demo-bench-03",
            now - 14_400,
            "standard",
            "mistral-5-nano-mxfp4",
            "MXFP4",
            "fp8",
            262_144,
            "basalt",
            "0.10.0",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2460.0,
            88.9,
            14.9,
            222.0,
            true,
            "earlier baseline",
        ),
        make_demo_bench_run(
            "demo-bench-04",
            now - 28_800,
            "standard",
            "llama-3.3-70b-fp8",
            "FP8",
            "fp8",
            65_536,
            "vllm",
            "0.8.2",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            1240.0,
            46.8,
            37.2,
            490.0,
            false,
            "TP=2 tensor parallel",
        ),
        make_demo_bench_run(
            "demo-bench-05",
            now - 3600,
            "quick",
            "qwen3-coder-32b-q4",
            "Q4_K_M",
            "fp8",
            131_072,
            "ollama",
            "",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2980.0,
            99.2,
            18.4,
            245.0,
            false,
            "quick smoke check",
        ),
        make_demo_bench_run(
            "demo-bench-sweep-01",
            now - 5400,
            "context-sweep",
            "mistral-5-nano-mxfp4",
            "MXFP4",
            "fp8",
            262_144,
            "basalt",
            "0.10.0",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2580.0,
            92.6,
            15.2,
            218.0,
            true,
            "512 to 32K cold sweep",
        ),
        make_demo_bench_run(
            "demo-bench-sweep-02",
            now - 7200,
            "context-sweep",
            "qwen3-coder-32b-q4",
            "Q4_K_M",
            "fp8",
            131_072,
            "ollama",
            "",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2920.0,
            98.4,
            19.0,
            252.0,
            false,
            "512 to 32K cold sweep",
        ),
        make_demo_bench_run(
            "demo-bench-agent-01",
            now - 9000,
            "agent-cache",
            "mistral-5-nano-mxfp4",
            "MXFP4",
            "fp8",
            262_144,
            "basalt",
            "0.10.0",
            main_gpus.clone(),
            "AMD Ryzen 9 9950X",
            64,
            2540.0,
            91.8,
            15.1,
            216.0,
            true,
            "parked KV retained across side request",
        ),
        {
            let mut sess = make_demo_bench_run(
                "demo-bench-sess-01",
                now - 10_800,
                "standard",
                "qwen3-coder-32b-q4",
                "Q4_K_M",
                "fp8",
                131_072,
                "ollama",
                "",
                main_gpus,
                "AMD Ryzen 9 9950X",
                64,
                2740.0,
                94.1,
                18.7,
                244.0,
                false,
                "18-turn refactor session",
            );
            sess.run.suite_id = "harness-session".to_string();
            sess.run.source = "harness_session_capture".to_string();
            sess.run.timing_source = "proxy_log".to_string();
            sess.run.harness = "opencode".to_string();
            sess.run.session_key = "opencode-task-01".to_string();
            sess
        },
        make_demo_bench_run(
            "demo-bench-06",
            now - 86_400,
            "standard",
            "qwen3-coder-32b-q4",
            "Q4_K_M",
            "q8_0",
            65_536,
            "llamacpp",
            "b5120",
            alt_gpus,
            "AMD Ryzen 9 7950X",
            64,
            1820.0,
            61.5,
            19.1,
            295.0,
            false,
            "secondary workstation",
        ),
    ];

    let mut inserted = 0usize;
    for r in &runs {
        if store.insert_bench_run(r).is_ok() {
            inserted += 1;
        }
    }
    Ok(inserted)
}

pub struct DemoRuntimeEngine {
    rng: Rng,
    started: i64,
    tick: usize,
    seq: usize,
    requests: i64,
    prompt: i64,
    reused: i64,
    written: i64,
    prompt_ms: f64,
    decode_ms: f64,
}

impl DemoRuntimeEngine {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            started: Utc::now().timestamp() - 4120,
            tick: 0,
            seq: 10_000,
            requests: 148,
            prompt: 4_820_000,
            reused: 4_490_000,
            written: 112_400,
            prompt_ms: 218_000.0,
            decode_ms: 1_240_000.0,
        }
    }

    pub fn tick(&mut self) -> (LiveRuntime, Option<RequestRecord>) {
        self.tick += 1;
        let now_ts = Utc::now().timestamp();
        let cycle = self.tick % 12;
        let spec = &DEMO_MODELS[1];
        let mut completed = None;

        let (state, phase, active_slots, live_tps, gen_tok, gpu_util, gpu_power, gpu_temp) =
            match cycle {
                2 | 3 => (
                    "prefill",
                    Some("reading".to_string()),
                    1i64,
                    0.0,
                    0i64,
                    self.rng.range_i64(84, 96),
                    (self.rng.range_f64(255.0, 298.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(58, 66),
                ),
                4..=6 => (
                    "generating",
                    Some("thinking".to_string()),
                    1,
                    (self.rng.range_f64(83.0, 95.0) * 10.0).round() / 10.0,
                    (cycle as i64 - 3) * 85,
                    self.rng.range_i64(72, 88),
                    (self.rng.range_f64(210.0, 252.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(56, 63),
                ),
                7..=9 => (
                    "generating",
                    Some("generating".to_string()),
                    1,
                    (self.rng.range_f64(86.0, 99.0) * 10.0).round() / 10.0,
                    255 + (cycle as i64 - 6) * 90,
                    self.rng.range_i64(74, 89),
                    (self.rng.range_f64(215.0, 256.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(55, 62),
                ),
                _ => (
                    "idle",
                    None,
                    0,
                    0.0,
                    0,
                    self.rng.range_i64(2, 9),
                    (self.rng.range_f64(26.0, 38.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(31, 36),
                ),
            };

        let delta_w = if active_slots > 0 {
            live_tps.round() as i64
        } else {
            0
        };
        let delta_p = if state == "prefill" { 1480 } else { 0 };
        self.written += delta_w;
        self.prompt += delta_p;
        self.reused += (delta_p as f64 * 0.9) as i64;

        if cycle == 10 {
            self.seq += 1;
            completed = Some(make_demo_record(
                &mut self.rng,
                now_ts,
                self.seq,
                Some(spec),
            ));
            self.requests += 1;
        }

        let mib = 1024 * 1024i64;
        let spec2 = &DEMO_MODELS[0];
        let cycle2 = (self.tick + 5) % 12;
        let (state2, phase2, active_slots2, live_tps2, gen_tok2, gpu1_util, gpu1_power, gpu1_temp) =
            match cycle2 {
                2 | 3 => (
                    "prefill",
                    Some("reading".to_string()),
                    1i64,
                    0.0,
                    0i64,
                    self.rng.range_i64(78, 92),
                    (self.rng.range_f64(280.0, 335.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(60, 68),
                ),
                4..=8 => (
                    "generating",
                    Some("generating".to_string()),
                    1,
                    (self.rng.range_f64(88.0, 106.0) * 10.0).round() / 10.0,
                    (cycle2 as i64 - 3) * 96,
                    self.rng.range_i64(68, 86),
                    (self.rng.range_f64(235.0, 290.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(57, 65),
                ),
                _ => (
                    "idle",
                    None,
                    0,
                    0.0,
                    0,
                    self.rng.range_i64(1, 7),
                    (self.rng.range_f64(28.0, 42.0) * 10.0).round() / 10.0,
                    self.rng.range_i64(33, 38),
                ),
            };

        let gpu0 = GpuTelemetry {
            index: 0,
            name: "Demo RTX 5080 (Simulated)".to_string(),
            util: Some(gpu_util),
            temp: Some(gpu_temp),
            power: Some(gpu_power),
            power_limit: Some(360.0),
            sm_clock: Some(if active_slots > 0 { 2610 } else { 420 }),
            vram_used: Some(14_680 * mib),
            vram_total: Some(16_303 * mib),
            vram_parts: Some(VramParts {
                experts: 7_120 * mib,
                kv: 1_960 * mib,
                other: 5_600 * mib,
            }),
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        };
        let gpu1 = GpuTelemetry {
            index: 1,
            name: "Demo RTX 4090 (Simulated)".to_string(),
            util: Some(gpu1_util),
            temp: Some(gpu1_temp),
            power: Some(gpu1_power),
            power_limit: Some(450.0),
            sm_clock: Some(if active_slots2 > 0 { 2520 } else { 360 }),
            vram_used: Some(18_940 * mib),
            vram_total: Some(24_564 * mib),
            vram_parts: None,
            pcie_rx_mb: None,
            pcie_tx_mb: None,
        };
        let any_busy = active_slots > 0 || active_slots2 > 0;
        let mut hw = HardwareSnapshot {
            cpu: Some(
                ((if any_busy {
                    self.rng.range_f64(10.0, 32.0)
                } else {
                    self.rng.range_f64(1.5, 5.5)
                }) * 10.0)
                    .round()
                    / 10.0,
            ),
            ram_used: Some(48_200 * mib),
            ram_total: Some(65_536 * mib),
            gpus: vec![gpu0, gpu1],
            ..Default::default()
        };
        hw.sync_primary_gpu_fields();

        let mean_dec = ((self.written as f64 / (self.decode_ms / 1000.0)) * 10.0).round() / 10.0;
        let cache_pct = ((self.reused as f64 / self.prompt.max(1) as f64) * 1000.0).round() / 10.0;

        let mut model = ActiveModel::new(spec.id, "strata", spec.engine);
        model.version = "demo-v0.2".to_string();
        model.quant = spec.quant.to_string();
        model.kv = "fp8".to_string();
        model.context = Some(spec.context);
        model.started = Some(self.started);
        model.expert_slots = Some(2248);
        model.expert_total = Some(14336);
        model.ram_experts_mib = Some(44700);
        model.active_slots = active_slots;
        model.total_slots = 1;
        model.live_tok_s = live_tps;
        model.live_write_tps = live_tps;
        model.delta_written = delta_w;
        model.delta_prompt = delta_p;
        model.live = Some(LivePhase {
            state: state.to_string(),
            phase,
            prompt_tokens: if active_slots > 0 { Some(18_420) } else { None },
            generated: if active_slots > 0 {
                Some(gen_tok)
            } else {
                None
            },
            elapsed_s: if active_slots > 0 {
                Some((cycle as f64 - 1.0).max(0.1))
            } else {
                None
            },
            tok_s: live_tps,
            prefill_tok_s_mean: Some(1420.0),
            kv_used: 18_420 + gen_tok,
            kv_capacity: Some(spec.context),
        });
        model.best = Some(serde_json::json!({ "decode_tps": 112.4, "prefill_tps": 6840.0 }));
        model.last_req = Some(serde_json::json!({
            "decode_tok_s": 91.4,
            "ttft_s": 0.42,
            "prompt_tokens": 18420,
            "reused": 17120,
            "prompt_ms": 420.0,
            "prefill_tok_s": 3095.2,
            "output_tokens": 512,
            "hit_rate": 0.929,
            "finish": "stop",
            "time": now_ts - 4,
        }));
        model.last_prefill = Some(serde_json::json!({
            "tok_s": 3095.2,
            "read_tokens": 1300,
            "prompt_ms": 420.0,
            "time": now_ts - 4,
        }));
        model.hardware = Some(hw.clone());
        model.parked_convs = Some(2);
        model.parked_bytes = Some(412 * mib);
        model.restored_convs = Some(19);
        model.totals = ModelTotals {
            requests: self.requests,
            prompt: self.prompt,
            reused: self.reused,
            written: self.written,
            prompt_ms: self.prompt_ms,
            decode_ms: self.decode_ms,
            mean_decode_tps: Some(mean_dec),
            mean_prefill_tps: Some(1510.0),
            cache_hit_pct: Some(cache_pct),
        };

        let mut model2 = ActiveModel::new(spec2.id, "ollama", spec2.engine);
        model2.version = "32B".to_string();
        model2.quant = spec2.quant.to_string();
        model2.context = Some(spec2.context);
        model2.started = Some(self.started + 600);
        model2.active_slots = active_slots2;
        model2.total_slots = 2;
        model2.live_tok_s = live_tps2;
        model2.live_write_tps = live_tps2;
        model2.delta_written = if active_slots2 > 0 {
            live_tps2.round() as i64
        } else {
            0
        };
        model2.delta_prompt = if state2 == "prefill" { 960 } else { 0 };
        model2.live = Some(LivePhase {
            state: state2.to_string(),
            phase: phase2,
            prompt_tokens: if active_slots2 > 0 { Some(9_240) } else { None },
            generated: if active_slots2 > 0 {
                Some(gen_tok2)
            } else {
                None
            },
            elapsed_s: if active_slots2 > 0 {
                Some((cycle2 as f64 - 1.0).max(0.1))
            } else {
                None
            },
            tok_s: live_tps2,
            prefill_tok_s_mean: Some(2180.0),
            kv_used: 9_240 + gen_tok2,
            kv_capacity: Some(spec2.context),
        });
        model2.last_req = Some(serde_json::json!({
            "decode_tok_s": 96.2,
            "ttft_s": 0.28,
            "prompt_tokens": 9240,
            "reused": 8280,
            "prompt_ms": 280.0,
            "prefill_tok_s": 3428.0,
            "output_tokens": 384,
            "hit_rate": 0.896,
            "finish": "stop",
            "time": now_ts - 9,
        }));
        model2.last_prefill = Some(serde_json::json!({
            "tok_s": 3428.0,
            "read_tokens": 960,
            "prompt_ms": 280.0,
            "time": now_ts - 9,
        }));
        model2.hardware = Some(hw.clone());
        model2.totals = ModelTotals {
            requests: 196,
            prompt: 4_820_000,
            reused: 4_290_000,
            written: 410_000,
            prompt_ms: 142_000.0,
            decode_ms: 820_000.0,
            mean_decode_tps: Some(95.4),
            mean_prefill_tps: Some(2240.0),
            cache_hit_pct: Some(89.0),
        };

        let mut adapters = BTreeMap::new();
        adapters.insert(
            "strata".to_string(),
            AdapterStatus {
                kind: "basalt".to_string(),
                up: true,
                models: 1,
                error: None,
            },
        );
        adapters.insert(
            "ollama".to_string(),
            AdapterStatus {
                kind: "ollama".to_string(),
                up: true,
                models: 1,
                error: None,
            },
        );
        (
            LiveRuntime {
                ts: now_ts,
                demo: Some(true),
                strata_up: true,
                llama_up: false,
                adapters,
                hardware: Some(hw),
                active_models: vec![model, model2],
            },
            completed,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn demo_engine_cycles_all_phases_with_byte_scaled_memory() {
        let mut eng = DemoRuntimeEngine::new(11);
        let mut phases = HashSet::new();
        let mut emitted = 0;
        for _ in 0..14 {
            let (rt, rec) = eng.tick();
            assert_eq!(rt.active_models.len(), 2);
            assert_eq!(rt.adapters.len(), 2);
            let m = &rt.active_models[0];
            phases.insert(m.live.as_ref().and_then(|l| l.phase.clone()));
            let hw = m.hardware.as_ref().unwrap();
            assert!(hw.vram_total.unwrap() > 10 * 1024 * 1024 * 1024);
            assert!(hw.ram_total.unwrap() > 16 * 1024 * 1024 * 1024);
            assert_eq!(hw.gpus.len(), 2);
            if rec.is_some() {
                emitted += 1;
            }
        }
        assert!(phases.contains(&Some("reading".to_string())));
        assert!(phases.contains(&Some("thinking".to_string())));
        assert!(phases.contains(&Some("generating".to_string())));
        assert!(phases.contains(&None));
        assert!(emitted >= 1);
    }
}
