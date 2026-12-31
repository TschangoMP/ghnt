//! Deterministic synthetic prompt synthesis, byte-0 cache-busting nonces,
//! and 2-point linear prompt-length calibration.

/// Uniform 128-word technical vocabulary (single-token in most BPE/SentencePiece vocabularies).
const VOCAB: &[&str] = &[
    "system", "kernel", "matrix", "vector", "packet", "buffer", "stream", "window", "cache",
    "token", "layer", "tensor", "graph", "queue", "frame", "block", "node", "edge", "index",
    "table", "field", "value", "state", "event", "signal", "pulse", "clock", "cycle", "phase",
    "range", "scale", "ratio", "delta", "limit", "depth", "width", "batch", "shard", "slice",
    "chunk", "route", "proxy", "trace", "metric", "gauge", "timer", "latch", "stack", "heap",
    "arena", "pool", "slot", "lane", "pipe", "port", "host", "link", "mesh", "ring", "tree",
    "leaf", "root", "path", "node", "grid", "tile", "cell", "bank", "page", "line", "word", "byte",
    "flag", "mask", "hash", "salt", "seed", "step", "pass", "loop", "fork", "join", "sync", "lock",
    "wait", "wake", "read", "load", "store", "move", "copy", "swap", "sort", "scan", "seek",
    "fill", "trim", "pack", "fold", "map", "bind", "call", "emit", "push", "pull", "drop", "keep",
    "grow", "span", "core", "chip", "volt", "watt", "temp", "fan", "bus", "ram", "disk", "tape",
    "wire", "beam", "wave", "flux", "spin", "axis", "peak", "base", "mode",
];

struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Linear prompt-length calibrator cancelling constant chat-template overhead:
/// `prompt_tokens ~= overhead_tokens + body_chars / chars_per_token`.
#[derive(Debug, Clone, Copy)]
pub struct PromptCalibrator {
    pub chars_per_token: f64,
    pub overhead_tokens: f64,
}

impl Default for PromptCalibrator {
    fn default() -> Self {
        Self {
            chars_per_token: 4.5,
            overhead_tokens: 28.0,
        }
    }
}

impl PromptCalibrator {
    /// Fit linear model from two measured points `(body_chars_1, prompt_tokens_1)` and `(body_chars_2, prompt_tokens_2)`.
    pub fn fit_two_point(
        chars_1: usize,
        tok_1: usize,
        chars_2: usize,
        tok_2: usize,
    ) -> Option<Self> {
        if chars_2 <= chars_1 || tok_2 <= tok_1 {
            return None;
        }
        let slope = (chars_2 - chars_1) as f64 / (tok_2 - tok_1) as f64;
        if !slope.is_finite() || !(1.2..=12.0).contains(&slope) {
            return None;
        }
        let overhead = (tok_1 as f64 - (chars_1 as f64 / slope)).clamp(0.0, 4096.0);
        Some(Self {
            chars_per_token: slope,
            overhead_tokens: overhead,
        })
    }

    /// Compute target synthetic body character count for a desired total `prompt_tokens`.
    pub fn target_body_chars(&self, target_tokens: usize, wrapper_chars: usize) -> usize {
        let total_chars =
            ((target_tokens as f64 - self.overhead_tokens).max(24.0)) * self.chars_per_token;
        (total_chars - wrapper_chars as f64).max(32.0).round() as usize
    }

    /// Gently refine `chars_per_token` when a measured prompt overshoots or undershoots significantly.
    pub fn refine(&mut self, total_prompt_chars: usize, actual_prompt_tokens: usize) {
        if total_prompt_chars < 200 || actual_prompt_tokens < 64 {
            return;
        }
        let eff_tokens = (actual_prompt_tokens as f64 - self.overhead_tokens).max(16.0);
        let observed = total_prompt_chars as f64 / eff_tokens;
        if observed.is_finite() && (1.2..=12.0).contains(&observed) {
            self.chars_per_token = self.chars_per_token * 0.4 + observed * 0.6;
        }
    }
}

