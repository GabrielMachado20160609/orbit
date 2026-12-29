//! Project settings committed in `.orbit/project.toml` and the vault links of a project.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Task};
use orbit_core::project_config::{self, MergedLink, ProjectEdit};
use orbit_core::vault_exposure;
use orbit_core::vault_links::{
    LinkOrigin, LinkStatus, Resolution, VaultLink, VaultName, VaultRelPath, VaultTarget,
};
use orbit_core::{AzureDevOpsConfig, VaultApproval, VaultScope, Workspace};

use super::{Message, OrbitApp, WorkspaceLinks};
use crate::git_panel::run_blocking;
use crate::i18n::from_english;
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

    /// Badge or link buttons of one row of the notes tree.
    pub(super) fn view_vault_row_link(
        &self,
        path: &Path,
        is_dir: bool,
        in_git: bool,
    ) -> Option<Element<'_, Message>> {
        let link = link_at(&self.config.vaults, path, is_dir)?;
        let tokens = self.active_tokens;
        let badge = |label: &'static str| text(label).size(10).color(tokens.text_muted);
        let small = |label: &'static str, action: VaultLinkAction| {
            button(text(label).size(10))
                .padding([0, 4])
                .style(theme::choice_button(false))
                .on_press(Message::VaultLink(action))
        };
        let states = &self.vault_state.states;
        if let Some(state) = states.iter().find(|s| s.link == link) {
            let label = match state.status {
                LinkStatus::Pending => return Some(badge(from_english("Pending")).into()),
                LinkStatus::NotFound => from_english("Not found"),
                LinkStatus::Ambiguous => from_english("Ambiguous"),
                LinkStatus::Included => from_english("Included"),
                LinkStatus::Linked if state.origin == LinkOrigin::Repository => {
                    from_english("Linked (repository)")
                }
                LinkStatus::Linked => from_english("Linked"),
            };
            return Some(
                row![
                    badge(label),
                    small(from_english("Unlink"), VaultLinkAction::Unlink(link)),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
            );
        }
        if states
            .iter()
            .any(|s| s.status == LinkStatus::Linked && s.link.covers(&link))
        {
            return Some(badge(from_english("Included")).into());
        }
        let link_to = |in_repository| VaultLinkAction::Link {
            path: path.to_path_buf(),
            in_repository,
        };
        let mut actions = row![small(from_english("Link here"), link_to(false))].spacing(4);
        if in_git {
            actions = actions.push(small(from_english("Link in repo"), link_to(true)));
        }
        Some(actions.into())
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
