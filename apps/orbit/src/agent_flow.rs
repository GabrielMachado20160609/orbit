//! Contas do fluxo da aba do Claude (duração e título de cada passo), sem nada de tela, para
//! poderem ser testadas. Os passos vêm do leitor do transcript ([`orbit_core::agent_trace`]);
//! a árvore e os desenhos ficam em [`crate::trace_flow`].

use chrono::{DateTime, Utc};
use orbit_core::agent_trace::TraceStep;
use orbit_core::SubtaskState;

/// Duração de um passo: até o fim, ou até agora se ainda roda. `None` sem horário de início.
pub fn duration_ms(step: &TraceStep, now: DateTime<Utc>) -> Option<i64> {
    let start = step.started?;
    let end = match step.ended {
        Some(end) => end,
        None if matches!(step.state, SubtaskState::Running | SubtaskState::Pending) => now,
        None => return None,
    };
    Some((end - start).num_milliseconds().max(0))
}

/// Duração curta para a coluna da direita: `340 ms`, `4,2 s`, `38 s`, `2 min 05 s`.
pub fn duration_label(ms: i64, decimal_comma: bool) -> String {
    if ms < 1_000 {
        return format!("{ms} ms");
    }
    if ms < 10_000 {
        let tenths = ms / 100;
        let sep = if decimal_comma { ',' } else { '.' };
        return format!("{}{sep}{} s", tenths / 10, tenths % 10);
    }
    let secs = ms / 1_000;
    if secs < 60 {
        return format!("{secs} s");
    }
    format!("{} min {:02} s", secs / 60, secs % 60)
}

/// O que mostrar como título: o resumo do passo, ou a entrada quando não há resumo.
pub fn step_title(step: &TraceStep) -> String {
    let text = if step.title.trim().is_empty() {
        step.input.as_str()
    } else {
        step.title.as_str()
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use orbit_core::agent_trace::StepKind;

    fn step(kind: StepKind, tool: &str, title: &str, state: SubtaskState) -> TraceStep {
        TraceStep {
            id: format!("{tool}-{title}"),
            kind,
            tool: tool.to_string(),
            title: title.to_string(),
            input: String::new(),
            output: String::new(),
            state,
            started: None,
            ended: None,
            level: 0,
            inner: Vec::new(),
        }
    }

    #[test]
    fn durations_use_now_while_running() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 17, 12, 0, 0).unwrap();
        let mut s = step(StepKind::Tool, "Bash", "x", SubtaskState::Running);
        s.started = Some(t0);
        let now = t0 + chrono::Duration::milliseconds(4_250);
        assert_eq!(duration_ms(&s, now), Some(4_250));
        s.state = SubtaskState::Done;
        assert_eq!(duration_ms(&s, now), None);
        s.ended = Some(t0 + chrono::Duration::milliseconds(800));
        assert_eq!(duration_ms(&s, now), Some(800));
    }

    #[test]
    fn duration_labels() {
        assert_eq!(duration_label(340, true), "340 ms");
        assert_eq!(duration_label(4_250, true), "4,2 s");
        assert_eq!(duration_label(4_250, false), "4.2 s");
        assert_eq!(duration_label(38_000, true), "38 s");
        assert_eq!(duration_label(125_000, true), "2 min 05 s");
    }

    #[test]
    fn title_falls_back_to_input_on_one_line() {
        let mut s = step(StepKind::Tool, "mcp__x", "", SubtaskState::Done);
        s.input = "{\"a\":\n 1}".to_string();
        assert_eq!(step_title(&s), "{\"a\": 1}");
    }
}
