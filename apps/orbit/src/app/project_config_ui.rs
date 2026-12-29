//! Project settings committed in `.orbit/project.toml` and the vault links of a project.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use iced::widget::text::Wrapping;
use iced::widget::{button, column, container, row, text, tooltip};
use iced::{Alignment, Element, Length, Task};
use orbit_core::project_config::{self, MergedLink, ProjectEdit};
use orbit_core::vault_exposure;
use orbit_core::vault_links::{
    LinkOrigin, LinkState, LinkStatus, Resolution, VaultLink, VaultName, VaultRelPath, VaultTarget,
};
use orbit_core::{AzureDevOpsConfig, VaultApproval, VaultScope, Workspace};

use super::{Message, OrbitApp, WorkspaceLinks};
use crate::git_panel::run_blocking;
use crate::i18n::from_english;
use crate::icons::{self, Icon};
use crate::theme;

/// Change of one vault link asked from the notes tree or the approval banner.
#[derive(Debug, Clone)]
pub enum VaultLinkAction {
    /// Link the vault, folder or note at this path, in the repository or only here.
    Link {
        path: PathBuf,
        in_repository: bool,
    },
    Unlink(VaultLink),
    /// Approve every vault link the repository is waiting for.
    ApproveRepository,
    /// Pick which configured vault a shared vault folder name refers to on this computer.
    ChooseVault {
        name: String,
        vault: PathBuf,
    },
}

impl OrbitApp {
    /// Vault links of `ws` from what is already in memory. Until the project file has been read
    /// in the background, only the links kept on this computer are known.
    pub(super) fn vault_resolution(&self, ws: &Workspace) -> Resolution {
        let file = self.project_files.get(&ws.id);
        ws.resolve_vaults(
            &self.config.vaults,
            file.map_or(&[][..], |f| &f.config.vault_links),
            file.map(|f| f.root.as_path()),
        )
    }

    pub(super) fn vault_scope(&self, ws: Option<&Workspace>) -> VaultScope {
        ws.map(|ws| VaultScope {
            access: self.vault_resolution(ws).access,
            config_dir: self.storage.config_dir().to_path_buf(),
            workspace_id: ws.id,
        })
        .unwrap_or_default()
    }

    /// Links of the repository first, then the ones kept on this computer.
    pub(super) fn effective_links(&self, ws: &Workspace) -> Vec<MergedLink> {
        let repository = self
            .project_files
            .get(&ws.id)
            .map_or(&[][..], |f| &f.config.links);
        project_config::merge_links(repository, &ws.project_links)
    }

    /// The repository settings win when they are complete.
    pub(super) fn effective_azure(&self, ws: &Workspace) -> AzureDevOpsConfig {
        self.project_files
            .get(&ws.id)
            .map(|f| f.config.azure_devops.clone())
            .filter(AzureDevOpsConfig::is_configured)
            .unwrap_or_else(|| ws.azure_devops.clone())
    }

    /// Apply `change` to the project file of the active project. `false` when this project does
    /// not keep its settings in a file, so the caller saves them on this computer.
    pub(super) fn edit_project_file(&mut self, change: ProjectEdit) -> bool {
        let Some((id, cwd)) = self.active_workspace().map(|w| (w.id, w.cwd.clone())) else {
            return false;
        };
        let file = project_config::load(&cwd);
        if !file.accepts_edits() {
            if let Some(error) = &file.error {
                self.block_notice = Some(error.to_string());
            }
            return false;
        }
        match project_config::edit(&file.root, &change) {
            Ok(()) => {
                let loaded = project_config::load(&cwd);
                self.project_file_mtimes
                    .insert(id, project_config::file_mtime(&cwd));
                self.project_files.insert(id, loaded);
                // Also discards a read started before this edit.
                self.queue_workspace_links_load(id);
                true
            }
            Err(error) => {
                self.block_notice = Some(error);
                false
            }
        }
    }

