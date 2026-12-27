//! Live terminal dashboard (`ghnt top`) built with `ratatui` + `crossterm`.
//!
//! Runs over SSH / tmux with zero browser or port forwarding, sharing the exact same
//! `UsageStore` + `RuntimeCoordinator` + `HardwareProber` structs inside the single binary.

use crate::adapters::RuntimeCoordinator;
use crate::config::GhntConfig;
use crate::demo::{seed_demo_store, DemoRuntimeEngine};
use crate::models::{LiveRuntime, RecentWindowStats};
use crate::store::{BreakdownRow, QueryFilter, SummaryResponse, TimeseriesBucket, UsageStore};
use chrono::{DateTime, Local, Utc};
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Sparkline, Table},
    Frame, Terminal,
};
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RANGES: &[&str] = &["1h", "24h", "7d", "all"];

const SAPPHIRE: Color = Color::Rgb(56, 152, 255);
const READ_BLUE: Color = Color::Rgb(59, 130, 246);
const THINK_AMBER: Color = Color::Rgb(245, 158, 11);
const GEN_GREEN: Color = Color::Rgb(34, 197, 94);
const CACHE_CYAN: Color = Color::Rgb(6, 182, 212);
const ERR_RED: Color = Color::Rgb(239, 68, 68);
const DIM: Color = Color::Rgb(148, 163, 184);

pub struct TuiState {
    pub range_idx: usize,
    pub paused: bool,
    pub demo: bool,
    pub runtime: LiveRuntime,
    pub recent: RecentWindowStats,
    pub summary: SummaryResponse,
    pub series: Vec<TimeseriesBucket>,
    pub top_models: Vec<BreakdownRow>,
    pub recent_reqs: Vec<crate::models::RequestRecord>,
    pub db_label: String,
    pub total_stored: u64,
}

impl TuiState {
    pub fn range(&self) -> &'static str {
        RANGES[self.range_idx % RANGES.len()]
    }
}

fn fmt_tok(n: i64) -> String {
    let f = n as f64;
    if f >= 1e9 {
        format!("{:.2}B", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1}M", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1}K", f / 1e3)
    } else {
        n.to_string()
    }
}

fn fmt_gib(bytes: i64) -> String {
    format!("{:.1}G", bytes as f64 / 1_073_741_824.0)
}

fn fmt_money(sym: &str, v: f64) -> String {
    if v > 0.0 && v < 1.0 {
        format!("{sym}{v:.3}")
    } else {
        format!("{sym}{v:.2}")
    }
}

fn fmt_time_hms(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "--:--:--".to_string())
}

pub fn render_tui(frame: &mut Frame, st: &TuiState) {
    let area = frame.area();
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header
            Constraint::Length(9), // Live Hardware + KPIs
            Constraint::Min(10),   // Sparkline + Models | Recent Requests
            Constraint::Length(1), // Footer help
        ])
        .split(area);

    render_header(frame, root[0], st);

    let top_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(root[1]);
    render_hardware_panel(frame, top_cols[0], st);
    render_kpi_panel(frame, top_cols[1], st);

    let bot_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(root[2]);
    let left_bot = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(6), Constraint::Min(6)])
        .split(bot_cols[0]);
    render_sparkline(frame, left_bot[0], st);
    render_top_models(frame, left_bot[1], st);
    render_recent_requests(frame, bot_cols[1], st);

    let help = Line::from(vec![
        Span::styled(" [1]1h [2]24h [3]7d [4]All ", Style::default().fg(SAPPHIRE)),
        Span::styled(" [p]ause ", Style::default().fg(THINK_AMBER)),
        Span::styled(" [r]efresh ", Style::default().fg(GEN_GREEN)),
        Span::styled(" [q]uit ", Style::default().fg(ERR_RED)),
        Span::styled(
            format!(
                "  |  db: {} ({} req)  |  5m: {} tok ({}/min)",
                st.db_label,
                st.total_stored,
                fmt_tok(st.recent.tokens_5m),
                fmt_tok(st.recent.tok_per_min_5m.round() as i64)
            ),
            Style::default().fg(DIM),
        ),
    ]);
    frame.render_widget(Paragraph::new(help), root[3]);
}

