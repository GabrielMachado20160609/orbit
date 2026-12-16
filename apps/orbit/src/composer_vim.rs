//! Modo Vim do compositor de prompt (Configurações > Terminal, desligado por padrão).
//!
//! Um subconjunto do modo normal do Vim, traduzido para as ações do `text_editor` do
//! Iced 0.13: movimento (h j k l w b e 0 ^ $ gg G), edição (x X D C dd dw cw cc d$ c$),
//! entrada no modo de inserção (i a I A o O) e colar (p). Desfazer (u) e copiar para um
//! registro (y) ficam de fora porque o editor do Iced 0.13 não tem histórico nem lê a
//! seleção no meio de uma sequência de teclas.

use iced::keyboard::key::Named;
use iced::widget::text_editor::{Binding, Motion};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimMode {
    #[default]
    Insert,
    Normal,
}

/// Estado do modo Vim enquanto o compositor está aberto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VimState {
    pub mode: VimMode,
    /// Operador à espera da segunda tecla (`d`, `c` ou `g`).
    pub pending: Option<char>,
}

/// O que o app faz além de editar o texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimCommand {
    Normal,
    Insert,
    Pending(Option<char>),
    Paste,
}

impl VimState {
    pub fn apply(&mut self, command: VimCommand) {
        match command {
            VimCommand::Normal => {
                self.mode = VimMode::Normal;
                self.pending = None;
            }
            VimCommand::Insert => {
                self.mode = VimMode::Insert;
                self.pending = None;
            }
            VimCommand::Pending(key) => self.pending = key,
            VimCommand::Paste => self.pending = None,
        }
    }
}

/// Tecla do modo normal: um caractere digitado ou uma tecla com nome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalKey {
    Char(char),
    Named(Named),
}

