//! Reproducible release-mode benchmark for `orbit-core` Claude JSONL transcript parsing.
//!
//! Run with:
//! `cargo run --release -p orbit-core --example bench_transcript`

use std::hint::black_box;
use std::time::{Duration, Instant};

use orbit_core::agent_usage::ClaudeUsageReader;

fn median_ms(samples: &mut [Duration]) -> f64 {
    samples.sort();
    samples[samples.len() / 2].as_secs_f64() * 1_000.0
}

fn main() {
    let target = 16 * 1024 * 1024;
    let mut payload = Vec::with_capacity(target + 512);
    let mut lines = 0usize;
    while payload.len() < target {
        let entry = format!(
            "{{\"type\":\"assistant\",\"timestamp\":\"2026-12-27T18:10:00Z\",\"message\":{{\"id\":\"msg_{lines}\",\"model\":\"claude-sonnet-4-6\",\"usage\":{{\"input_tokens\":1420,\"output_tokens\":380,\"cache_read_input_tokens\":48200,\"cache_creation_input_tokens\":640}}}}}}\n"
        );
        payload.extend_from_slice(entry.as_bytes());
        lines += 1;
    }

    // Warmup
    {
        let mut reader = ClaudeUsageReader::default();
        reader.feed(&payload[..512 * 1024]);
        black_box(reader.summary());
    }

    let mut samples = Vec::with_capacity(5);
    let mut total_tokens = 0u64;
    for _ in 0..5 {
        let mut reader = ClaudeUsageReader::default();
        let t0 = Instant::now();
        for chunk in payload.chunks(64 * 1024) {
            reader.feed(chunk);
        }
        let summary = reader.summary();
        total_tokens = black_box(summary.totals.total());
        samples.push(t0.elapsed());
    }

    let ms = median_ms(&mut samples);
    let mib_s = (payload.len() as f64 / (1024.0 * 1024.0)) / (ms / 1_000.0);
    let klines_s = (lines as f64 / 1_000.0) / (ms / 1_000.0);

    println!("=== orbit-core release benchmarks ===");
    println!(
        "transcript_jsonl:   {mib_s:.1} MiB/s ({klines_s:.0}k events/s, 16 MiB / {lines} events in {ms:.1} ms, tokens={total_tokens})"
    );
}