fn render_header(frame: &mut Frame, area: Rect, st: &TuiState) {
    let primary = st.runtime.active_models.first();
    let (phase_lbl, phase_col) = match primary.and_then(|m| m.live.as_ref()) {
        Some(l) if l.phase.as_deref() == Some("reading") || l.state == "prefill" => {
            ("READING", READ_BLUE)
        }
        Some(l) if l.phase.as_deref() == Some("thinking") => ("THINKING", THINK_AMBER),
        Some(l) if l.state == "generating" => ("GENERATING", GEN_GREEN),
        Some(_) => ("IDLE", DIM),
        None => ("NO ENGINE", DIM),
    };
    let model_lbl = primary
        .map(|m| {
            if m.live_tok_s > 0.0 {
                format!("{} ({} · {:.1} t/s)", m.model, m.engine, m.live_tok_s)
            } else {
                format!("{} ({})", m.model, m.engine)
            }
        })
        .unwrap_or_else(|| "idle / log mode".to_string());

    let live_tag = if st.paused {
        Span::styled(
            " ◇ PAUSED ",
            Style::default()
                .fg(Color::Black)
                .bg(THINK_AMBER)
                .add_modifier(Modifier::BOLD),
        )
    } else if st.demo {
        Span::styled(
            " ◆ DEMO ",
            Style::default()
                .fg(Color::Black)
                .bg(SAPPHIRE)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            " ◆ LIVE ",
            Style::default()
                .fg(Color::Black)
                .bg(GEN_GREEN)
                .add_modifier(Modifier::BOLD),
        )
    };

    let line = Line::from(vec![
        Span::styled(
            " ◆ GHNT ",
            Style::default().fg(SAPPHIRE).add_modifier(Modifier::BOLD),
        ),
        live_tag,
        Span::raw("  "),
        Span::styled(
            format!(" {phase_lbl} "),
            Style::default()
                .fg(Color::Black)
                .bg(phase_col)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            model_lbl,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "   [range: {}]  {}",
                st.range(),
                fmt_time_hms(st.runtime.ts)
            ),
            Style::default().fg(DIM),
        ),
    ]);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(SAPPHIRE));
    frame.render_widget(Paragraph::new(line).block(block), area);
}

