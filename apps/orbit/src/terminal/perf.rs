//! Medicao de desempenho do terminal, ligada por `ORBIT_PERF=1`.
//!
//! A cada 2 s escreve no stderr uma linha com quadros por segundo do canvas do terminal,
//! quantos quadros precisaram redesenhar o grid, o tempo medio e o p95 de montar o grid e a
//! latencia de entrada (tecla ate o primeiro quadro redesenhado depois dela).
//! Desligado, cada chamada custa uma leitura de `OnceLock`.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const REPORT_EVERY: Duration = Duration::from_secs(2);
/// Latencia maior que isso nao conta (tecla sem eco, como Shift sozinho).
const MAX_LATENCY: Duration = Duration::from_millis(1000);

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ORBIT_PERF").is_some_and(|v| v != "0"))
}

#[derive(Default)]
struct Stats {
    window_start: Option<Instant>,
    frames: u32,
    rebuild_times: Vec<Duration>,
    latencies: Vec<Duration>,
    pending_input: Option<Instant>,
}

fn stats() -> &'static Mutex<Stats> {
    static STATS: OnceLock<Mutex<Stats>> = OnceLock::new();
    STATS.get_or_init(|| Mutex::new(Stats::default()))
}

/// Tecla enviada ao terminal.
pub fn record_input() {
    if !enabled() {
        return;
    }
    if let Ok(mut s) = stats().lock() {
        s.pending_input.get_or_insert_with(Instant::now);
    }
}

/// Um quadro do canvas do terminal; `rebuild` e o tempo de montar o grid quando o cache foi
/// invalidado (ou `None` quando o quadro reaproveitou o cache).
pub fn record_frame(rebuild: Option<Duration>) {
    if !enabled() {
        return;
    }
    let Ok(mut s) = stats().lock() else {
        return;
    };
    let now = Instant::now();
    let start = *s.window_start.get_or_insert(now);
    s.frames += 1;
    if let Some(took) = rebuild {
        s.rebuild_times.push(took);
        if let Some(input) = s.pending_input.take() {
            let latency = now.duration_since(input);
            if latency <= MAX_LATENCY {
                s.latencies.push(latency);
            }
        }
    }
    let elapsed = now.duration_since(start);
    if elapsed >= REPORT_EVERY {
        eprintln!("{}", report_line(&s, elapsed));
        *s = Stats {
            pending_input: s.pending_input,
            ..Stats::default()
        };
    }
}

fn report_line(s: &Stats, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64().max(0.001);
    format!(
        "orbit-perf: fps={:.1} redesenhos={} grid_medio={} grid_p95={} latencia_media={} latencia_p95={} teclas={}",
        f64::from(s.frames) / secs,
        s.rebuild_times.len(),
        fmt_ms(mean(&s.rebuild_times)),
        fmt_ms(percentile(&s.rebuild_times, 95)),
        fmt_ms(mean(&s.latencies)),
        fmt_ms(percentile(&s.latencies, 95)),
        s.latencies.len(),
    )
}

fn fmt_ms(value: Option<Duration>) -> String {
    match value {
        Some(d) => format!("{:.2}ms", d.as_secs_f64() * 1000.0),
        None => "-".to_string(),
    }
}

pub(crate) fn mean(values: &[Duration]) -> Option<Duration> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<Duration>() / values.len() as u32)
}

pub(crate) fn percentile(values: &[Duration], pct: usize) -> Option<Duration> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() * pct).div_ceil(100)).saturating_sub(1);
    sorted.get(idx.min(sorted.len() - 1)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_and_percentile() {
        let values: Vec<_> = (1..=100).map(Duration::from_millis).collect();
        assert_eq!(mean(&values), Some(Duration::from_micros(50_500)));
        assert_eq!(percentile(&values, 95), Some(Duration::from_millis(95)));
        assert_eq!(percentile(&values[..1], 95), Some(Duration::from_millis(1)));
        assert_eq!(mean(&[]), None);
    }

    #[test]
    fn report_line_formats_numbers() {
        let s = Stats {
            frames: 120,
            rebuild_times: vec![Duration::from_millis(2), Duration::from_millis(4)],
            latencies: vec![Duration::from_millis(10)],
            ..Stats::default()
        };
        let line = report_line(&s, Duration::from_secs(2));
        assert!(line.contains("fps=60.0"), "{line}");
        assert!(line.contains("grid_medio=3.00ms"), "{line}");
        assert!(line.contains("latencia_media=10.00ms"), "{line}");
        assert!(line.contains("teclas=1"), "{line}");
    }
}