/// Traduz uma tecla do modo normal. `None` ignora a tecla (não insere nada).
pub fn normal_binding<M: Clone>(
    key: NormalKey,
    pending: Option<char>,
    to_message: impl Fn(VimCommand) -> M,
) -> Option<Binding<M>> {
    let custom = |command| Binding::Custom(to_message(command));
    let moving = |motion| Binding::Move(motion);
    let delete_to = |motion| vec![Binding::Select(motion), Binding::Delete];

    let mut steps: Vec<Binding<M>> = match (pending, key) {
        (Some('d'), NormalKey::Char('d')) => vec![
            moving(Motion::Home),
            Binding::Select(Motion::Down),
            Binding::Delete,
        ],
        (Some('d'), NormalKey::Char('w' | 'e')) => delete_to(Motion::WordRight),
        (Some('d'), NormalKey::Char('b')) => delete_to(Motion::WordLeft),
        (Some('d'), NormalKey::Char('$')) => delete_to(Motion::End),
        (Some('d'), NormalKey::Char('0' | '^')) => delete_to(Motion::Home),
        (Some('c'), NormalKey::Char('w' | 'e')) => {
            let mut steps = delete_to(Motion::WordRight);
            steps.push(custom(VimCommand::Insert));
            steps
        }
        (Some('c'), NormalKey::Char('c')) => vec![
            moving(Motion::Home),
            Binding::Select(Motion::End),
            Binding::Delete,
            custom(VimCommand::Insert),
        ],
        (Some('c'), NormalKey::Char('$')) => {
            let mut steps = delete_to(Motion::End);
            steps.push(custom(VimCommand::Insert));
            steps
        }
        (Some('g'), NormalKey::Char('g')) => vec![moving(Motion::DocumentStart)],
        // Operador seguido de outra tecla: desiste, como o Vim.
        (Some(_), _) => vec![],
        (None, key) => match key {
            NormalKey::Char('d' | 'c' | 'g') => {
                let NormalKey::Char(op) = key else {
                    unreachable!()
                };
                return Some(custom(VimCommand::Pending(Some(op))));
            }
            NormalKey::Char('h') | NormalKey::Named(Named::ArrowLeft | Named::Backspace) => {
                vec![moving(Motion::Left)]
            }
            NormalKey::Char('l' | ' ') | NormalKey::Named(Named::ArrowRight) => {
                vec![moving(Motion::Right)]
            }
            NormalKey::Char('j') | NormalKey::Named(Named::ArrowDown | Named::Enter) => {
                vec![moving(Motion::Down)]
            }
            NormalKey::Char('k') | NormalKey::Named(Named::ArrowUp) => vec![moving(Motion::Up)],
            NormalKey::Char('w' | 'e') => vec![moving(Motion::WordRight)],
            NormalKey::Char('b') => vec![moving(Motion::WordLeft)],
            NormalKey::Char('0' | '^') | NormalKey::Named(Named::Home) => {
                vec![moving(Motion::Home)]
            }
            NormalKey::Char('$') | NormalKey::Named(Named::End) => vec![moving(Motion::End)],
            NormalKey::Char('G') => vec![moving(Motion::DocumentEnd)],
            NormalKey::Named(Named::PageUp) => vec![moving(Motion::PageUp)],
            NormalKey::Named(Named::PageDown) => vec![moving(Motion::PageDown)],
            NormalKey::Char('x') | NormalKey::Named(Named::Delete) => vec![Binding::Delete],
            NormalKey::Char('X') => vec![Binding::Backspace],
            NormalKey::Char('D') => delete_to(Motion::End),
            NormalKey::Char('C') => {
                let mut steps = delete_to(Motion::End);
                steps.push(custom(VimCommand::Insert));
                steps
            }
            NormalKey::Char('i') | NormalKey::Named(Named::Insert) => {
                vec![custom(VimCommand::Insert)]
            }
            NormalKey::Char('a') => vec![moving(Motion::Right), custom(VimCommand::Insert)],
            NormalKey::Char('A') => vec![moving(Motion::End), custom(VimCommand::Insert)],
            NormalKey::Char('I') => vec![moving(Motion::Home), custom(VimCommand::Insert)],
            NormalKey::Char('o') => vec![
                moving(Motion::End),
                Binding::Enter,
                custom(VimCommand::Insert),
            ],
            NormalKey::Char('O') => vec![
                moving(Motion::Home),
                Binding::Enter,
                moving(Motion::Up),
                custom(VimCommand::Insert),
            ],
            NormalKey::Char('p' | 'P') => vec![custom(VimCommand::Paste)],
            _ => return None,
        },
    };
    if pending.is_some() {
        steps.push(custom(VimCommand::Pending(None)));
    }
    match steps.len() {
        0 => None,
        1 => steps.pop(),
        _ => Some(Binding::Sequence(steps)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(key: NormalKey, pending: Option<char>) -> Option<Binding<VimCommand>> {
        normal_binding(key, pending, |c| c)
    }

    #[test]
    fn motions_map_to_editor_moves() {
        assert_eq!(
            bind(NormalKey::Char('h'), None),
            Some(Binding::Move(Motion::Left))
        );
        assert_eq!(
            bind(NormalKey::Char('$'), None),
            Some(Binding::Move(Motion::End))
        );
        assert_eq!(
            bind(NormalKey::Named(Named::ArrowDown), None),
            Some(Binding::Move(Motion::Down))
        );
    }

    #[test]
    fn operators_wait_for_second_key() {
        assert_eq!(
            bind(NormalKey::Char('d'), None),
            Some(Binding::Custom(VimCommand::Pending(Some('d'))))
        );
        assert_eq!(
            bind(NormalKey::Char('w'), Some('d')),
            Some(Binding::Sequence(vec![
                Binding::Select(Motion::WordRight),
                Binding::Delete,
                Binding::Custom(VimCommand::Pending(None)),
            ]))
        );
        assert_eq!(
            bind(NormalKey::Char('g'), Some('g')),
            Some(Binding::Sequence(vec![
                Binding::Move(Motion::DocumentStart),
                Binding::Custom(VimCommand::Pending(None)),
            ]))
        );
        // Combinação desconhecida só limpa o operador.
        assert_eq!(
            bind(NormalKey::Char('z'), Some('d')),
            Some(Binding::Custom(VimCommand::Pending(None)))
        );
    }

    #[test]
    fn change_ends_in_insert_mode() {
        let Some(Binding::Sequence(steps)) = bind(NormalKey::Char('C'), None) else {
            panic!("C should be a sequence");
        };
        assert_eq!(steps.last(), Some(&Binding::Custom(VimCommand::Insert)));
        let Some(Binding::Sequence(steps)) = bind(NormalKey::Char('w'), Some('c')) else {
            panic!("cw should be a sequence");
        };
        assert!(steps.contains(&Binding::Custom(VimCommand::Insert)));
    }

    #[test]
    fn other_letters_are_not_typed() {
        assert_eq!(bind(NormalKey::Char('q'), None), None);
        assert_eq!(bind(NormalKey::Char('u'), None), None);
    }

    #[test]
    fn state_follows_commands() {
        let mut state = VimState::default();
        assert_eq!(state.mode, VimMode::Insert);
        state.apply(VimCommand::Normal);
        state.apply(VimCommand::Pending(Some('d')));
        assert_eq!(state.pending, Some('d'));
        state.apply(VimCommand::Insert);
        assert_eq!(
            state,
            VimState {
                mode: VimMode::Insert,
                pending: None
            }
        );
    }
}
