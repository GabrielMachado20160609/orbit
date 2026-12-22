//! Medicao de desempenho do terminal, ligada por `ORBIT_PERF=1`.
//!
//! A cada 2 s escreve no stderr uma linha com quadros por segundo do canvas do terminal,
//! quantos quadros precisaram redesenhar o grid, o tempo medio e o p95 de montar o grid e a
//! latencia de entrada (tecla ate o primeiro quadro redesenhado depois dela).
//! Tambem mostra quanto a saida do shell espera ate aparecer, a mensagem que mais prendeu a
//! interface e quantas passaram de um quadro (16 ms): sao as travadas que se sente.
//! No Windows o app nao tem stderr visivel: `ORBIT_PERF=C:\\caminho\\orbit-perf.log` grava as
//! mesmas linhas no arquivo. Desligado, cada chamada custa uma leitura de `OnceLock`.

use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const REPORT_EVERY: Duration = Duration::from_secs(2);
/// Latencia maior que isso nao conta (tecla sem eco, como Shift sozinho).
const MAX_LATENCY: Duration = Duration::from_millis(1000);
/// Um quadro a 60 Hz: uma mensagem que demora mais que isso atrasa a tela.
const STALL: Duration = Duration::from_millis(16);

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
    /// Chegada da primeira saida do shell que ainda nao foi desenhada.
    pending_output: Option<SystemTime>,
    output_waits: Vec<Duration>,
    slowest_update: Option<(Duration, String)>,
    slowest_view: Option<Duration>,
    stalls: u32,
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

/// Saida do shell lida em `at` e ja entregue ao emulador.
pub fn record_output(at: SystemTime) {
    if !enabled() {
        return;
    }
    if let Ok(mut s) = stats().lock() {
        s.pending_output.get_or_insert(at);
    }
}

/// Roda `f` (o tratamento de uma mensagem) medindo quanto tempo prendeu a interface.
pub fn time_update<M: fmt::Debug, T>(message: M, f: impl FnOnce(M) -> T) -> T {
    if !enabled() {
        return f(message);
    }
    let name = message_name(&message);
    let started = Instant::now();
    let out = f(message);
    let took = started.elapsed();
    if let Ok(mut s) = stats().lock() {
        if took >= STALL {
            s.stalls += 1;
        }
        if s.slowest_update.as_ref().is_none_or(|(d, _)| took > *d) {
            s.slowest_update = Some((took, name));
        }
    }
    out
}

/// Roda `f` (a montagem da tela) medindo o tempo.
pub fn time_view<T>(f: impl FnOnce() -> T) -> T {
    if !enabled() {
        return f();
    }
    let started = Instant::now();
    let out = f();
    let took = started.elapsed();
    if let Ok(mut s) = stats().lock() {
        s.slowest_view = s.slowest_view.max(Some(took));
    }
    out
}

/// So o nome da mensagem: o conteudo pode ser grande ou ter texto digitado.
fn message_name(message: &impl fmt::Debug) -> String {
    struct Name(String);
    impl fmt::Write for Name {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let end = s.find(|c: char| !c.is_alphanumeric()).unwrap_or(s.len());
            self.0.push_str(&s[..end]);
            if end == s.len() {
                Ok(())
            } else {
                Err(fmt::Error)
            }
        }
    }
    let mut name = Name(String::new());
    let _ = write!(name, "{message:?}");
    name.0
}

fn emit(line: &str) {
    eprintln!("{line}");
    let Some(target) = std::env::var_os("ORBIT_PERF").filter(|v| v != "1") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(target)
    {
        let _ = writeln!(file, "{line}");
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
        if let Some(at) = s.pending_output.take() {
            s.output_waits.push(at.elapsed().unwrap_or_default());
        }
    }
    let elapsed = now.duration_since(start);
    if elapsed >= REPORT_EVERY {
        emit(&report_line(&s, elapsed));
        *s = Stats {
            pending_input: s.pending_input,
            pending_output: s.pending_output,
            ..Stats::default()
        };
    }
}

fn report_line(s: &Stats, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64().max(0.001);
    format!(
        "orbit-perf: fps={:.1} redesenhos={} grid_medio={} grid_p95={} latencia_media={} latencia_p95={} teclas={} \
         saida_media={} saida_p95={} saida_max={} travadas={} msg_max={} view_max={}",
        f64::from(s.frames) / secs,
        s.rebuild_times.len(),
        fmt_ms(mean(&s.rebuild_times)),
        fmt_ms(percentile(&s.rebuild_times, 95)),
        fmt_ms(mean(&s.latencies)),
        fmt_ms(percentile(&s.latencies, 95)),
        s.latencies.len(),
        fmt_ms(mean(&s.output_waits)),
        fmt_ms(percentile(&s.output_waits, 95)),
        fmt_ms(s.output_waits.iter().max().copied()),
        s.stalls,
        s.slowest_update.as_ref().map_or_else(
            || "-".to_string(),
            |(took, name)| format!("{}({name})", fmt_ms(Some(*took)))
        ),
        fmt_ms(s.slowest_view),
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
    fn message_name_leaves_the_content_out() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Msg {
            Plain,
            Typed(String),
            Named { text: String },
        }
        assert_eq!(message_name(&Msg::Plain), "Plain");
        assert_eq!(message_name(&Msg::Typed("senha".into())), "Typed");
        let named = Msg::Named {
            text: "senha".into(),
        };
        assert_eq!(message_name(&named), "Named");
    }

    #[test]
    fn report_line_formats_numbers() {
        let s = Stats {
            frames: 120,
            rebuild_times: vec![Duration::from_millis(2), Duration::from_millis(4)],
            latencies: vec![Duration::from_millis(10)],
            output_waits: vec![Duration::from_millis(5), Duration::from_millis(7)],
            slowest_update: Some((Duration::from_millis(42), "PollPty".to_string())),
            stalls: 1,
            ..Stats::default()
        };
        let line = report_line(&s, Duration::from_secs(2));
        assert!(line.contains("fps=60.0"), "{line}");
        assert!(line.contains("grid_medio=3.00ms"), "{line}");
        assert!(line.contains("latencia_media=10.00ms"), "{line}");
        assert!(line.contains("teclas=1"), "{line}");
        assert!(line.contains("saida_media=6.00ms"), "{line}");
        assert!(line.contains("saida_max=7.00ms"), "{line}");
        assert!(
            line.contains("travadas=1 msg_max=42.00ms(PollPty)"),
            "{line}"
        );
    }
}