/// Generate a uniform deterministic synthetic body of approximately `target_chars` bytes.
pub fn generate_synthetic_body(target_chars: usize, seed: u64) -> String {
    let mut rng = XorShift64::new(seed);
    let mut out = String::with_capacity(target_chars + 32);
    let mut words_in_sentence = 0usize;
    while out.len() < target_chars {
        let w = VOCAB[(rng.next() as usize) % VOCAB.len()];
        if !out.is_empty() {
            if words_in_sentence >= 14 {
                out.push_str(". ");
                words_in_sentence = 0;
            } else {
                out.push(' ');
            }
        }
        out.push_str(w);
        words_in_sentence += 1;
    }
    if out.len() > target_chars {
        // Trim back to nearest ASCII word boundary so words stay intact.
        let mut cut = target_chars;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(sp) = out[..cut].rfind(' ') {
            out.truncate(sp);
        } else {
            out.truncate(cut);
        }
    }
    out
}

/// A chat message used by the benchmark client. Prompt contents are request-local and are never
/// persisted in benchmark run records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}

impl ChatMessage {
    fn new(role: &'static str, content: String) -> Self {
        Self { role, content }
    }
}

/// Structured prompt messages plus the character counts used by prompt calibration.
#[derive(Debug, Clone)]
pub struct PromptMessages {
    pub messages: Vec<ChatMessage>,
    pub total_chars: usize,
}

impl PromptMessages {
    pub fn final_user(&self) -> &str {
        self.messages
            .last()
            .map(|m| m.content.as_str())
            .unwrap_or("")
    }
}

fn prompt_suffix(gen_tokens: usize, is_warm_followup: bool) -> String {
    let target_words = (gen_tokens + 96).max(128);
    if is_warm_followup {
        format!(
            "\n\nFollow-up: Using the technical corpus above, continue writing at least {target_words} words of continuous plain-text engineering prose describing pipeline scheduling, memory bandwidth, and cache locality. Do not stop early or use bullet lists."
        )
    } else {
        format!(
            "\n\nTask: Using the technical corpus above as context, write at least {target_words} words of continuous plain-text engineering prose describing pipeline scheduling, memory bandwidth, and cache locality. Do not stop early or use bullet lists."
        )
    }
}

/// Construct structured messages with a stable system prefix and a short final user instruction.
/// The system content starts at byte 0 with the cold nonce; warm follow-ups reuse that exact content.
pub fn assemble_prompt_messages(
    prefix_tag: &str,
    body: &str,
    gen_tokens: usize,
    is_warm_followup: bool,
) -> PromptMessages {
    let system_content = format!("{prefix_tag}{body}");
    let user_content = prompt_suffix(gen_tokens, is_warm_followup);
    let total_chars = system_content.len() + user_content.len();
    PromptMessages {
        messages: vec![
            ChatMessage::new("system", system_content),
            ChatMessage::new("user", user_content),
        ],
        total_chars,
    }
}

/// Construct the byte-0 prefix + synthetic body + continuous-output prompt suffix.
///
/// Cold reps place `nonce` at byte 0 (`[bench-nonce:<nonce>] `) so radix/prefix caches cannot
/// partially match earlier repetitions.
/// Warm reps reuse the exact `(prefix_tag, body)` from the immediately preceding pass and only
/// change the short trailing instruction.
pub fn assemble_prompt(
    prefix_tag: &str,
    body: &str,
    gen_tokens: usize,
    is_warm_followup: bool,
) -> String {
    let suffix = prompt_suffix(gen_tokens, is_warm_followup);
    let mut prompt = String::with_capacity(prefix_tag.len() + body.len() + suffix.len() + 2);
    prompt.push_str(prefix_tag);
    prompt.push_str(body);
    prompt.push_str(&suffix);
    prompt
}

/// Build the byte-0 nonce tag for a cold repetition.
pub fn cold_nonce_tag(nonce: &str) -> String {
    format!("[bench-nonce:{nonce}] ")
}

/// Measure the static character count of the prefix tag + instruction suffix (excluding body).
pub fn wrapper_char_len(prefix_tag: &str, gen_tokens: usize, is_warm_followup: bool) -> usize {
    assemble_prompt(prefix_tag, "", gen_tokens, is_warm_followup).len()
}

const AGENT_PREAMBLE: &str = r#"System: You are an automated software engineering assistant inspecting a modular repository. Follow strict tool usage rules and verify every change.

