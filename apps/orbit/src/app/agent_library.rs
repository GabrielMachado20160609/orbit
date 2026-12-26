//! Tela "Skills e agentes" ([`crate::library_panel`]) ligada ao projeto e ao editor.

use crate::library_panel::{Msg, Outcome};

use super::*;
use iced::widget::{column, row};
use orbit_core::agent_library::Homes;

impl OrbitApp {
    pub(super) fn open_library(&mut self) -> Task<Message> {
        self.palette.close();
        self.git.close();
        if self.settings_open {
            self.close_settings();
        }
        let claude_dir = self.workspace_claude_dir(self.active_workspace());
        let Some(homes) = Homes::from_env().map(|h| h.with_claude_dir(claude_dir)) else {
            self.block_notice = Some(tr("Não encontrei a pasta do usuário.").to_string());
            return Task::none();
        };
        let task = self.library.open(self.library_folder(), homes);
        self.sync_terminal_focus();
        task.map(Message::Library)
    }

    /// A pasta do projeto. Numa aba que está em outra worktree valem os arquivos de lá, que são os
    /// que o agente dela lê.
    fn library_folder(&self) -> Option<PathBuf> {
        let workspace = self.active_workspace_root()?;
        let repo = |dir: &Path| {
            dir.ancestors()
                .find(|dir| dir.join(".git").exists())
                .map(Path::to_path_buf)
        };
        let session = self
            .active_session_id()
            .and_then(|sid| self.session_ref(sid))
            .and_then(|session| repo(&session.cwd));
        match session {
            Some(tree) if repo(&workspace).is_some_and(|main| main != tree) => Some(tree),
            _ => Some(workspace),
        }
    }

    pub(super) fn handle_library(&mut self, msg: Msg) -> Task<Message> {
        let (outcome, task) = self.library.update(msg);
        let task = task.map(Message::Library);
        match outcome {
            Outcome::None => {}
            Outcome::Closed => self.sync_terminal_focus(),
            Outcome::Open(path) => {
                self.library.close();
                let open = self.open_file_in_active_workspace(path, None, None);
                return Task::batch([task, open]);
            }
            Outcome::Delete(root) => {
                let unsaved = (!self.library.deletes_only_a_link())
                    .then(|| self.unsaved_in(&root))
                    .flatten();
                if let Some(name) = unsaved {
                    self.library.refuse(trf(
                        "{name} está aberto com alterações não salvas. Salve ou feche a aba antes de apagar.",
                        &[("name", &name)],
                    ));
                    return task;
                }
                return Task::batch([task, self.library.delete().map(Message::Library)]);
            }
        }
        task
    }

    /// Nome de um arquivo aberto no editor, dentro de `root`, com alterações não salvas.
    fn unsaved_in(&self, root: &Path) -> Option<String> {
        let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        self.editors
            .values()
            .find(|doc| doc.is_dirty() && doc.path.starts_with(&root))
            .map(|doc| doc.file_name())
    }

    /// Arquivos abertos no editor com alterações não salvas.
    pub(super) fn unsaved_files(&self) -> Vec<PathBuf> {
        let open = self.editors.values().filter(|doc| doc.is_dirty());
        open.map(|doc| doc.path.clone()).collect()
    }

    /// Cartão em Configurações > Agentes.
    pub(super) fn view_library_settings(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        container(
            row![
                column![
                    ui_text(tr("Skills, agentes e instruções"), tokens)
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                    ui_text(
                        tr("Veja, crie, edite e apague o que cada agente lê do projeto e da sua pasta de usuário."),
                        tokens
                    )
                    .size(12)
                    .color(tokens.text_muted),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(ui_text(tr("Abrir"), tokens).size(12))
                    .padding([6, 12])
                    .style(theme::secondary_button)
                    .on_press(Message::LibraryOpen),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(12)
        .style(theme::settings_section_card)
        .into()
    }
}

/// O que o celular pediu da tela "Skills e agentes" do projeto em `cwd`. Lê e grava arquivos.
pub(super) fn for_phone(
    message: RemoteMessage,
    cwd: &Path,
    unsaved: &[PathBuf],
    claude_dir: Option<PathBuf>,
) -> Vec<RemoteMessage> {
    use orbit_core::remote_library::{answer, no_home, Access};

    let Some(homes) = Homes::from_env().map(|h| h.with_claude_dir(claude_dir)) else {
        return vec![no_home()];
    };
    answer(
        message,
        &Access {
            cwd,
            homes: &homes,
            unsaved,
            trash: &crate::explorer::trash_entry,
        },
    )
}