    /// Recompute what the notes panel shows after a link or project change.
    pub(super) fn refresh_vault_state(&mut self) {
        let resolution = self
            .active_workspace()
            .map(|ws| self.vault_resolution(ws))
            .unwrap_or_default();
        // Before the project file is read, its approved links are unknown and must keep their copies.
        if let Some(ws) = self
            .active_workspace()
            .filter(|ws| self.project_files.contains_key(&ws.id))
        {
            vault_exposure::prune_workspace(self.storage.config_dir(), ws.id, &resolution.access);
        }
        self.vault_state = resolution;
    }

    /// Reload `.orbit/project.toml` off the UI thread if its mtime changed on disk.
    pub(super) fn schedule_project_file_reload_if_changed(&self) -> Task<Message> {
        let Some((workspace_id, cwd)) = self.active_workspace().map(|w| (w.id, w.cwd.clone()))
        else {
            return Task::none();
        };
        let known = self.project_file_mtimes.get(&workspace_id).copied();
        let seq = self.vault_jobs.links_seq(workspace_id);
        Task::perform(
            run_blocking(move || {
                let current = project_config::file_mtime(&cwd);
                if known == Some(current) {
                    return None;
                }
                Some((current, WorkspaceLinks::detect(&cwd)))
            }),
            move |res| match res.flatten() {
                Some((_, links)) => Message::WorkspaceLinksReady {
                    workspace_id,
                    seq,
                    links,
                },
                None => Message::Noop,
            },
        )
    }

    /// Whether `vault` itself or any folder/file inside it is currently linked to the project.
    pub(super) fn has_any_link_in_vault(&self, vault: &Path) -> bool {
        let canon = dunce::canonicalize(vault).unwrap_or_else(|_| vault.to_path_buf());
        let access = &self.vault_state.access;
        access
            .dirs()
            .chain(&access.files)
            .any(|p| p.starts_with(&canon) || orbit_core::vault_paths_equal(p, &canon))
    }

    pub(super) fn apply_vault_link_action(&mut self, action: VaultLinkAction) {
        let Some(ws) = self.active_workspace() else {
            self.notes.error =
                Some(from_english("Open a project to link vault content.").to_string());
            return;
        };
        let Some(file) = self.project_files.get(&ws.id).cloned() else {
            self.notes.error =
                Some(from_english("Project settings are still loading. Try again.").to_string());
            return;
        };
        match action {
            VaultLinkAction::Link {
                path,
                in_repository,
            } => {
                let Some(link) = link_for(&self.config.vaults, &path) else {
                    self.notes.error =
                        Some(from_english("This item cannot be linked.").to_string());
                    return;
                };
                if in_repository {
                    if self.edit_project_file(ProjectEdit::AddVaultLink(link.clone())) {
                        // Whoever links it here has already chosen to expose it.
                        let approval = VaultApproval::new(&file.root, link);
                        if let Some(ws) = self.active_workspace_mut() {
                            if !ws.approved_vault_links.contains(&approval) {
                                ws.approved_vault_links.push(approval);
                            }
                        }
                    }
                } else if let Some(ws) = self.active_workspace_mut() {
                    if !ws.local_vault_links.contains(&link) {
                        ws.local_vault_links.push(link);
                    }
                }
            }
            VaultLinkAction::Unlink(link) => {
                if file.config.vault_links.contains(&link) {
                    self.edit_project_file(ProjectEdit::RemoveVaultLink(link.clone()));
                }
                let whole: Vec<PathBuf> = self
                    .config
                    .vaults
                    .iter()
                    .filter(|v| {
                        link.target == VaultTarget::Vault
                            && VaultName::of(v).as_ref() == Some(&link.vault)
                    })
                    .cloned()
                    .collect();
                if let Some(ws) = self.active_workspace_mut() {
                    ws.local_vault_links.retain(|l| *l != link);
                    let approval = VaultApproval::new(&file.root, link);
                    ws.approved_vault_links.retain(|a| *a != approval);
                    for vault in whole {
                        ws.unlink_vault(&vault);
                    }
                }
            }
            VaultLinkAction::ApproveRepository => {
                if let Some(ws) = self.active_workspace_mut() {
                    for link in &file.config.vault_links {
                        let approval = VaultApproval::new(&file.root, link.clone());
                        if !ws.approved_vault_links.contains(&approval) {
                            ws.approved_vault_links.push(approval);
                        }
                    }
                }
            }
            VaultLinkAction::ChooseVault { name, vault } => {
                if let Some(ws) = self.active_workspace_mut() {
                    ws.vault_choices.insert(name, vault);
                }
            }
        }
        self.refresh_vault_state();
        self.persist_state();
        if !self.terminals.is_empty() {
            self.block_notice = Some(
                from_english("Vault links saved. Restart running agent sessions to apply them.")
                    .to_string(),
            );
        }
    }

