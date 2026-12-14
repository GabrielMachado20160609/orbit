//! "Atalhos" page in Settings: lists the rebindable shortcuts and records a new
//! chord for one of them. Validation and matching live in [`crate::shortcuts`].

use std::collections::BTreeMap;

use iced::keyboard::{self, key::Named, Key};
use iced::widget::{button, column, container, horizontal_space, row, text};
use iced::{Alignment, Element, Event, Length};

use crate::i18n::{tr, trf};
use crate::shortcuts::{self, AppShortcut, Chord, Remappable, REMAPPABLE};
use crate::theme::{self, ThemeTokens};

#[derive(Debug, Clone)]
pub enum Msg {
    StartRecording(AppShortcut),
    CancelRecording,
    Captured(Chord),
    ResetOne(AppShortcut),
    ResetAll,
}

/// Turns a key press into a recording message. Esc cancels; presses without Ctrl
/// (or bare modifiers) are ignored so the user can keep trying.
pub fn capture(event: &Event) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modified_key,
        modifiers,
        ..
    }) = event
    else {
        return None;
    };
    if matches!(key, Key::Named(Named::Escape)) {
        return Some(Msg::CancelRecording);
    }
    Chord::from_event(key, modified_key, *modifiers).map(Msg::Captured)
}

fn entry_for(action: AppShortcut) -> Option<&'static Remappable> {
    REMAPPABLE.iter().find(|e| e.action == action)
}

/// Binds `chord` to `action` in the saved map. Returns the notice to show on refusal.
pub fn assign(
    map: &mut BTreeMap<String, String>,
    action: AppShortcut,
    chord: Chord,
) -> Result<(), String> {
    let Some(entry) = entry_for(action) else {
        return Err(tr("Esse atalho não pode ser alterado.").to_string());
    };
    if chord.is_reserved() {
        return Err(trf(
            "{chord} fica com o terminal. Escolha outra combinação.",
            &[("chord", &chord)],
        ));
    }
    let current = shortcuts::resolve_overrides(map);
    let effective = |e: &Remappable| {
        current
            .iter()
            .find(|(a, _)| *a == e.action)
            .map(|(_, c)| *c)
            .unwrap_or(e.default)
    };
    if let Some(other) = REMAPPABLE
        .iter()
        .find(|e| e.action != action && effective(e) == chord)
    {
        return Err(trf(
            "{chord} já é usado por {action}.",
            &[("chord", &chord), ("action", &tr(other.label))],
        ));
    }
    if chord == entry.default {
        map.remove(entry.id);
    } else {
        map.insert(entry.id.to_string(), chord.to_string());
    }
    Ok(())
}

/// Restores the default chord of `action`.
pub fn reset(map: &mut BTreeMap<String, String>, action: AppShortcut) {
    if let Some(entry) = entry_for(action) {
        map.remove(entry.id);
    }
}