fn render_hardware_panel(frame: &mut Frame, area: Rect, st: &TuiState) {
    let block = Block::default()
        .title(" Hardware & Memory ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let hw = st
        .runtime
        .active_models
        .first()
        .and_then(|m| m.hardware.as_ref())
        .or(st.runtime.hardware.as_ref());

    let Some(hw) = hw else {
        frame.render_widget(
            Paragraph::new("No GPU/host telemetry available").style(Style::default().fg(DIM)),
            inner,
        );
        return;
    };

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Min(1),
        ])
        .split(inner);

    let gpu_title = if hw.gpus.len() > 1 {
        format!("{} GPUs · primary: {}", hw.gpus.len(), hw.gpu_name)
    } else if !hw.gpu_name.is_empty() {
        hw.gpu_name.clone()
    } else {
        "GPU Telemetry".to_string()
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            gpu_title,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        rows[0],
    );

    if let (Some(used), Some(total)) = (hw.vram_used, hw.vram_total) {
        let ratio = if total > 0 {
            (used as f64 / total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let g = Gauge::default()
            .gauge_style(Style::default().fg(SAPPHIRE).bg(Color::DarkGray))
            .ratio(ratio)
            .label(format!(
                "VRAM {} / {} ({:.0}%)",
                fmt_gib(used),
                fmt_gib(total),
                ratio * 100.0
            ));
        frame.render_widget(g, rows[1]);
    }
    if let (Some(used), Some(total)) = (hw.ram_used, hw.ram_total) {
        let ratio = if total > 0 {
            (used as f64 / total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let g = Gauge::default()
            .gauge_style(Style::default().fg(CACHE_CYAN).bg(Color::DarkGray))
            .ratio(ratio)
            .label(format!(
                "RAM  {} / {} ({:.0}%)",
                fmt_gib(used),
                fmt_gib(total),
                ratio * 100.0
            ));
        frame.render_widget(g, rows[2]);
    }

    let stats_line = Line::from(vec![
        Span::styled(
            format!(
                "GPU {}%  ",
                hw.gpu_util
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into())
            ),
            Style::default().fg(GEN_GREEN),
        ),
        Span::styled(
            format!(
                "TEMP {}°C  ",
                hw.gpu_temp
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into())
            ),
            Style::default().fg(READ_BLUE),
        ),
        Span::styled(
            format!(
                "PWR {}W/{}W  ",
                hw.gpu_power
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".into()),
                hw.gpu_power_limit
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".into())
            ),
            Style::default().fg(THINK_AMBER),
        ),
        Span::styled(
            format!(
                "CPU {}%",
                hw.cpu
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".into())
            ),
            Style::default().fg(CACHE_CYAN),
        ),
    ]);
    frame.render_widget(Paragraph::new(stats_line), rows[3]);
}

fn render_kpi_panel(frame: &mut Frame, area: Rect, st: &TuiState) {
    let block = Block::default()
        .title(format!(" Key Metrics ({}) ", st.range()))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let c = &st.summary.current;
    let sym = &st.summary.currency_symbol;
    let cache_txt = c
        .cache_rate
        .map(|r| format!("{:.1}% ({} cached)", r * 100.0, fmt_tok(c.cached_tokens)))
        .unwrap_or_else(|| "—".into());
    let dec_txt = match (c.decode_p50, c.decode_p95) {
        (Some(p50), Some(p95)) => format!("{p50:.1} t/s  (p95 {p95:.1})"),
        (Some(p50), None) => format!("{p50:.1} t/s"),
        _ => "—".into(),
    };
    let lat_txt = format!(
        "TTFT {} · 1st-out {}",
        c.ttft_p50
            .map(|v| format!("{v:.2}s"))
            .unwrap_or_else(|| "—".into()),
        c.ttfa_p50
            .map(|v| format!("{v:.2}s"))
            .unwrap_or_else(|| "—".into()),
    );
    let cost_txt = match c.cloud_cost {
        Some(cc) => format!("{} (estimated reference cloud rates)", fmt_money(sym, cc)),
        None => "Unmapped (no cloud reference rates)".to_string(),
    };

    let lines = vec![
        Line::from(vec![
            Span::styled("Tokens:    ", Style::default().fg(DIM)),
            Span::styled(
                fmt_tok(c.total_tokens),
                Style::default().fg(SAPPHIRE).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  ({} in · {} out)",
                    fmt_tok(c.input_tokens),
                    fmt_tok(c.output_tokens)
                ),
                Style::default().fg(DIM),
            ),
        ]),
        Line::from(vec![
            Span::styled("Requests:  ", Style::default().fg(DIM)),
            Span::styled(
                format!("{}", c.reqs),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ({} ok · {} err)", c.ok, c.errs),
                Style::default().fg(if c.errs > 0 { ERR_RED } else { DIM }),
            ),
        ]),
        Line::from(vec![
            Span::styled("Cache Hit: ", Style::default().fg(DIM)),
            Span::styled(cache_txt, Style::default().fg(CACHE_CYAN)),
        ]),
        Line::from(vec![
            Span::styled("Decode:    ", Style::default().fg(DIM)),
            Span::styled(dec_txt, Style::default().fg(GEN_GREEN)),
        ]),
        Line::from(vec![
            Span::styled("Latency:   ", Style::default().fg(DIM)),
            Span::styled(lat_txt, Style::default().fg(THINK_AMBER)),
        ]),
        Line::from(vec![
            Span::styled("Est. cloud:", Style::default().fg(DIM)),
            Span::styled(format!(" {cost_txt}"), Style::default().fg(Color::White)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_sparkline(frame: &mut Frame, area: Rect, st: &TuiState) {
    let data: Vec<u64> = st
        .series
        .iter()
        .map(|b| (b.input_tokens + b.output_tokens).max(0) as u64)
        .collect();
    let spark = Sparkline::default()
        .block(
            Block::default()
                .title(format!(" Token Activity ({}) ", st.range()))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .data(&data)
        .style(Style::default().fg(SAPPHIRE));
    frame.render_widget(spark, area);
}

fn render_top_models(frame: &mut Frame, area: Rect, st: &TuiState) {
    let sym = &st.summary.currency_symbol;
    let rows: Vec<Row> = st
        .top_models
        .iter()
        .take(8)
        .map(|m| {
            Row::new(vec![
                Cell::from(m.key.clone()),
                Cell::from(format!("{}", m.reqs)),
                Cell::from(fmt_tok(m.total_tokens)),
                Cell::from(
                    m.cache_rate
                        .map(|r| format!("{:.0}%", r * 100.0))
                        .unwrap_or_else(|| "—".into()),
                ),
                Cell::from(
                    m.cloud_cost
                        .map(|v| fmt_money(sym, v))
                        .unwrap_or_else(|| "—".into()),
                ),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Min(18),
            Constraint::Length(6),
            Constraint::Length(8),
            Constraint::Length(6),
            Constraint::Length(8),
        ],
    )
    .header(
        Row::new(vec!["Model", "Req", "Tokens", "Cache", "Est. cloud"])
            .style(Style::default().fg(DIM).add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title(" Top Models ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(table, area);
}

fn render_recent_requests(frame: &mut Frame, area: Rect, st: &TuiState) {
    let rows: Vec<Row> = st
        .recent_reqs
        .iter()
        .take(15)
        .map(|r| {
            let st_style = if r.status == 200 {
                Style::default().fg(GEN_GREEN)
            } else {
                Style::default().fg(ERR_RED)
            };
            Row::new(vec![
                Cell::from(fmt_time_hms(r.ts)),
                Cell::from(r.model.clone()),
                Cell::from(r.client.clone()),
                Cell::from(format!("{}", r.status)).style(st_style),
                Cell::from(format!(
                    "{}/{}",
                    fmt_tok(r.input_tokens),
                    fmt_tok(r.output_tokens)
                )),
                Cell::from(
                    r.decode_x10
                        .map(|d| format!("{:.0}t/s", d as f64 / 10.0))
                        .unwrap_or_else(|| "—".into()),
                ),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(8),
            Constraint::Min(14),
            Constraint::Length(9),
            Constraint::Length(4),
            Constraint::Length(12),
            Constraint::Length(7),
        ],
    )
    .header(
        Row::new(vec!["Time", "Model", "Harness", "St", "In/Out", "Dec"])
            .style(Style::default().fg(DIM).add_modifier(Modifier::BOLD)),
    )
    .block(
        Block::default()
            .title(" Recent Requests ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(table, area);
}

pub async fn run_top(
    cfg: GhntConfig,
    initial_range: &str,
    demo: bool,
    probe_runtime: bool,
) -> Result<(), String> {
    let store = Arc::new(UsageStore::open(&cfg, demo)?);
    let mut demo_engine = if demo {
        seed_demo_store(&store, 240, 72, 42)?;
        Some(DemoRuntimeEngine::new(7))
    } else {
        None
    };
    let coordinator = if !demo && probe_runtime {
        Some(RuntimeCoordinator::from_config(&cfg).await?)
    } else {
        None
    };

    let range_idx = RANGES
        .iter()
        .position(|&r| r.eq_ignore_ascii_case(initial_range))
        .unwrap_or(1);

    let init_rt = if let Some(ref mut eng) = demo_engine {
        eng.tick().0
    } else if let Some(ref coord) = coordinator {
        coord.probe().await
    } else {
        LiveRuntime::empty(Utc::now().timestamp())
    };

    let mut state = build_tui_state(&store, init_rt, range_idx, demo)?;

    enable_raw_mode().map_err(|e| format!("failed enabling raw terminal mode: {e}"))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| format!("failed entering alt screen: {e}"))?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(|e| format!("terminal init failed: {e}"))?;

    let tick_rate = Duration::from_millis(1000);
    let mut last_tick = Instant::now();
    let res: Result<(), String> = loop {
        if let Err(e) = terminal.draw(|f| render_tui(f, &state)) {
            break Err(format!("draw error: {e}"));
        }

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout).unwrap_or(false) {
            if let Ok(Event::Key(key)) = event::read() {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break Ok(()),
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        break Ok(())
                    }
                    KeyCode::Char('p') | KeyCode::Char(' ') => state.paused = !state.paused,
                    KeyCode::Char('1') => {
                        state.range_idx = 0;
                        refresh_store_views(&store, &mut state);
                    }
                    KeyCode::Char('2') => {
                        state.range_idx = 1;
                        refresh_store_views(&store, &mut state);
                    }
                    KeyCode::Char('3') => {
                        state.range_idx = 2;
                        refresh_store_views(&store, &mut state);
                    }
                    KeyCode::Char('4') => {
                        state.range_idx = 3;
                        refresh_store_views(&store, &mut state);
                    }
                    KeyCode::Char('r') => {
                        last_tick = Instant::now() - tick_rate;
                    }
                    _ => {}
                }
            }
        }

        if last_tick.elapsed() >= tick_rate {
            last_tick = Instant::now();
            if !state.paused {
                if !demo {
                    let _ = store.sync();
                }
                if let Some(ref mut eng) = demo_engine {
                    let (rt, rec) = eng.tick();
                    if let Some(r) = rec {
                        let _ = store.insert_record(&r);
                    }
                    state.runtime = rt;
                } else if let Some(ref coord) = coordinator {
                    state.runtime = coord.probe().await;
                }
                refresh_store_views(&store, &mut state);
            }
        }
    };

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    res
}

fn build_tui_state(
    store: &UsageStore,
    runtime: LiveRuntime,
    range_idx: usize,
    demo: bool,
) -> Result<TuiState, String> {
    let range = RANGES[range_idx % RANGES.len()].to_string();
    let filter = QueryFilter {
        range: Some(range),
        ..Default::default()
    };
    let summary = store.query_summary(&filter)?;
    let series = store.query_timeseries(&filter, "auto").unwrap_or_default();
    let top_models = store.query_breakdown(&filter, "model").unwrap_or_default();
    let recent_reqs = store
        .query_requests_paginated(&filter, 1, 15, "ts", "desc", None)
        .map(|p| p.items)
        .unwrap_or_default();
    let recent = store.recent_window_stats(None, 300).unwrap_or_default();

    Ok(TuiState {
        range_idx,
        paused: false,
        demo,
        runtime,
        recent,
        summary,
        series,
        top_models,
        recent_reqs,
        db_label: store.db_path_display(),
        total_stored: store.total_records(),
    })
}

fn refresh_store_views(store: &UsageStore, st: &mut TuiState) {
    let filter = QueryFilter {
        range: Some(st.range().to_string()),
        ..Default::default()
    };
    if let Ok(s) = store.query_summary(&filter) {
        st.summary = s;
    }
    if let Ok(ts) = store.query_timeseries(&filter, "auto") {
        st.series = ts;
    }
    if let Ok(tm) = store.query_breakdown(&filter, "model") {
        st.top_models = tm;
    }
    if let Ok(p) = store.query_requests_paginated(&filter, 1, 15, "ts", "desc", None) {
        st.recent_reqs = p.items;
    }
    if let Ok(r) = store.recent_window_stats(None, 300) {
        st.recent = r;
    }
    st.total_stored = store.total_records();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_config;
    use ratatui::backend::TestBackend;

    #[test]
    fn tui_renders_demo_frame_cleanly_in_test_backend() {
        let cfg = demo_config("127.0.0.1".into(), 0, 1.0);
        let store = UsageStore::open(&cfg, true).unwrap();
        seed_demo_store(&store, 80, 48, 77).unwrap();
        let mut eng = DemoRuntimeEngine::new(3);
        let (rt, _) = eng.tick();
        let st = build_tui_state(&store, rt, 1, true).unwrap();

        let backend = TestBackend::new(120, 34);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render_tui(f, &st)).unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                text.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(text.contains("GHNT"));
        assert!(text.contains("Hardware & Memory"));
        assert!(text.contains("Key Metrics"));
        assert!(text.contains("Top Models"));
        assert!(text.contains("Recent Requests"));
    }
}