    /// Banner asking to approve pending repository vault links or resolve ambiguous vault names.
    pub(super) fn view_vault_approval(&self) -> Option<Element<'_, Message>> {
        let pending: Vec<String> = self
            .vault_state
            .states
            .iter()
            .filter(|s| s.status == LinkStatus::Pending)
            .map(|s| format!("{} ({})", s.link, scope_label(&s.link)))
            .collect();
        let ambiguous_names: BTreeSet<String> = self
            .vault_state
            .states
            .iter()
            .filter(|s| s.status == LinkStatus::Ambiguous)
            .map(|s| s.link.vault.as_str().to_string())
            .collect();
        if pending.is_empty() && ambiguous_names.is_empty() {
            return None;
        }
        let tokens = self.active_tokens;
        let mut list = column![].spacing(4);
        if !pending.is_empty() {
            list = list.push(
                text(from_english(
                    "This repository asks to share these notes with AI tools:",
                ))
                .size(11)
                .color(tokens.text_primary),
            );
            for item in pending {
                list = list.push(text(item).size(11).color(tokens.text_muted));
            }
            list = list.push(
                button(text(from_english("Approve on this computer")).size(11))
                    .padding([3, 7])
                    .style(theme::choice_button(false))
                    .on_press(Message::VaultLink(VaultLinkAction::ApproveRepository)),
            );
        }
        for name in ambiguous_names {
            let candidates: Vec<&PathBuf> = self
                .config
                .vaults
                .iter()
                .filter(|v| VaultName::of(v).is_some_and(|n| n.as_str() == name))
                .collect();
            if candidates.len() < 2 {
                continue;
            }
            list = list.push(
                text(format!(
                    "{} \"{name}\":",
                    from_english("Choose which vault to use for")
                ))
                .size(11)
                .color(tokens.text_primary),
            );
            for vault in candidates {
                list = list.push(
                    button(text(vault.display().to_string()).size(10))
                        .padding([2, 6])
                        .style(theme::choice_button(false))
                        .on_press(Message::VaultLink(VaultLinkAction::ChooseVault {
                            name: name.clone(),
                            vault: vault.clone(),
                        })),
                );
            }
        }
        Some(
            container(list)
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::tooltip_box)
                .into(),
        )
    }

    /// Link state and actions of the vault in use, with their names written out.
    pub(super) fn view_vault_link(
        &self,
        vault: &Path,
        in_git: bool,
    ) -> Option<Element<'_, Message>> {
        let link = link_at(&self.config.vaults, vault, true)?;
        let tokens = self.active_tokens;
        let state = RowLink::of(&self.vault_state.states, &link);
        let mut line = row![].spacing(6).align_y(Alignment::Center);
        if let Some(label) = state.label() {
            line = line.push(text(label).size(10).color(tokens.text_muted));
        }
        for action in state.actions(link, vault, in_git) {
            line = line.push(
                button(text(action.label).size(10).wrapping(Wrapping::None))
                    .padding([2, 6])
                    .style(theme::choice_button(false))
                    .on_press(Message::VaultLink(action.run)),
            );
        }
        // Not everything fits side by side in the narrowest sidebar.
        Some(line.wrap().into())
    }

    /// Link state of one row of the notes tree, as an icon, and its actions while the pointer is
    /// over the row. The names stay readable because nothing else is written here.
    pub(super) fn view_vault_row_link(
        &self,
        path: &Path,
        is_dir: bool,
        in_git: bool,
        hovered: bool,
    ) -> Option<Element<'_, Message>> {
        let link = link_at(&self.config.vaults, path, is_dir)?;
        let tokens = self.active_tokens;
        let state = RowLink::of(&self.vault_state.states, &link);
        if state == RowLink::None && !hovered {
            return None;
        }
        let tip = |label: &'static str| {
            container(text(label).size(11))
                .padding([4, 8])
                .style(theme::tooltip_box)
        };
        let mut line = row![].align_y(Alignment::Center);
        if let Some(label) = state.label() {
            let (icon, color) = match state {
                RowLink::Linked { .. } => (Icon::Link, tokens.accent),
                RowLink::Pending | RowLink::NotFound | RowLink::Ambiguous => {
                    (Icon::Alert, tokens.warning)
                }
                RowLink::Included { .. } | RowLink::None => (Icon::Link, tokens.text_muted),
            };
            line = line.push(
                tooltip(
                    container(icons::icon(icon, 11.0, color)).padding([4, 5]),
                    tip(label),
                    tooltip::Position::Bottom,
                )
                .gap(4),
            );
        }
        if hovered {
            for action in state.actions(link, path, in_git) {
                line = line.push(
                    tooltip(
                        button(icons::icon(action.icon, 12.0, tokens.text_secondary))
                            .padding([4, 5])
                            .style(theme::icon_ghost_button)
                            .on_press(Message::VaultLink(action.run)),
                        tip(action.label),
                        tooltip::Position::Bottom,
                    )
                    .gap(4),
                );
            }
        }
        Some(line.into())
    }
}