pub fn view<'a>(
    recording: Option<AppShortcut>,
    notice: Option<&'a str>,
    has_overrides: bool,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let mut rows = column![].spacing(2);
    for entry in REMAPPABLE {
        let chord = shortcuts::effective_chord(entry.action).unwrap_or(entry.default);
        let is_recording = recording == Some(entry.action);
        let changed = chord != entry.default;

        let cap_label = if is_recording {
            tr("Pressione a combinação...").to_string()
        } else {
            chord.to_string()
        };
        let key_cap = container(text(cap_label).size(11).font(tokens.font_medium()).color(
            if is_recording {
                tokens.accent
            } else {
                tokens.text_secondary
            },
        ))
        .padding([3, 8])
        .style(theme::shortcut_badge);

        let mut line = row![
            text(tr(entry.label))
                .size(12.5)
                .font(tokens.font_regular())
                .color(tokens.text_primary),
            horizontal_space(),
            key_cap,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if changed && !is_recording {
            line = line.push(
                button(text(tr("Padrão")).size(11).font(tokens.font_regular()))
                    .padding([3, 8])
                    .style(theme::icon_ghost_button)
                    .on_press(Msg::ResetOne(entry.action)),
            );
        }
        line = line.push(if is_recording {
            button(text(tr("Cancelar")).size(11).font(tokens.font_regular()))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(Msg::CancelRecording)
        } else {
            button(text(tr("Alterar")).size(11).font(tokens.font_regular()))
                .padding([3, 8])
                .style(theme::secondary_button)
                .on_press(Msg::StartRecording(entry.action))
        });

        rows = rows.push(container(line).padding([5, 8]).width(Length::Fill));
    }

    let mut header = row![text(tr("ATALHOS DO ORBIT"))
        .size(10)
        .font(tokens.font_semibold())
        .color(tokens.text_muted)]
    .align_y(Alignment::Center);
    if has_overrides {
        header = header.push(horizontal_space()).push(
            button(
                text(tr("Restaurar todos"))
                    .size(11)
                    .font(tokens.font_regular()),
            )
            .padding([3, 8])
            .style(theme::icon_ghost_button)
            .on_press(Msg::ResetAll),
        );
    }

    let mut col = column![header].spacing(8);
    if let Some(notice) = notice {
        col = col.push(text(notice).size(11).color(tokens.warning));
    }
    col = col.push(rows).push(
        text(tr(
            "Todo atalho usa Ctrl, com ou sem Shift. Ctrl+C, Ctrl+V, Ctrl+1 a Ctrl+9 e as \
             teclas de controle do shell ficam com o terminal.",
        ))
        .size(11)
        .color(tokens.text_muted),
    );

    container(col)
        .padding(12)
        .width(Length::Fill)
        .style(theme::settings_section_card)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rebindable_shortcut_label_has_english_text() {
        for entry in REMAPPABLE {
            assert!(crate::i18n::has_english(entry.label), "{}", entry.label);
        }
    }

    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap()
    }

    #[test]
    fn assign_validates_and_stores_only_changes() {
        let mut map = BTreeMap::new();
        assert!(assign(&mut map, AppShortcut::ToggleGit, chord("Ctrl+Shift+H")).is_ok());
        assert_eq!(map.get("git").map(String::as_str), Some("Ctrl+Shift+H"));

        let err = assign(&mut map, AppShortcut::ToggleNotes, chord("Ctrl+Shift+H")).unwrap_err();
        assert!(err.contains("Painel Git"), "{err}");

        // The old Git chord is free now.
        assert!(assign(&mut map, AppShortcut::ToggleNotes, chord("Ctrl+Shift+G")).is_ok());

        let err = assign(&mut map, AppShortcut::NewTab, chord("Ctrl+C")).unwrap_err();
        assert!(err.contains("terminal"), "{err}");

        // Back to the default removes the entry.
        assert!(assign(&mut map, AppShortcut::ToggleGit, chord("Ctrl+Shift+G")).is_err());
        reset(&mut map, AppShortcut::ToggleNotes);
        assert!(assign(&mut map, AppShortcut::ToggleGit, chord("Ctrl+Shift+G")).is_ok());
        assert!(map.is_empty());
    }

    #[test]
    fn capture_ignores_presses_without_ctrl() {
        let press = |key: Key, modifiers| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers,
                text: None,
            })
        };
        assert!(capture(&press(
            Key::Character("h".into()),
            keyboard::Modifiers::SHIFT
        ))
        .is_none());
        assert!(matches!(
            capture(&press(
                Key::Named(Named::Escape),
                keyboard::Modifiers::empty()
            )),
            Some(Msg::CancelRecording)
        ));
        assert!(matches!(
            capture(&press(
                Key::Character("h".into()),
                keyboard::Modifiers::CTRL | keyboard::Modifiers::SHIFT
            )),
            Some(Msg::Captured(c)) if c == chord("Ctrl+Shift+H")
        ));
    }
}
