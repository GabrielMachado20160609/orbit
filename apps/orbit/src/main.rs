#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about_settings;
mod activity_charts;
mod activity_panel;
mod advisor_settings;
mod agent_flow;
mod agent_inbox;
mod agent_look;
mod agent_map;
mod agent_map_art;
mod agent_options;
mod agent_topic;
mod agent_voice;
mod agents_settings;
mod app;
mod azure_panel;
mod background;
mod bang_command;
mod behind;
mod block_ai;
mod block_filter;
mod block_markdown;
mod browser;
mod cli_ask;
mod close_guard;
mod code_highlight;
mod command_correction;
mod composer;
mod composer_vim;
mod context_area;
mod conversation_search;
mod costs_panel;
#[cfg(windows)]
mod credential_store;
mod deep_link;
mod density;
mod diagnostics;
mod diff_comments;
mod disk_merge;
mod docker_panel;
mod drop_paths;
mod editor;
mod elevation;
mod env_secrets;
mod explorer;
mod external_editor;
mod file_preview;
mod git_blame;
mod git_panel;
mod git_view;
mod global_hotkey;
mod global_search;
mod history_search;
mod i18n;
mod icons;
mod image_viewer;
mod keep_awake;
mod keyboard_focus;
mod library_panel;
mod link_peek;
mod links;
mod live_note;
mod look_art;
mod markdown_paste;
mod mermaid;
mod note_cells;
mod notes_panel;
mod notify;
mod orchestrator_ui;
mod palette;
mod paste_guard;
mod pdf_viewer;
mod process_panel;
mod queue_panel;
mod race_panel;
mod remote;
mod remote_settings;
mod remote_tabs;
mod reveal;
mod servers;
mod servers_settings;
mod settings_ui;
mod shortcut_settings;
mod shortcuts;
mod snippet_runner;
mod startup;
mod tab_switcher;
mod tabs;
mod terminal;
mod text_undo;
mod theme;
mod theme_compare;
mod theme_editor;
mod title_settle;
mod trace_flow;
mod undo_panel;
mod update_check;
mod update_install;
mod webview_slot;
mod window_chrome;
mod worktrees_panel;

use app::OrbitApp;
use iced::{window, Size};

const APP_ICON_RGBA: &[u8] = include_bytes!("../../../assets/icons/orbit-64.rgba");
const APP_ICON_DIM: u32 = 64;

pub(crate) fn load_window_icon() -> Option<window::Icon> {
    window::icon::from_rgba(APP_ICON_RGBA.to_vec(), APP_ICON_DIM, APP_ICON_DIM).ok()
}

/// App id do Wayland / classe do X11: igual ao nome de `orbit.desktop`, para o
/// ambiente achar o ícone (no Wayland o ícone da janela vem do `.desktop`).
pub(crate) fn linux_platform_specific() -> window::settings::PlatformSpecific {
    #[cfg(target_os = "linux")]
    {
        window::settings::PlatformSpecific {
            application_id: "orbit".to_string(),
            ..Default::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Default::default()
    }
}

/// Janela principal. Com `iced::daemon` ela e aberta pelo proprio app em `OrbitApp::new`,
/// o que permite abrir janelas extras (abas destacadas) no mesmo processo.
/// `transparent` cria a janela com canal alfa (opacidade da janela abaixo de 100%).
pub(crate) fn main_window_settings(transparent: bool) -> window::Settings {
    #[cfg(debug_assertions)]
    let initial_size = std::env::var("ORBIT_DEBUG_WINDOW_SIZE")
        .ok()
        .and_then(|raw| {
            let (w, h) = raw.split_once('x')?;
            Some(Size::new(w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
        })
        .unwrap_or_else(|| Size::new(1280.0, 800.0));
    #[cfg(not(debug_assertions))]
    let initial_size = Size::new(1280.0, 800.0);

    window::Settings {
        transparent,
        size: initial_size,
        min_size: Some(window_chrome::MIN_WINDOW_SIZE),
        icon: load_window_icon(),
        exit_on_close_request: false,
        // Minimal layout v2: Orbit draws its own 40px title bar and window controls.
        decorations: false,
        platform_specific: linux_platform_specific(),
        ..Default::default()
    }
}

fn timed_view(app: &OrbitApp, window: window::Id) -> iced::Element<'_, app::Message> {
    terminal::perf::time_view(|| app.view(window))
}

fn main() -> iced::Result {
    // `orbit mcp`: o Claude (ou outro cliente MCP) abre este processo para falar com o Orbit
    // aberto. Não cria janela.
    let args: Vec<String> = std::env::args().collect();
    if let Some(result) = app::run_mcp_from_args(&args) {
        if let Err(err) = result {
            eprintln!("orbit mcp: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // `orbit ask`: lê pipe opcional, mascara segredos e consulta a CLI local sem abrir janela.
    if let Some(result) = cli_ask::run_from_args(&args) {
        if let Err(err) = result {
            eprintln!("orbit ask: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // `orbit orbit://...` (Raycast, Alfred, atalhos): entrega ao Orbit aberto e sai.
    if let Some(link) = deep_link::from_args(args) {
        let config_dir = orbit_core::resolve_config_dir();
        if deep_link::forward_to_running(&config_dir, &link) {
            return Ok(());
        }
        deep_link::set_pending(link);
    }
    // Depois de cada mensagem, o WebView embutido (janela nativa filha) acompanha a tela:
    // aparece so com a aba do navegador visivel e sem nada do Orbit por cima.
    let update = |app: &mut OrbitApp, message| {
        terminal::perf::time_update(message, |message| {
            let behind = app.local_tab_behind_remote(&message);
            let task = app.update(message);
            app.show_local_tab_if_changed(behind);
            // Abas remotas: o que foi digitado/redimensionado vai para o servidor.
            let task = iced::Task::batch([
                task,
                app.flush_remote_tabs(),
                app.sync_window_alpha(),
                app.prune_orphans(),
                app.apply_released_sizes(),
                app.preview_theme_task(),
            ]);
            app.sync_embedded_browser();
            app.track_tab_mru();
            iced::Task::batch([task, app.reveal_active_tab(), app.keep_editor_place()])
        })
    };
    iced::daemon(OrbitApp::title, update, timed_view)
        .theme(OrbitApp::theme)
        .style(OrbitApp::window_style)
        .subscription(OrbitApp::subscription)
        .antialiasing(true)
        .default_font(theme::UI_FONT_REGULAR)
        .font(theme::INTER_REGULAR)
        .font(theme::INTER_MEDIUM)
        .font(theme::INTER_SEMIBOLD)
        .font(theme::INTER_BOLD)
        .font(terminal::JETBRAINS_MONO_REGULAR)
        .font(terminal::JETBRAINS_MONO_BOLD)
        .font(terminal::JETBRAINS_MONO_ITALIC)
        .font(terminal::JETBRAINS_MONO_BOLD_ITALIC)
        .run_with(OrbitApp::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_embedded_window_icon_and_valid_windows_ico() {
        assert_eq!(
            APP_ICON_RGBA.len(),
            (APP_ICON_DIM * APP_ICON_DIM * 4) as usize
        );
        assert!(load_window_icon().is_some());

        let ico: &[u8] = include_bytes!("../../../assets/icons/orbit.ico");
        assert!(ico.len() > 22);
        // ICO header: reserved=0, type=1 (icon), count>=1
        assert_eq!(&ico[0..4], &[0x00, 0x00, 0x01, 0x00]);
        let count = u16::from_le_bytes([ico[4], ico[5]]);
        assert!(count >= 4, "expected multi-resolution ICO, got {count}");
    }
}