Available tool schemas:
{"name":"read_file","parameters":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"}},"required":["path"]}}
{"name":"edit_file","parameters":{"type":"object","properties":{"path":{"type":"string"},"target":{"type":"string"},"replacement":{"type":"string"}},"required":["path","target","replacement"]}}
{"name":"search_code","parameters":{"type":"object","properties":{"query":{"type":"string"},"glob":{"type":"string"}},"required":["query"]}}
{"name":"run_command","parameters":{"type":"object","properties":{"cmd":{"type":"string"},"timeout_s":{"type":"integer"}},"required":["cmd"]}}
{"name":"list_files","parameters":{"type":"object","properties":{"dir":{"type":"string"},"depth":{"type":"integer"}},"required":["dir"]}}
{"name":"git_diff","parameters":{"type":"object","properties":{"ref":{"type":"string"},"stat":{"type":"boolean"}}}}

Workspace context snapshot:
"#;

/// Generate a realistic synthetic coding-agent prefix (system instructions + tool JSON schemas +
/// synthetic repository source context) sized to `target_chars`. Zero user data.
pub fn generate_agent_prefix_body(target_chars: usize, seed: u64) -> String {
    let mut out = String::with_capacity(target_chars + 64);
    out.push_str(AGENT_PREAMBLE);
    let rem = target_chars.saturating_sub(out.len());
    if rem > 0 {
        out.push_str(&generate_synthetic_body(rem, seed));
    }
    out
}

fn agent_turn_tail(gen_tokens: usize, turn_mode: &str) -> String {
    let target_words = (gen_tokens + 96).max(128);
    match turn_mode {
        "warm" => format!(
            "\n\nUser (Turn 2): Continue the architecture review of the workspace above. Write at least {target_words} words of continuous plain-text prose covering concurrency, buffering, and error recovery without stopping early."
        ),
        "parked" => format!(
            "\n\nUser (Turn 3): Returning after an unrelated check. Write at least {target_words} words of continuous plain-text prose describing cache retention, eviction trade-offs, and latency stability for the workspace above."
        ),
        _ => format!(
            "\n\nUser (Turn 1): Review the workspace context above. Write at least {target_words} words of continuous plain-text prose summarizing data flow, scheduling, and memory layout without stopping early."
        ),
    }
}

/// Build structured agent messages with a stable system prefix and one final user turn.
pub fn assemble_agent_turn_messages(
    prefix_tag: &str,
    agent_prefix: &str,
    gen_tokens: usize,
    turn_mode: &str,
) -> PromptMessages {
    let system_content = format!("{prefix_tag}{agent_prefix}");
    let user_content = agent_turn_tail(gen_tokens, turn_mode);
    let total_chars = system_content.len() + user_content.len();
    PromptMessages {
        messages: vec![
            ChatMessage::new("system", system_content),
            ChatMessage::new("user", user_content),
        ],
        total_chars,
    }
}

/// Build an `agent-cache` turn reusing the exact byte-0 `prefix_tag` and `agent_prefix` across
/// cold, warm, and parked turns while varying only the trailing user turn.
pub fn assemble_agent_turn(
    prefix_tag: &str,
    agent_prefix: &str,
    gen_tokens: usize,
    turn_mode: &str,
) -> String {
    let turn_tail = agent_turn_tail(gen_tokens, turn_mode);
    let mut prompt =
        String::with_capacity(prefix_tag.len() + agent_prefix.len() + turn_tail.len() + 2);
    prompt.push_str(prefix_tag);
    prompt.push_str(agent_prefix);
    prompt.push_str(&turn_tail);
    prompt
}

/// Unrelated short side request sent between `warm` and `parked` turns to test KV parking vs eviction.
pub fn assemble_side_request(nonce: &str) -> String {
    let tag = format!("[bench-side:{nonce}] ");
    let body = generate_synthetic_body(1800, 991);
    format!(
        "{tag}{body}\n\nTask: Write one short sentence summarizing the main keyword frequency above."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_point_calibration_hits_within_three_percent_despite_template_overhead() {
        // Simulated chat tokenizer: constant 47-token structured-message overhead + 1 token per 5.15 chars.
        let fake_tokenize = |prompt: &PromptMessages| -> usize {
            let text = prompt
                .messages
                .iter()
                .map(|message| message.content.as_str())
                .collect::<String>();
            47 + ((text.len() as f64) / 5.15).round() as usize
        };

        let tag1 = cold_nonce_tag("cal-1");
        let tag2 = cold_nonce_tag("cal-2");
        let p1 = assemble_prompt_messages(&tag1, &generate_synthetic_body(600, 101), 16, false);
        let p2 = assemble_prompt_messages(&tag2, &generate_synthetic_body(2800, 102), 16, false);

        let cal = PromptCalibrator::fit_two_point(
            p1.total_chars,
            fake_tokenize(&p1),
            p2.total_chars,
            fake_tokenize(&p2),
        )
        .expect("calibration fit");

        for target in [512usize, 2048, 8192] {
            let tag = cold_nonce_tag("rep-a1b2c3d4");
            let wrap = wrapper_char_len(&tag, 256, false);
            let body_chars = cal.target_body_chars(target, wrap);
            let prompt =
                assemble_prompt_messages(&tag, &generate_synthetic_body(body_chars, 7), 256, false);
            let actual = fake_tokenize(&prompt);
            let rel_err = (actual as f64 - target as f64).abs() / target as f64;
            assert!(
                rel_err <= 0.03,
                "target={target} actual={actual} rel_err={rel_err:.4}"
            );
        }
    }

    #[test]
    fn structured_prompts_keep_system_prefix_stable_across_warm_followup() {
        let body = generate_synthetic_body(1200, 42);
        let tag = cold_nonce_tag("uuid-1111");
        let cold = assemble_prompt_messages(&tag, &body, 128, false);
        let warm = assemble_prompt_messages(&tag, &body, 128, true);

        assert_eq!(cold.messages.len(), 2);
        assert_eq!(cold.messages[0].role, "system");
        assert_eq!(cold.messages[1].role, "user");
        assert!(cold.messages[0]
            .content
            .starts_with("[bench-nonce:uuid-1111] "));
        assert_eq!(cold.messages[0].content, warm.messages[0].content);
        assert!(cold.messages[1].content.contains("Task:"));
        assert!(warm.messages[1].content.contains("Follow-up:"));
        assert_eq!(
            cold.total_chars,
            assemble_prompt(&tag, &body, 128, false).len()
        );
    }

    #[test]
    fn structured_agent_turns_share_prefix_and_vary_only_final_user_turn() {
        let prefix = generate_agent_prefix_body(1200, 7);
        let tag = "[bench-agent:test] ";
        let cold = assemble_agent_turn_messages(tag, &prefix, 192, "cold");
        let warm = assemble_agent_turn_messages(tag, &prefix, 192, "warm");
        let parked = assemble_agent_turn_messages(tag, &prefix, 192, "parked");

        assert_eq!(cold.messages[0].content, warm.messages[0].content);
        assert_eq!(cold.messages[0].content, parked.messages[0].content);
        assert!(cold.messages[1].content.contains("User (Turn 1)"));
        assert!(warm.messages[1].content.contains("User (Turn 2)"));
        assert!(parked.messages[1].content.contains("User (Turn 3)"));
        assert!(!cold.messages[1].content.contains(&prefix));
    }

    #[test]
    fn cold_nonces_sit_at_byte_zero_and_warm_shares_exact_prefix() {
        let body = generate_synthetic_body(1200, 42);
        let t1 = cold_nonce_tag("uuid-1111");
        let t2 = cold_nonce_tag("uuid-2222");
        let p1 = assemble_prompt(&t1, &body, 128, false);
        let p2 = assemble_prompt(&t2, &body, 128, false);
        let p_warm = assemble_prompt(&t2, &body, 128, true);

        assert!(p1.starts_with("[bench-nonce:uuid-1111] "));
        assert!(p2.starts_with("[bench-nonce:uuid-2222] "));
        assert_ne!(&p1[..24], &p2[..24]);

        // Warm followup shares the entire byte-0 prefix + synthetic body byte-for-byte with p2!
        let shared_len = t2.len() + body.len();
        assert_eq!(&p2[..shared_len], &p_warm[..shared_len]);
        assert_ne!(p2, p_warm);
    }
}
