//! Cartões na saída dos comandos (testes e JSON): a leitura em segundo plano e o que cada botão
//! faz. O reconhecimento está em `orbit_core::output_cards`; o desenho, em
//! `terminal::output_card`.

use orbit_core::output_cards::{pretty_json, read_output, OutputCard};

use super::send_comments::{repo_root_of, same_dir};
use super::*;
use crate::terminal::{build_tests_prompt, BlockCard, CardAction, CardTarget};

/// Texto das falhas mandado ao agente.
const MAX_DETAILS: usize = 6_000;
/// Pastas de repositório lembradas, para não consultar o disco a cada conferida.
const MAX_ROOTS: usize = 256;

#[derive(Debug, Clone)]
pub enum Msg {
    /// Uma saída virou cartão.
    Read(SessionId, BlockId, OutputCard),
    Nothing,
}

#[derive(Default)]
pub(super) struct OutputCards {
    roots: HashMap<PathBuf, PathBuf>,
}

impl OutputCards {
    /// Repositório ou worktree que contém `dir`, ou a própria pasta fora de um repositório.
    fn root_of(&mut self, dir: &Path) -> PathBuf {
        if let Some(root) = self.roots.get(dir) {
            return root.clone();
        }
        if self.roots.len() >= MAX_ROOTS {
            self.roots.clear();
        }
        let root = repo_root_of(dir).unwrap_or_else(|| dir.to_path_buf());
        self.roots.insert(dir.to_path_buf(), root.clone());
        root
    }
}

/// Fica com o destino que o botão já mostra enquanto ele servir. Sem um, prefere quem está livre.
/// O último da lista é o agente novo.
fn choose(shown: Option<&CardTarget>, picked: bool, options: &[(CardTarget, bool)]) -> usize {
    let kept = shown.and_then(|shown| {
        options.iter().position(|(option, _)| match shown.session {
            Some(_) => option.session == shown.session,
            None => (picked || options.len() == 1) && option == shown,
        })
    });
    kept.or_else(|| {
        options
            .iter()
            .position(|(option, free)| option.session.is_some() && *free)
    })
    .unwrap_or(0)
}

impl OrbitApp {
    /// Lê, fora da interface, a saída dos comandos que terminaram.
    pub(super) fn read_finished_outputs(&mut self, session: SessionId) -> Task<Message> {
        if !self.config.output_cards || !self.session_blocks_enabled(session) {
            return Task::none();
        }
        let Some(term) = self.terminals.get_mut(&session) else {
            return Task::none();
        };
        Task::batch(term.unread_outputs().into_iter().map(|unread| {
            Task::perform(
                git_panel::run_blocking(move || {
                    let card = read_output(&unread.command, &unread.output, unread.exit_code);
                    card.map(|card| (unread.block, card))
                }),
                move |read| {
                    Message::OutputCards(match read.flatten() {
                        Some((block, card)) => Msg::Read(session, block, card),
                        None => Msg::Nothing,
                    })
                },
            )
        }))
    }

    pub(super) fn handle_output_cards(&mut self, msg: Msg) {
        let Msg::Read(session, block, card) = msg else {
            return;
        };
        if let Some(term) = self.terminals.get_mut(&session) {
            let command = term.block_command(block).unwrap_or_default();
            term.set_card(block, BlockCard::new(card, &command));
        }
        self.refresh_card_targets();
    }

