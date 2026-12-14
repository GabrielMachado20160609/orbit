//! Navegação por teclado entre os campos de diálogos e painéis com formulário.
//!
//! `Tab` vai para o próximo campo e `Shift+Tab` volta ao anterior. Só vale quando nenhum
//! widget consumiu a tecla (o editor de código, por exemplo, usa `Tab` para indentar) e
//! sem `Ctrl`/`Alt`/`Super`, que ficam com os atalhos do app (`Ctrl+Tab` troca de aba).

use iced::event::{self, Event};
use iced::keyboard::{self, key::Named, Key};

/// Para onde o foco do teclado deve ir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMove {
    Next,
    Previous,
}

/// Traduz `Tab`/`Shift+Tab` em um movimento de foco.
pub fn focus_move_for_event(event: &Event, status: event::Status) -> Option<FocusMove> {
    if status != event::Status::Ignored {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    if !matches!(key, Key::Named(Named::Tab)) {
        return None;
    }
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    Some(if modifiers.shift() {
        FocusMove::Previous
    } else {
        FocusMove::Next
    })
}

/// Tarefa do iced que move o foco entre os campos de texto visíveis.
pub fn focus_task<T>(direction: FocusMove) -> iced::Task<T> {
    match direction {
        FocusMove::Next => iced::widget::focus_next(),
        FocusMove::Previous => iced::widget::focus_previous(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Location, Modifiers};

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: Location::Standard,
            modifiers,
            text: None,
        })
    }

    #[test]
    fn tab_and_shift_tab_move_focus_forward_and_back() {
        let tab = press(Key::Named(Named::Tab), Modifiers::empty());
        assert_eq!(
            focus_move_for_event(&tab, event::Status::Ignored),
            Some(FocusMove::Next)
        );
        let shift_tab = press(Key::Named(Named::Tab), Modifiers::SHIFT);
        assert_eq!(
            focus_move_for_event(&shift_tab, event::Status::Ignored),
            Some(FocusMove::Previous)
        );
    }

    #[test]
    fn tab_consumed_by_a_widget_or_with_app_modifiers_is_left_alone() {
        let tab = press(Key::Named(Named::Tab), Modifiers::empty());
        assert_eq!(focus_move_for_event(&tab, event::Status::Captured), None);
        for modifiers in [Modifiers::CTRL, Modifiers::ALT, Modifiers::LOGO] {
            let chord = press(Key::Named(Named::Tab), modifiers);
            assert_eq!(focus_move_for_event(&chord, event::Status::Ignored), None);
        }
        let ctrl_shift = press(Key::Named(Named::Tab), Modifiers::CTRL | Modifiers::SHIFT);
        assert_eq!(
            focus_move_for_event(&ctrl_shift, event::Status::Ignored),
            None
        );
    }

    #[test]
    fn other_keys_and_releases_do_not_move_focus() {
        let enter = press(Key::Named(Named::Enter), Modifiers::empty());
        assert_eq!(focus_move_for_event(&enter, event::Status::Ignored), None);
        let letter = press(Key::Character("t".into()), Modifiers::empty());
        assert_eq!(focus_move_for_event(&letter, event::Status::Ignored), None);
        let release = Event::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Named(Named::Tab),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
        });
        assert_eq!(focus_move_for_event(&release, event::Status::Ignored), None);
    }
}
