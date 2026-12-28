//! Reproducible release-mode microbenchmarks for `orbit-term`.
//!
//! Run with:
//! `cargo run --release -p orbit-term --example bench_perf`

use std::hint::black_box;
use std::time::{Duration, Instant};

use orbit_term::{search_rows, SearchOptions, TerminalEmulator};

fn median_ms(samples: &mut [Duration]) -> f64 {
    samples.sort();
    samples[samples.len() / 2].as_secs_f64() * 1_000.0
}

fn build_ascii_payload(target_bytes: usize) -> (Vec<u8>, usize) {
    let sample = b"test crates::orbit_term::emulator::streaming_throughput ... ok (0.14 ms)\r\n";
    let mut buf = Vec::with_capacity(target_bytes + sample.len());
    let mut lines = 0usize;
    while buf.len() < target_bytes {
        buf.extend_from_slice(sample);
        lines += 1;
    }
    (buf, lines)
}

fn build_truecolor_payload(target_bytes: usize) -> (Vec<u8>, usize) {
    let mut buf = Vec::with_capacity(target_bytes + 256);
    let mut lines = 0usize;
    while buf.len() < target_bytes {
        let r = ((lines * 37) % 200 + 40) as u8;
        let g = ((lines * 73) % 200 + 40) as u8;
        let b = ((lines * 19) % 200 + 40) as u8;
        let line = format!(
            "\x1b[38;2;{r};{g};{b}m+\x1b[0m \x1b[1mcrates/orbit-core/src/flow.rs:{lines}\x1b[0m \x1b[38;2;140;160;255mfn\x1b[0m dispatch_node(id: &str) -> Result<Outcome>\r\n"
        );
        buf.extend_from_slice(line.as_bytes());
        lines += 1;
    }
    (buf, lines)
}

fn main() {
    let (ascii_buf, ascii_lines) = build_ascii_payload(32 * 1024 * 1024);
    let (color_buf, color_lines) = build_truecolor_payload(16 * 1024 * 1024);

    // 1. Plain ASCII VT streaming (32 MiB into 120x40 grid with 10,000-line scrollback)
    {
        let mut emu = TerminalEmulator::new(120, 40, 10_000);
        emu.feed(&ascii_buf[..1024 * 1024]); // warmup
    }
    let mut ascii_samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let mut emu = TerminalEmulator::new(120, 40, 10_000);
        let t0 = Instant::now();
        for chunk in ascii_buf.chunks(64 * 1024) {
            emu.feed(chunk);
        }
        black_box(emu.history_size());
        ascii_samples.push(t0.elapsed());
    }
    let ascii_ms = median_ms(&mut ascii_samples);
    let ascii_mib_s = (ascii_buf.len() as f64 / (1024.0 * 1024.0)) / (ascii_ms / 1_000.0);
    let ascii_klines_s = (ascii_lines as f64 / 1_000.0) / (ascii_ms / 1_000.0);

    // 2. 24-bit Truecolor ANSI SGR streaming (16 MiB)
    {
        let mut emu = TerminalEmulator::new(120, 40, 10_000);
        emu.feed(&color_buf[..512 * 1024]); // warmup
    }
    let mut color_samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let mut emu = TerminalEmulator::new(120, 40, 10_000);
        let t0 = Instant::now();
        for chunk in color_buf.chunks(64 * 1024) {
            emu.feed(chunk);
        }
        black_box(emu.history_size());
        color_samples.push(t0.elapsed());
    }
    let color_ms = median_ms(&mut color_samples);
    let color_mib_s = (color_buf.len() as f64 / (1024.0 * 1024.0)) / (color_ms / 1_000.0);
    let color_klines_s = (color_lines as f64 / 1_000.0) / (color_ms / 1_000.0);

    // Prepare a full 10,000-line scrollback emulator for reflow, search, and compaction
    let mut full = TerminalEmulator::new(120, 40, 10_000);
    let mut fill = Vec::with_capacity(10_500 * 96);
    for i in 0..10_500usize {
        if i % 250 == 0 {
            fill.extend_from_slice(
                format!("ERROR[E0425] orbit-host/src/flow.rs:{i}: unresolved token budget\r\n")
                    .as_bytes(),
            );
        } else {
            fill.extend_from_slice(
                format!(
                    "INFO  step={i:05} worker=claude-code file=crates/orbit-core/src/agent_usage.rs status=ok\r\n"
                )
                .as_bytes(),
            );
        }
    }
    full.feed(&fill);
    let rows = full.searchable_rows();

    // 3. Literal scrollback search across 10,000 lines
    let mut lit_samples = Vec::with_capacity(11);
    let mut lit_hits = 0usize;
    for _ in 0..11 {
        let t0 = Instant::now();
        let hits = search_rows(
            rows.iter().map(|(l, s)| (*l, s.as_str())),
            "unresolved token",
            SearchOptions::default(),
        )
        .expect("valid literal query");
        lit_hits = black_box(hits.len());
        lit_samples.push(t0.elapsed());
    }
    let lit_ms = median_ms(&mut lit_samples);

    // 4. Regex scrollback search across 10,000 lines
    let mut rx_samples = Vec::with_capacity(11);
    let mut rx_hits = 0usize;
    for _ in 0..11 {
        let t0 = Instant::now();
        let hits = search_rows(
            rows.iter().map(|(l, s)| (*l, s.as_str())),
            r"ERROR\[E\d+\].*flow\.rs:\d+",
            SearchOptions {
                regex: true,
                case_sensitive: true,
            },
        )
        .expect("valid regex query");
        rx_hits = black_box(hits.len());
        rx_samples.push(t0.elapsed());
    }
    let rx_ms = median_ms(&mut rx_samples);

    // 5. Window resize / reflow on 10,000-line scrollback (120x40 -> 80x40 -> 140x45)
    let mut reflow_samples = Vec::with_capacity(11);
    for _ in 0..11 {
        let t0 = Instant::now();
        black_box(full.resize(80, 40));
        black_box(full.resize(140, 45));
        reflow_samples.push(t0.elapsed() / 2);
    }
    let reflow_ms = median_ms(&mut reflow_samples);

    // 6. Scrollback archive compaction (compressing 8,000 oldest lines)
    let mut compact_samples = Vec::with_capacity(5);
    let mut last_report = None;
    for _ in 0..5 {
        let mut emu = TerminalEmulator::new(120, 40, 10_000);
        emu.feed(&fill);
        let t0 = Instant::now();
        let report = emu.compact_history(2_000);
        compact_samples.push(t0.elapsed());
        last_report = report;
    }
    let compact_ms = median_ms(&mut compact_samples);

    println!("=== orbit-term release benchmarks ===");
    println!(
        "vt_plain_ascii:     {ascii_mib_s:.1} MiB/s ({ascii_klines_s:.0}k lines/s, 32 MiB in {ascii_ms:.1} ms)"
    );
    println!(
        "vt_truecolor_ansi:  {color_mib_s:.1} MiB/s ({color_klines_s:.0}k lines/s, 16 MiB in {color_ms:.1} ms)"
    );
    println!(
        "search_literal_10k: {lit_ms:.2} ms ({} rows, {lit_hits} hits)",
        rows.len()
    );
    println!(
        "search_regex_10k:   {rx_ms:.2} ms ({} rows, {rx_hits} hits)",
        rows.len()
    );
    println!("reflow_10k_lines:   {reflow_ms:.2} ms per resize (120x40 <-> 80x40 <-> 140x45)");
    if let Some(rep) = last_report {
        println!("compact_8k_lines:   {compact_ms:.2} ms ({rep:?})");
    }
}