    /// Confere a que agente o botão de cada cartão manda as falhas.
    pub(super) fn refresh_card_targets(&mut self) {
        let cards: Vec<(SessionId, BlockId, PathBuf)> = self
            .terminals
            .iter()
            .flat_map(|(sid, term)| {
                term.failing_cards()
                    .map(move |(block, cwd)| (*sid, block, cwd.map(PathBuf::from)))
            })
            .filter_map(|(sid, block, cwd)| {
                let cwd = cwd.or_else(|| self.session_ref(sid).map(|s| s.cwd.clone()))?;
                Some((sid, block, cwd))
            })
            .collect();
        if cards.is_empty() {
            return;
        }
        let agents: Vec<(SessionId, PathBuf)> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter())
            .filter(|s| {
                self.agent_trackers
                    .get(&s.id)
                    .is_some_and(|t| !t.status().is_exited())
            })
            .map(|s| (s.id, s.cwd.clone()))
            .collect();
        let mut titles: Vec<String> = agents
            .iter()
            .map(|(sid, _)| self.session_tab_title(*sid))
            .collect();
        orbit_host::queue::number_repeated(&mut titles);
        let agents: Vec<(CardTarget, bool, PathBuf)> = agents
            .into_iter()
            .zip(titles)
            .map(|((sid, cwd), name)| {
                let free = self.agent_hold(sid).is_none();
                let target = CardTarget {
                    session: Some(sid),
                    name,
                };
                (target, free, cwd)
            })
            .collect();
        let agents: Vec<(CardTarget, bool, PathBuf)> = agents
            .into_iter()
            .map(|(target, free, cwd)| (target, free, self.output_cards.root_of(&cwd)))
            .collect();
        let new_agent = self.first_available_agent().map(|kind| CardTarget {
            session: None,
            name: kind.tab_title().to_string(),
        });
        for (sid, block, cwd) in cards {
            let root = self.output_cards.root_of(&cwd);
            let options: Vec<(CardTarget, bool)> = agents
                .iter()
                .filter(|(target, _, at)| target.session != Some(sid) && same_dir(at, &root))
                .map(|(target, free, _)| (target.clone(), *free))
                .chain(new_agent.clone().map(|target| (target, true)))
                .collect();
            if let Some(term) = self.terminals.get_mut(&sid) {
                term.update_card(block, |card| {
                    let mut at = choose(card.target.as_ref(), card.picked, &options);
                    // "Trocar agente": o seguinte ao que estava no botão.
                    if std::mem::take(&mut card.pick_next) && !options.is_empty() {
                        at = (at + 1) % options.len();
                        card.picked = true;
                    }
                    let target = options.get(at).map(|(target, _)| target.clone());
                    card.target = target;
                    card.other_targets = options.len() > 1;
                });
            }
        }
    }

    pub(super) fn handle_card_action(
        &mut self,
        session: SessionId,
        block: BlockId,
        action: CardAction,
    ) -> Task<Message> {
        match action {
            CardAction::ToggleOutput => {
                if let Some(term) = self.terminals.get_mut(&session) {
                    term.toggle_block_expanded(block);
                }
            }
            CardAction::SendToAgent => return self.send_failures(session, block),
            CardAction::NextAgent => {
                if let Some(term) = self.terminals.get_mut(&session) {
                    term.update_card(block, |card| card.pick_next = true);
                }
                self.refresh_card_targets();
            }
            CardAction::RerunFailed => self.rerun_failed_tests(session, block),
            CardAction::OpenFailure(index) => return self.open_failure(session, block, index),
            CardAction::OpenJson => {
                let output = self
                    .terminals
                    .get(&session)
                    .and_then(|t| t.extract_block_output(block));
                if let Some(json) = output.as_deref().and_then(pretty_json) {
                    let task = self.open_virtual_buffer(tr("saída.json").to_string(), &json);
                    self.sync_terminal_focus();
                    return task;
                }
            }
        }
        Task::none()
    }

    /// Manda as falhas ao agente que o botão mostra; se ele não pode receber agora, diz por quê
    /// e nada é enviado.
    pub(super) fn send_failures(&mut self, session: SessionId, block: BlockId) -> Task<Message> {
        let Some(term) = self.terminals.get(&session) else {
            return Task::none();
        };
        let Some((card, info)) = term.card(block).zip(term.blocks().block_by_id(block)) else {
            return Task::none();
        };
        let (Some(report), Some(target)) = (card.failures(), card.target.clone()) else {
            return Task::none();
        };
        let details = orbit_core::secrets::mask_secrets(&report.details(MAX_DETAILS)).0;
        let command = orbit_core::secrets::mask_secrets(&info.command).0;
        let (exit_code, cwd) = (info.exit_code, info.cwd.clone());
        let Some(vault_context) = self.vault_context_for(
            session,
            Some(&command),
            PromptAction::SendFailures(session, block),
        ) else {
            return Task::none();
        };
        let text = build_tests_prompt(
            &command,
            &details,
            exit_code,
            cwd.as_deref(),
            vault_context.as_deref(),
        );

        let Some(agent) = target.session else {
            let dir = cwd
                .map(PathBuf::from)
                .or_else(|| self.session_ref(session).map(|s| s.cwd.clone()))
                .map(|dir| self.output_cards.root_of(&dir));
            let kind = self
                .first_available_agent()
                .filter(|kind| kind.tab_title() == target.name);
            let Some(kind) = kind else {
                self.refresh_card_targets();
                self.block_notice =
                    Some(tr("O agente do botão mudou. Confira e clique de novo.").into());
                return Task::none();
            };
            if let Some(agent) = self.launch_agent_at(kind, dir) {
                self.pending_agent_input
                    .insert(agent, (bracketed_paste_submit(&text), Instant::now()));
                self.block_notice = Some(trf("Falhas enviadas: {name}", &[("name", &target.name)]));
            }
            return Task::none();
        };
        self.check_draft(agent);
        if let Some(why) = self.map_refusal(agent) {
            self.block_notice = Some(why);
            self.refresh_card_targets();
            return Task::none();
        }
        let task = self.submit_to_agent(agent, &text);
        self.block_notice = Some(trf("Falhas enviadas: {name}", &[("name", &target.name)]));
        task
    }

    fn rerun_failed_tests(&mut self, session: SessionId, block: BlockId) {
        let Some(term) = self.terminals.get_mut(&session) else {
            return;
        };
        if term.has_running_block() || term.is_alt_screen() {
            self.block_notice = Some(tr("Espere o comando atual terminar.").into());
            return;
        }
        let Some(command) = term.card(block).and_then(|card| card.rerun.clone()) else {
            return;
        };
        term.scroll_to_bottom();
        term.clear_selection();
        if let Some(Err(err)) = self.host.get(session).map(|pty| pty.send_command(&command)) {
            self.block_notice = Some(err.to_string());
        }
    }

    /// Abre o arquivo da falha. O caminho vem da pasta do comando ou, num workspace, de uma
    /// acima dela.
    fn open_failure(&mut self, session: SessionId, block: BlockId, index: usize) -> Task<Message> {
        let Some(term) = self.terminals.get(&session) else {
            return Task::none();
        };
        let place = term
            .card(block)
            .and_then(BlockCard::failures)
            .and_then(|report| report.failures.get(index)?.location.clone());
        let Some(place) = place else {
            return Task::none();
        };
        let cwd = term
            .blocks()
            .block_by_id(block)
            .and_then(|b| b.cwd.clone())
            .map(PathBuf::from)
            .or_else(|| self.session_ref(session).map(|s| s.cwd.clone()))
            .unwrap_or_else(|| PathBuf::from("."));
        let base = cwd
            .ancestors()
            .take(4)
            .find(|dir| dir.join(&place.path).is_file())
            .unwrap_or(&cwd)
            .to_path_buf();
        let target = LinkTarget::File {
            raw_path: place.path,
            line: Some(place.line as usize),
            col: None,
        };
        self.open_detected_link(target, &base, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: Option<SessionId>, name: &str) -> CardTarget {
        CardTarget {
            session: id,
            name: name.into(),
        }
    }

    #[test]
    fn the_button_keeps_its_agent_until_it_is_gone() {
        let (a, b) = (SessionId::new_v4(), SessionId::new_v4());
        let new = target(None, "Claude");
        let options = [
            (target(Some(a), "a"), false),
            (target(Some(b), "b"), true),
            (new.clone(), true),
        ];
        // The free one first; after that, whoever the button already shows, busy or renamed.
        assert_eq!(choose(None, false, &options), 1);
        assert_eq!(
            choose(Some(&target(Some(a), "old name")), false, &options),
            0
        );
        // A new agent is only the first choice without an open one.
        assert_eq!(choose(Some(&new), false, &options), 1);
        assert_eq!(choose(Some(&new), true, &options), 2);
        assert_eq!(choose(None, false, &options[2..]), 0);
        // Its agent closed.
        assert_eq!(choose(Some(&target(Some(b), "b")), true, &options[..1]), 0);
    }

    #[test]
    fn folders_of_the_same_repository_share_a_root() {
        let dir = std::env::temp_dir().join(format!("orbit-cards-{}", SessionId::new_v4()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        let mut cards = OutputCards::default();
        assert_eq!(cards.root_of(&dir.join("a/b")), dir);
        assert_eq!(cards.root_of(&dir), dir);
        assert_eq!(cards.roots.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