/// How one item of the notes tree is linked to the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowLink {
    None,
    Pending,
    NotFound,
    Ambiguous,
    /// Covered by a wider link. `own` when this item also has a link of its own.
    Included {
        own: bool,
    },
    Linked {
        repository: bool,
    },
}

struct RowAction {
    icon: Icon,
    label: &'static str,
    run: VaultLinkAction,
}

impl RowLink {
    fn of(states: &[LinkState], link: &VaultLink) -> Self {
        if let Some(state) = states.iter().find(|s| s.link == *link) {
            return match state.status {
                LinkStatus::Pending => Self::Pending,
                LinkStatus::NotFound => Self::NotFound,
                LinkStatus::Ambiguous => Self::Ambiguous,
                LinkStatus::Included => Self::Included { own: true },
                LinkStatus::Linked => Self::Linked {
                    repository: state.origin == LinkOrigin::Repository,
                },
            };
        }
        let covered = |s: &LinkState| s.status == LinkStatus::Linked && s.link.covers(link);
        if states.iter().any(covered) {
            Self::Included { own: false }
        } else {
            Self::None
        }
    }

    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Pending => from_english("Pending"),
            Self::NotFound => from_english("Not found"),
            Self::Ambiguous => from_english("Ambiguous"),
            Self::Included { .. } => from_english("Included"),
            Self::Linked { repository: true } => from_english("Linked (repository)"),
            Self::Linked { repository: false } => from_english("Linked"),
        })
    }

    fn actions(self, link: VaultLink, path: &Path, in_git: bool) -> Vec<RowAction> {
        match self {
            // The banner at the top approves these.
            Self::Pending | Self::Included { own: false } => Vec::new(),
            Self::NotFound
            | Self::Ambiguous
            | Self::Included { own: true }
            | Self::Linked { .. } => vec![RowAction {
                icon: Icon::Close,
                label: from_english("Unlink"),
                run: VaultLinkAction::Unlink(link),
            }],
            Self::None => {
                let action = |icon, label, in_repository| RowAction {
                    icon,
                    label,
                    run: VaultLinkAction::Link {
                        path: path.to_path_buf(),
                        in_repository,
                    },
                };
                let mut out = vec![action(Icon::Link, from_english("Link here"), false)];
                if in_git {
                    out.push(action(Icon::GitBranch, from_english("Link in repo"), true));
                }
                out
            }
        }
    }
}

