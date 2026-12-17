//! Fluxo ao vivo da aba do Claude: o que o agente está fazendo, passo a passo, num painel ao
//! lado do terminal.
//!
//! Os passos vêm do mesmo leitor do grafo da execução ([`orbit_core::agent_trace`]), que lê o
//! transcript local do Claude Code. Aqui ficam só as contas do painel (duração, arquivos
//! alterados, resumo do pedido atual), sem nada de tela, para poderem ser testadas.

use chrono::{DateTime, Utc};
use orbit_core::agent_trace::{StepKind, TraceStep};
use orbit_core::SubtaskState;

/// Quantos passos o painel guarda (os pedidos mais recentes que couberem).
pub const MAX_STEPS: usize = 80;

/// Ferramentas que mudam arquivos; o título delas é o nome do arquivo.
const EDIT_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// Resumo do pedido mais recente, para o topo do painel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Summary {
    /// Ferramentas e subagentes chamados no pedido.
    pub tools: usize,
    /// Quantos ainda estão rodando.
    pub running: usize,
    /// Quantos falharam.
    pub failed: usize,
    /// Arquivos alterados, na ordem em que apareceram, sem repetir.
    pub files: Vec<String>,
    /// O pedido terminou com uma resposta.
    pub answered: bool,
}

/// Passos do pedido mais recente: do último `Prompt` até o fim.
pub fn last_turn(steps: &[TraceStep]) -> &[TraceStep] {
    let start = steps
        .iter()
        .rposition(|s| s.kind == StepKind::Prompt)
        .unwrap_or(0);
    &steps[start..]
}

/// Resumo de um pedido (contando o que rodou dentro dos subagentes nos arquivos alterados).
pub fn summarize(turn: &[TraceStep]) -> Summary {
    let mut out = Summary::default();
    for step in turn {
        match step.kind {
            StepKind::Tool | StepKind::Subagent => {
                out.tools += 1;
                match step.state {
                    SubtaskState::Running | SubtaskState::Pending => out.running += 1,
                    SubtaskState::Failed => out.failed += 1,
                    _ => {}
                }
            }
            StepKind::Reply => out.answered = true,
            StepKind::Prompt => {}
        }
    }
    collect_files(turn, &mut out.files);
    out
}

fn collect_files(steps: &[TraceStep], files: &mut Vec<String>) {
    for step in steps {
        if step.kind == StepKind::Tool
            && EDIT_TOOLS.contains(&step.tool.as_str())
            && !step.title.is_empty()
            && step.state != SubtaskState::Failed
            && !files.contains(&step.title)
        {
            files.push(step.title.clone());
        }
        collect_files(&step.inner, files);
    }
}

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
    fn last_turn_starts_at_the_latest_prompt() {
        let steps = vec![
            step(StepKind::Prompt, "", "um", SubtaskState::Done),
            step(StepKind::Tool, "Read", "a.rs", SubtaskState::Done),
            step(StepKind::Prompt, "", "dois", SubtaskState::Done),
            step(StepKind::Tool, "Bash", "cargo test", SubtaskState::Running),
        ];
        let turn = last_turn(&steps);
        assert_eq!(turn.len(), 2);
        assert_eq!(turn[0].title, "dois");
        assert_eq!(last_turn(&[]).len(), 0);
    }

    #[test]
    fn summary_counts_tools_and_files_once() {
        let mut sub = step(StepKind::Subagent, "Explore", "procura", SubtaskState::Done);
        sub.inner = vec![step(StepKind::Tool, "Write", "novo.rs", SubtaskState::Done)];
        let turn = vec![
            step(StepKind::Prompt, "", "pedido", SubtaskState::Done),
            step(StepKind::Tool, "Edit", "app.rs", SubtaskState::Done),
            step(StepKind::Tool, "Edit", "app.rs", SubtaskState::Done),
            step(StepKind::Tool, "Edit", "falhou.rs", SubtaskState::Failed),
            step(StepKind::Tool, "Bash", "cargo test", SubtaskState::Running),
            sub,
        ];
        let s = summarize(&turn);
        assert_eq!(s.tools, 5);
        assert_eq!(s.running, 1);
        assert_eq!(s.failed, 1);
        assert_eq!(s.files, vec!["app.rs".to_string(), "novo.rs".to_string()]);
        assert!(!s.answered);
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