fn scope_label(link: &VaultLink) -> &'static str {
    match link.target {
        VaultTarget::Vault => from_english("Vault"),
        VaultTarget::Folder(_) => from_english("Folder"),
        VaultTarget::File(_) => from_english("File"),
    }
}

/// The link naming `path` inside one of the configured vaults. Touches no file.
fn link_at(vaults: &[PathBuf], path: &Path, is_dir: bool) -> Option<VaultLink> {
    let root = vaults
        .iter()
        .filter(|v| path.starts_with(v))
        .max_by_key(|v| v.as_os_str().len())?;
    let target = if path == root.as_path() {
        VaultTarget::Vault
    } else {
        let relative = VaultRelPath::within(root, path).ok()?;
        if is_dir {
            VaultTarget::Folder(relative)
        } else {
            VaultTarget::File(relative)
        }
    };
    Some(VaultLink {
        vault: VaultName::of(root)?,
        target,
    })
}

fn link_for(vaults: &[PathBuf], path: &Path) -> Option<VaultLink> {
    link_at(vaults, path, path.is_dir())
}

/// Text of the linked items, for the Flow panel.
pub(super) fn linked_names(resolution: &Resolution) -> Vec<String> {
    resolution
        .states
        .iter()
        .filter(|s| s.status == LinkStatus::Linked)
        .map(|s| s.link.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(target: VaultTarget) -> VaultLink {
        VaultLink {
            vault: VaultName::of(Path::new("/home/ana/Notes")).unwrap(),
            target,
        }
    }

    fn folder(name: &str) -> VaultLink {
        let root = Path::new("/home/ana/Notes");
        link(VaultTarget::Folder(
            VaultRelPath::within(root, &root.join(name)).unwrap(),
        ))
    }

    fn labels(state: RowLink, in_git: bool) -> Vec<&'static str> {
        state
            .actions(folder("Ideas"), Path::new("/home/ana/Notes/Ideas"), in_git)
            .iter()
            .map(|a| a.label)
            .collect()
    }

    #[test]
    fn a_free_row_offers_to_link_and_a_linked_one_to_unlink() {
        let here = from_english("Link here");
        let repo = from_english("Link in repo");
        assert_eq!(labels(RowLink::None, false), [here]);
        assert_eq!(labels(RowLink::None, true), [here, repo]);
        let unlink = from_english("Unlink");
        for state in [
            RowLink::Linked { repository: true },
            RowLink::Linked { repository: false },
            RowLink::Included { own: true },
            RowLink::NotFound,
            RowLink::Ambiguous,
        ] {
            assert_eq!(labels(state, true), [unlink], "{state:?}");
            assert!(state.label().is_some());
        }
        assert!(labels(RowLink::Pending, true).is_empty());
        assert!(labels(RowLink::Included { own: false }, true).is_empty());
    }

    #[test]
    fn a_row_inside_a_linked_folder_is_included() {
        let states = [LinkState {
            link: link(VaultTarget::Vault),
            origin: LinkOrigin::Repository,
            status: LinkStatus::Linked,
        }];
        assert_eq!(
            RowLink::of(&states, &link(VaultTarget::Vault)),
            RowLink::Linked { repository: true }
        );
        assert_eq!(
            RowLink::of(&states, &folder("Ideas")),
            RowLink::Included { own: false }
        );
        assert_eq!(RowLink::of(&[], &folder("Ideas")), RowLink::None);
    }
}
