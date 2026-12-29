use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::Local;

use crate::i18n::{tr, trf};
use crate::live_note::buffer::Motion;
use crate::live_note::file::{NoteFile, Outcome};
use crate::live_note::{find_heading, Action};
use orbit_core::{
    apply_tag_rename, clean_tag_name, create_note_in_vault, ensure_daily_note, ensure_project_note,
    notes_with_tag, split_wikilink_target_and_heading, Backlink, NoteMeta, VaultIndex,
    VaultTreeRow,
};

/// Inline form that renames a tag across the notes in scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagRenameForm {
    pub from: String,
    pub to: String,
}

/// What the rename form can do right now: rename `count` notes, or why it can't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagRenamePreview {
    Ready {
        from: String,
        to: String,
        count: usize,
    },
    Blocked(String),
}

/// State for Orbit's Obsidian vault notes panel.
pub struct NotesPanel {
    open: bool,
    index: VaultIndex,
    pub search_query: String,
    pub selected_tag: Option<String>,
    /// Vault filter of the sidebar (index into the configured vaults); `None` = all.
    pub selected_vault: Option<usize>,
    expanded_folders: HashSet<PathBuf>,
    note: Option<NoteFile>,
    /// The note editor has the keyboard.
    writing: bool,
    /// Notes opened so far, and actions of the person in them (see [`crate::live_note`]).
    opened: u64,
    moves: u64,
    /// A note was saved, so links, tags and titles have to be read again.
    index_stale: bool,
    /// Background scan in progress, by the number of the index it started from.
    scanning: Option<u64>,
    index_number: u64,
    /// The app stayed open once because the note could not be saved.
    exit_warned: bool,
    pub creating_note: bool,
    pub new_note_input: String,
    pub tag_rename: Option<TagRenameForm>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl NotesPanel {
    #[cfg(test)]
    pub fn new(vaults: &[PathBuf], open: bool) -> Self {
        let mut panel = Self::unscanned(open);
        panel.rescan(vaults);
        panel
    }

    /// Panel without reading the vaults: the index arrives through `set_initial_index`, or through
    /// `rescan` if the user opens the notes before that.
    pub fn unscanned(open: bool) -> Self {
        Self {
            open,
            index: VaultIndex::default(),
            search_query: String::new(),
            selected_tag: None,
            selected_vault: None,
            expanded_folders: HashSet::new(),
            note: None,
            writing: false,
            opened: 0,
            moves: 0,
            index_stale: false,
            scanning: None,
            index_number: 0,
            exit_warned: false,
            creating_note: false,
            new_note_input: String::new(),
            tag_rename: None,
            notice: None,
            error: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub fn index(&self) -> &VaultIndex {
        &self.index
    }

    pub fn active_note_path(&self) -> Option<&Path> {
        self.note.as_ref().map(NoteFile::path)
    }

    pub fn active_note_meta(&self) -> Option<&NoteMeta> {
        let path = self.active_note_path()?;
        self.index.note_by_path(path)
    }

    pub fn note(&self) -> Option<&NoteFile> {
        self.note.as_ref()
    }

    /// For the editor: which opening of a note is on screen, and how many actions so far.
    pub fn place(&self) -> (u64, u64) {
        (self.opened, self.moves)
    }

    pub fn is_writing(&self) -> bool {
        self.writing && self.note.is_some()
    }

    pub fn set_writing(&mut self, writing: bool) {
        self.writing = writing;
    }

    pub fn active_backlinks(&self) -> &[Backlink] {
        match self.active_note_path() {
            Some(path) => self.index.backlinks_for(path),
            None => &[],
        }
    }

    pub fn filtered_notes(&self) -> Vec<&NoteMeta> {
        self.index.search_in_vault(
            &self.search_query,
            self.selected_tag.as_deref(),
            self.selected_vault,
        )
    }

    /// Tags (with counts) of the vault currently selected in the sidebar.
    pub fn visible_tags(&self) -> Vec<(String, usize)> {
        self.index.tags_for_vault(self.selected_vault)
    }

    /// Visible rows of the folder tree for the current vault filter and expanded folders.
    pub fn tree_rows(&self) -> Vec<VaultTreeRow> {
        self.index
            .tree_rows(self.selected_vault, &self.expanded_folders)
    }

    #[cfg(test)]
    pub fn is_folder_expanded(&self, path: &Path) -> bool {
        self.expanded_folders
            .iter()
            .any(|p| orbit_core::vault_paths_equal(p, path))
    }

    /// Expand a collapsed folder (or vault root), collapse an expanded one.
    pub fn toggle_folder(&mut self, path: PathBuf) {
        let before = self.expanded_folders.len();
        self.expanded_folders
            .retain(|p| !orbit_core::vault_paths_equal(p, &path));
        if self.expanded_folders.len() == before {
            self.expanded_folders.insert(path);
        }
    }

    /// Expand every folder between the vault root and `note_path` so the note is visible.
    pub fn expand_ancestors_for_note(&mut self, note_path: &Path) {
        let Some(meta) = self.index.note_by_path(note_path) else {
            return;
        };
        let root = meta.vault_root.clone();
        let mut current = meta.path.parent().map(Path::to_path_buf);
        while let Some(dir) = current {
            self.expanded_folders.insert(dir.clone());
            if orbit_core::vault_paths_equal(&dir, &root) {
                break;
            }
            current = dir.parent().map(Path::to_path_buf);
        }
        self.expanded_folders.insert(root);
    }

    /// Filter the sidebar to one vault (`None` = all); also expands that vault.
    pub fn select_vault(&mut self, vault: Option<usize>) {
        self.selected_vault = vault.filter(|&i| i < self.index.vaults().len());
        if let Some(root) = self
            .selected_vault
            .and_then(|i| self.index.vaults().get(i))
            .cloned()
        {
            self.expanded_folders.insert(root);
        }
        // A tag from another vault would leave an empty list.
        if let Some(tag) = self.selected_tag.clone() {
            if !self.visible_tags().iter().any(|(t, _)| *t == tag) {
                self.selected_tag = None;
            }
        }
    }

    /// Vault where new notes go: the sidebar filter, then the first vault mapped to the
    /// project, then the primary vault.
    pub fn target_vault(&self, vaults: &[PathBuf], linked: &[PathBuf]) -> Option<PathBuf> {
        self.selected_vault
            .and_then(|i| vaults.get(i))
            .or_else(|| {
                linked
                    .iter()
                    .find_map(|l| vaults.iter().find(|v| orbit_core::vault_paths_equal(v, l)))
            })
            .or_else(|| vaults.first())
            .cloned()
    }

    /// Index read in the background at startup; ignored if a newer scan already arrived.
    pub fn set_initial_index(&mut self, index: VaultIndex) {
        if self.index.vaults().is_empty() {
            self.replace_index(index);
        }
    }

    pub fn rescan(&mut self, vaults: &[PathBuf]) {
        self.replace_index(VaultIndex::scan(vaults));
    }

    fn replace_index(&mut self, index: VaultIndex) {
        let known: Vec<PathBuf> = self.index.vaults().to_vec();
        self.index = index;
        self.index_number += 1;
        self.index_stale = false;
        // New vaults start expanded; folders the user collapsed stay collapsed.
        for root in self.index.vaults() {
            if !known.iter().any(|k| orbit_core::vault_paths_equal(k, root)) {
                self.expanded_folders.insert(root.clone());
            }
        }
        if self
            .selected_vault
            .is_some_and(|i| i >= self.index.vaults().len())
        {
            self.selected_vault = None;
        }
        if let Some(ref tag) = self.selected_tag {
            if !self.index.tags().iter().any(|(t, _)| t == tag) {
                self.selected_tag = None;
            }
        }
        // A note deleted elsewhere closes, unless it has text that only exists here.
        if self
            .note
            .as_ref()
            .is_some_and(|note| note.is_safe() && !note.path().is_file())
        {
            self.note = None;
        }
    }

    /// Number for a background scan, when a saved note asks for one. The vaults are read again
    /// only once the person pauses.
    pub fn start_scan(&mut self) -> Option<u64> {
        let quiet = self.note.as_ref().is_none_or(|note| !note.is_dirty());
        if !self.index_stale || !quiet || self.scanning.is_some() {
            return None;
        }
        self.index_stale = false;
        self.scanning = Some(self.index_number);
        self.scanning
    }

    /// Result of a background scan. One started before another change of the index is dropped.
    pub fn finish_scan(&mut self, number: u64, index: Option<VaultIndex>) {
        self.scanning = None;
        let saved_since = self.index_stale;
        match index {
            Some(index) if number == self.index_number => self.replace_index(index),
            _ => {}
        }
        self.index_stale = saved_since;
    }

    /// Save the open note before leaving it. An error keeps it open, since its text is only here.
    pub fn leave_note(&mut self) -> Result<(), String> {
        let Some(note) = self.note.as_mut() else {
            return Ok(());
        };
        let outcome = note.save();
        let safe = note.is_safe();
        let error = note.error().map(str::to_string);
        self.after(outcome);
        if safe {
            return Ok(());
        }
        Err(error.unwrap_or_else(|| {
            tr("Escolha com qual versão da nota aberta continuar antes de sair dela").to_string()
        }))
    }

    pub fn close_note(&mut self) -> Result<(), String> {
        self.leave_note()?;
        self.note = None;
        self.error = None;
        Ok(())
    }

    pub fn open_note(&mut self, path: PathBuf, heading: Option<String>) -> Result<(), String> {
        let canonical = dunce::canonicalize(&path).unwrap_or(path);
        if self.active_note_path() != Some(canonical.as_path()) {
            self.leave_note()?;
            self.note = Some(NoteFile::open(canonical.clone())?);
            self.opened += 1;
            self.writing = false;
        }
        self.expand_ancestors_for_note(&canonical);
        self.error = None;
        if let Some(heading) = heading {
            self.go_to_heading(&heading);
        }
        Ok(())
    }

    /// Put the cursor in the heading, which the editor then shows at the top.
    fn go_to_heading(&mut self, heading: &str) {
        let Some(note) = self.note.as_mut() else {
            return;
        };
        if let Some(at) = find_heading(note.buffer.text(), heading) {
            note.buffer.move_to(at, false);
            self.opened += 1;
            self.writing = false;
        }
    }

    /// Write at the end of the note.
    fn write_at_end(&mut self) {
        if let Some(note) = self.note.as_mut() {
            note.buffer.step(Motion::End, false);
        }
        self.writing = true;
    }

    /// An action of the person in the editor.
    pub fn act(&mut self, action: &Action) {
        let Some(note) = self.note.as_mut() else {
            return;
        };
        if action.apply(&mut note.buffer) {
            self.moves += 1;
            if note.edited(Instant::now()) {
                self.notice = None;
                self.error = None;
            }
        }
    }

    /// Save when it is time, and show what changed in the file.
    pub fn tick(&mut self) {
        if let Some(note) = self.note.as_mut() {
            let outcome = note.tick(Instant::now());
            self.after(outcome);
        }
    }

    pub fn save(&mut self) {
        if let Some(note) = self.note.as_mut() {
            let outcome = note.save();
            self.after(outcome);
        }
    }

    pub fn use_disk(&mut self) {
        if let Some(note) = self.note.as_mut() {
            note.use_disk();
            self.index_stale = true;
            self.error = None;
        }
    }

    pub fn keep_mine(&mut self) {
        if let Some(note) = self.note.as_mut() {
            let outcome = note.keep_mine();
            self.error = None;
            self.after(outcome);
        }
    }

    pub fn discard(&mut self) {
        if let Some(note) = self.note.as_mut() {
            note.discard();
            self.error = None;
        }
    }

    /// The app is closing. Text that does not fit in the note goes to a copy beside it.
    pub fn save_before_exit(&mut self) -> Result<(), String> {
        match self.note.as_mut() {
            Some(note) => note.save_or_copy().map(|_| ()),
            None => Ok(()),
        }
    }

    /// Show why the note could not be kept. `true` the first time, when it is worth staying open.
    pub fn warn_before_exit(&mut self, err: String) -> bool {
        self.error = Some(err);
        !std::mem::replace(&mut self.exit_warned, true)
    }

    fn after(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Same | Outcome::Later | Outcome::Conflict => {}
            Outcome::Saved | Outcome::Reloaded => {
                self.index_stale = true;
                self.exit_warned = false;
            }
            Outcome::Merged => {
                self.index_stale = true;
                self.notice = Some(
                    tr("A nota mudou fora do Orbit, e as duas versões foram juntadas").to_string(),
                );
            }
        }
    }

    pub fn open_wikilink(&mut self, raw_target: &str) -> Result<PathBuf, String> {
        let (target, heading) = split_wikilink_target_and_heading(raw_target);
        if target.is_empty() {
            if let (Some(heading), Some(note)) = (heading, &self.note) {
                let path = note.path().to_path_buf();
                self.go_to_heading(&heading);
                return Ok(path);
            }
            return Err(tr("Link de nota vazio").to_string());
        }

        if self.index.vaults().is_empty() {
            return Err(trf(
                "Configure um vault em Configurações para abrir [[{target}]]",
                &[("target", &raw_target)],
            ));
        }

        let Some(note) = self.index.resolve_wikilink(&target) else {
            return Err(trf(
                "Nota [[{target}]] não encontrada nos vaults configurados",
                &[("target", &raw_target)],
            ));
        };
        let path = note.path.clone();
        self.open_note(path.clone(), heading)?;
        Ok(path)
    }

    pub fn open_project_note(
        &mut self,
        workspace_name: &str,
        vaults: &[PathBuf],
        target_vault: Option<&Path>,
    ) -> Result<(PathBuf, bool), String> {
        let Some(primary) = target_vault.or_else(|| vaults.first().map(PathBuf::as_path)) else {
            return Err(tr("Configure ao menos um vault em Configurações primeiro").to_string());
        };
        self.leave_note()?;
        let (path, created) = ensure_project_note(primary, workspace_name)
            .map_err(|err| trf("Erro ao abrir nota do projeto: {err}", &[("err", &err)]))?;
        self.replace_index(VaultIndex::scan(vaults));
        self.open_note(path.clone(), None)?;
        if created {
            self.write_at_end();
            self.notice = Some(trf(
                "Nota do projeto criada: Projects/{name}.md",
                &[("name", &workspace_name)],
            ));
        } else {
            self.notice = None;
        }
        Ok((path, created))
    }

    pub fn open_daily_note(
        &mut self,
        vaults: &[PathBuf],
        target_vault: Option<&Path>,
    ) -> Result<(PathBuf, bool), String> {
        let Some(primary) = target_vault.or_else(|| vaults.first().map(PathBuf::as_path)) else {
            return Err(tr("Configure ao menos um vault em Configurações primeiro").to_string());
        };
        let today = Local::now().date_naive();
        self.leave_note()?;
        let (path, created) = ensure_daily_note(primary, today)
            .map_err(|err| trf("Erro ao abrir nota diária: {err}", &[("err", &err)]))?;
        self.replace_index(VaultIndex::scan(vaults));
        self.open_note(path.clone(), None)?;
        if created {
            self.write_at_end();
            self.notice = Some(trf(
                "Daily note criada: Daily/{date}.md",
                &[("date", &today.format("%Y-%m-%d"))],
            ));
        } else {
            self.notice = None;
        }
        Ok((path, created))
    }

    pub fn begin_create_note(&mut self) {
        self.creating_note = true;
        self.new_note_input.clear();
        self.error = None;
        self.notice = None;
    }

    pub fn cancel_create_note(&mut self) {
        self.creating_note = false;
        self.new_note_input.clear();
    }

    pub fn submit_create_note(
        &mut self,
        vaults: &[PathBuf],
        target_vault: Option<&Path>,
        template: Option<&str>,
    ) -> Result<PathBuf, String> {
        let Some(primary) = target_vault.or_else(|| vaults.first().map(PathBuf::as_path)) else {
            return Err(tr("Configure ao menos um vault em Configurações primeiro").to_string());
        };
        self.leave_note()?;
        let raw_name = self.new_note_input.trim().to_string();
        let path = create_note_in_vault(primary, &raw_name, template)
            .map_err(|err| trf("Erro ao criar nota: {err}", &[("err", &err)]))?;
        self.creating_note = false;
        self.new_note_input.clear();
        self.open_created_note(vaults, path)
    }

    fn open_created_note(&mut self, vaults: &[PathBuf], path: PathBuf) -> Result<PathBuf, String> {
        self.replace_index(VaultIndex::scan(vaults));
        self.open_note(path.clone(), None)?;
        self.write_at_end();
        self.notice = Some(tr("Nota criada").to_string());
        Ok(path)
    }

    /// Abre `[[link]]`; quando a nota ainda não existe, cria no vault de destino (com o
    /// template, se houver) e abre para edição, como no Obsidian.
    pub fn open_or_create_wikilink(
        &mut self,
        raw_target: &str,
        vaults: &[PathBuf],
        target_vault: Option<&Path>,
        template: Option<&str>,
    ) -> Result<PathBuf, String> {
        let (target, _) = split_wikilink_target_and_heading(raw_target);
        let missing = !target.trim().is_empty()
            && !self.index.vaults().is_empty()
            && self.index.resolve_wikilink(&target).is_none();
        if !missing {
            return self.open_wikilink(raw_target);
        }
        let Some(vault) = target_vault.or_else(|| vaults.first().map(PathBuf::as_path)) else {
            return self.open_wikilink(raw_target);
        };
        self.leave_note()?;
        let path = create_note_in_vault(vault, &target, template).map_err(|err| {
            trf(
                "Erro ao criar [[{target}]]: {err}",
                &[("target", &target), ("err", &err)],
            )
        })?;
        self.open_created_note(vaults, path)
    }

    /// Notas que podem servir de template, para o seletor em Configurações > Notas.
    pub fn template_choices(&self) -> Vec<TemplateChoice> {
        let multi_vault = self.index.vaults().len() > 1;
        let mut choices: Vec<TemplateChoice> = self
            .index
            .notes()
            .iter()
            .map(|note| TemplateChoice {
                label: template_label(note, multi_vault),
                path: Some(note.path.clone()),
            })
            .collect();
        choices.sort_by_key(|c| c.label.to_lowercase());
        choices.insert(0, TemplateChoice::none());
        choices
    }

    pub fn toggle_tag_filter(&mut self, tag: &str) {
        if self.selected_tag.as_deref() == Some(tag) {
            self.selected_tag = None;
        } else {
            self.selected_tag = Some(tag.to_string());
        }
    }

    /// Opens the rename form for `tag`, or for the tag filter in use.
    pub fn begin_tag_rename(&mut self, tag: Option<&str>) {
        let from = tag
            .map(str::to_string)
            .or_else(|| self.selected_tag.clone())
            .unwrap_or_default();
        self.tag_rename = Some(TagRenameForm {
            to: from.clone(),
            from,
        });
        self.notice = None;
        self.error = None;
    }

    pub fn cancel_tag_rename(&mut self) {
        self.tag_rename = None;
    }

    /// Notes in scope (the vault filter, or every vault) that the form would change.
    pub fn tag_rename_preview(&self) -> Option<TagRenamePreview> {
        let form = self.tag_rename.as_ref()?;
        let Some(from) = clean_tag_name(&form.from) else {
            return Some(TagRenamePreview::Blocked(
                tr("Escolha a tag que vai ser renomeada").to_string(),
            ));
        };
        let Some(to) = clean_tag_name(&form.to) else {
            return Some(TagRenamePreview::Blocked(
                tr("Novo nome inválido: use letras, números, - _ e /").to_string(),
            ));
        };
        if from.to_lowercase() == to.to_lowercase() {
            return Some(TagRenamePreview::Blocked(
                tr("Digite um nome diferente do atual").to_string(),
            ));
        }
        let count = notes_with_tag(&self.index, &from, self.selected_vault).len();
        if count == 0 {
            return Some(TagRenamePreview::Blocked(trf(
                "Nenhuma nota com #{tag}",
                &[("tag", &from.to_lowercase())],
            )));
        }
        Some(TagRenamePreview::Ready { from, to, count })
    }

    /// Renames the tag in every affected note (atomic writes), re-scans the vaults and keeps
    /// the filter and the open note in step with the new name.
    pub fn confirm_tag_rename(&mut self, vaults: &[PathBuf]) -> Result<String, String> {
        let Some(TagRenamePreview::Ready { from, to, .. }) = self.tag_rename_preview() else {
            return Err(tr("Nada para renomear").to_string());
        };
        let affected = notes_with_tag(&self.index, &from, self.selected_vault);
        let active_affected = self
            .active_note_path()
            .is_some_and(|open| affected.iter().any(|p| p == open));
        if active_affected {
            self.leave_note()?;
        }
        let outcome = apply_tag_rename(&affected, &from, &to);
        let old_lower = from.to_lowercase();
        if let Some(selected) = self.selected_tag.clone() {
            self.selected_tag = Some(renamed_filter(&selected, &old_lower, &to.to_lowercase()));
        }
        if active_affected {
            // Nothing to save: this reads the file with the new tag.
            self.save();
        }
        self.rescan(vaults);
        self.tag_rename = None;
        let mut message = trf(
            "#{old} renomeada para #{new} em {count} nota(s)",
            &[
                ("old", &old_lower),
                ("new", &to.to_lowercase()),
                ("count", &outcome.changed.len()),
            ],
        );
        if !outcome.failed.is_empty() {
            message.push_str(&trf(
                "; {count} nota(s) não puderam ser alteradas",
                &[("count", &outcome.failed.len())],
            ));
        }
        Ok(message)
    }
}

/// Opção do seletor de template de novas notas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateChoice {
    pub path: Option<PathBuf>,
    pub label: String,
}

impl TemplateChoice {
    pub fn none() -> Self {
        Self {
            path: None,
            label: tr("Nenhum (nota em branco)").to_string(),
        }
    }

    /// A opção para o caminho salvo na configuração (mesmo que a nota tenha sumido).
    pub fn for_path(path: Option<&Path>, choices: &[TemplateChoice]) -> Self {
        let Some(path) = path else {
            return Self::none();
        };
        choices
            .iter()
            .find(|c| c.path.as_deref() == Some(path))
            .cloned()
            .unwrap_or_else(|| Self {
                path: Some(path.to_path_buf()),
                label: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            })
    }
}

impl std::fmt::Display for TemplateChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

fn template_label(note: &NoteMeta, multi_vault: bool) -> String {
    if multi_vault {
        let vault = note
            .vault_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{vault}/{}", note.relative_path)
    } else {
        note.relative_path.clone()
    }
}

/// Tag filter after a rename: `old` becomes `new`, `old/x` becomes `new/x`.
fn renamed_filter(selected: &str, old_lower: &str, new_lower: &str) -> String {
    if selected == old_lower {
        return new_lower.to_string();
    }
    match selected.strip_prefix(old_lower) {
        Some(rest) if rest.starts_with('/') => format!("{new_lower}{rest}"),
        _ => selected.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use orbit_core::VaultTreeKind;

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let p =
                std::env::temp_dir().join(format!("orbit-panel-{tag}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn write(&self, rel: &str, body: &str) {
            let f = self.0.join(rel);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, body).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn two_vaults() -> (Temp, Temp) {
        let a = Temp::new("a");
        let b = Temp::new("b");
        a.write("Projects/Orbit.md", "# Orbit\n#alfa");
        a.write("Raiz.md", "# Raiz");
        b.write("Ideias/Nova.md", "# Nova\n#beta");
        (a, b)
    }

    #[test]
    fn starts_with_vault_roots_expanded() {
        let (a, b) = two_vaults();
        let panel = NotesPanel::new(&[a.0.clone(), b.0.clone()], true);
        let rows = panel.tree_rows();
        let roots = rows
            .iter()
            .filter(|r| r.kind == VaultTreeKind::VaultRoot)
            .count();
        assert_eq!(roots, 2);
        assert!(rows
            .iter()
            .all(|r| r.kind != VaultTreeKind::VaultRoot || r.is_expanded));
    }

    #[test]
    fn toggle_folder_expands_and_collapses() {
        let (a, _b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let folder = panel
            .tree_rows()
            .into_iter()
            .find(|r| r.kind == VaultTreeKind::Folder)
            .unwrap();
        assert!(!panel.is_folder_expanded(&folder.path));
        panel.toggle_folder(folder.path.clone());
        assert!(panel.is_folder_expanded(&folder.path));
        assert!(panel
            .tree_rows()
            .iter()
            .any(|r| r.kind == VaultTreeKind::Note && r.name == "Orbit"));
        panel.toggle_folder(folder.path.clone());
        assert!(!panel.is_folder_expanded(&folder.path));
    }

    #[test]
    fn opening_a_note_reveals_it_in_the_tree() {
        let (a, _b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let note = a.0.join("Projects/Orbit.md");
        panel.open_note(note, None).unwrap();
        assert!(panel
            .tree_rows()
            .iter()
            .any(|r| r.kind == VaultTreeKind::Note && r.name == "Orbit"));
    }

    #[test]
    fn vault_filter_lists_only_that_vault_without_root_node() {
        let (a, b) = two_vaults();
        let mut panel = NotesPanel::new(&[a.0.clone(), b.0.clone()], true);
        panel.select_vault(Some(1));
        let rows = panel.tree_rows();
        assert!(rows.iter().all(|r| r.kind != VaultTreeKind::VaultRoot));
        assert!(rows.iter().all(|r| r.vault_index == 1));
        assert_eq!(panel.filtered_notes().len(), 1);
        assert_eq!(panel.visible_tags(), vec![("beta".to_string(), 1)]);
        panel.select_vault(Some(9));
        assert_eq!(panel.selected_vault, None);
    }

    #[test]
    fn selecting_a_vault_clears_a_tag_from_another_vault() {
        let (a, b) = two_vaults();
        let mut panel = NotesPanel::new(&[a.0.clone(), b.0.clone()], true);
        panel.toggle_tag_filter("alfa");
        panel.select_vault(Some(1));
        assert_eq!(panel.selected_tag, None);
    }

    #[test]
    fn target_vault_prefers_filter_then_project_then_primary() {
        let (a, b) = two_vaults();
        let vaults = vec![a.0.clone(), b.0.clone()];
        let mut panel = NotesPanel::new(&vaults, true);
        assert_eq!(panel.target_vault(&vaults, &[]), Some(a.0.clone()));
        assert_eq!(
            panel.target_vault(&vaults, std::slice::from_ref(&b.0)),
            Some(b.0.clone())
        );
        panel.select_vault(Some(0));
        assert_eq!(
            panel.target_vault(&vaults, std::slice::from_ref(&b.0)),
            Some(a.0.clone())
        );
        assert_eq!(panel.target_vault(&[], &[]), None);
    }

    #[test]
    fn create_note_goes_to_the_target_vault() {
        let (a, b) = two_vaults();
        let vaults = vec![a.0.clone(), b.0.clone()];
        let mut panel = NotesPanel::new(&vaults, true);
        panel.new_note_input = "Rascunho".to_string();
        let path = panel
            .submit_create_note(&vaults, Some(b.0.as_path()), None)
            .unwrap();
        assert!(path.starts_with(dunce::canonicalize(&b.0).unwrap()));
        assert!(!a.0.join("Rascunho.md").exists());
        panel.new_note_input = "Outro".to_string();
        let path = panel.submit_create_note(&vaults, None, None).unwrap();
        assert!(path.starts_with(dunce::canonicalize(&a.0).unwrap()));
    }

    #[test]
    fn rescan_keeps_collapsed_folders_and_expands_new_vaults() {
        let (a, b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let root = panel.index().vaults()[0].clone();
        panel.toggle_folder(root.clone());
        panel.rescan(std::slice::from_ref(&a.0));
        assert!(!panel.is_folder_expanded(&root));
        panel.rescan(&[a.0.clone(), b.0.clone()]);
        let new_root = panel.index().vaults()[1].clone();
        assert!(panel.is_folder_expanded(&new_root));
    }

    #[test]
    fn initial_index_never_replaces_a_newer_scan() {
        let (a, b) = two_vaults();
        let mut panel = NotesPanel::unscanned(false);
        assert!(panel.index().notes().is_empty());
        panel.set_initial_index(VaultIndex::scan(std::slice::from_ref(&a.0)));
        let root = panel.index().vaults()[0].clone();
        assert!(panel.is_folder_expanded(&root));
        panel.set_initial_index(VaultIndex::scan(&[a.0.clone(), b.0.clone()]));
        assert_eq!(panel.index().vaults().len(), 1);
    }

    #[test]
    fn missing_wikilink_creates_note_from_template() {
        let (a, b) = two_vaults();
        let vaults = vec![a.0.clone(), b.0.clone()];
        let mut panel = NotesPanel::new(&vaults, true);
        // Nota existente apenas abre.
        let raiz = panel
            .open_or_create_wikilink("Raiz", &vaults, None, Some("x"))
            .unwrap();
        assert_eq!(fs::read_to_string(&raiz).unwrap(), "# Raiz");
        assert!(!panel.is_writing());
        // Nota inexistente nasce do template no vault de destino e abre em edição.
        let path = panel
            .open_or_create_wikilink(
                "Ideias/Plano#Seção",
                &vaults,
                Some(b.0.as_path()),
                Some("# {{title}}\n"),
            )
            .unwrap();
        assert!(path.starts_with(dunce::canonicalize(&b.0).unwrap()));
        assert_eq!(fs::read_to_string(&path).unwrap(), "# Plano\n");
        assert!(panel.is_writing());
        assert!(panel.index().resolve_wikilink("Plano").is_some());
        // Sem template: nota em branco com o título.
        let blank = panel
            .open_or_create_wikilink("Solta", &vaults, None, None)
            .unwrap();
        assert_eq!(fs::read_to_string(&blank).unwrap(), "# Solta\n\n");
        // Caminho fora do vault é recusado.
        assert!(panel
            .open_or_create_wikilink("../fora", &vaults, None, None)
            .is_err());
    }

    #[test]
    fn template_choices_list_notes_after_none() {
        let (a, _b) = two_vaults();
        let panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let choices = panel.template_choices();
        let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Nenhum (nota em branco)", "Projects/Orbit.md", "Raiz.md"]
        );
        assert_eq!(
            TemplateChoice::for_path(None, &choices),
            TemplateChoice::none()
        );
        let saved = choices[2].path.clone().unwrap();
        assert_eq!(
            TemplateChoice::for_path(Some(&saved), &choices).label,
            "Raiz.md"
        );
        let gone = TemplateChoice::for_path(Some(Path::new("/x/Sumiu.md")), &choices);
        assert_eq!(gone.label, "Sumiu.md");
    }

    #[test]
    fn tag_rename_form_previews_and_renames_in_scope() {
        let v = Temp::new("tag-rename");
        v.write("A.md", "# A\n\n#orbit e #orbit/fase2\n");
        v.write("B.md", "---\ntags: [orbit]\n---\n# B\n");
        v.write("C.md", "# C\n\n#outra\n");
        let vaults = vec![v.0.clone()];
        let mut panel = NotesPanel::new(&vaults, true);
        panel.selected_tag = Some("orbit/fase2".into());
        panel.begin_tag_rename(Some("orbit"));
        assert_eq!(
            panel.tag_rename_preview(),
            Some(TagRenamePreview::Blocked(
                "Digite um nome diferente do atual".into()
            ))
        );
        panel.tag_rename.as_mut().unwrap().to = "duas palavras".into();
        assert!(matches!(
            panel.tag_rename_preview(),
            Some(TagRenamePreview::Blocked(_))
        ));
        panel.tag_rename.as_mut().unwrap().to = "#Projeto".into();
        assert_eq!(
            panel.tag_rename_preview(),
            Some(TagRenamePreview::Ready {
                from: "orbit".into(),
                to: "Projeto".into(),
                count: 2
            })
        );

        // O que foi escrito na nota aberta é salvo antes da troca, e a nota mostra a tag nova.
        let a = panel
            .index()
            .notes()
            .iter()
            .find(|n| n.stem == "A")
            .unwrap()
            .path
            .clone();
        panel.open_note(a.clone(), None).unwrap();
        panel.act(&Action::Insert("x".into()));

        let notice = panel.confirm_tag_rename(&vaults).unwrap();
        assert_eq!(notice, "#orbit renomeada para #projeto em 2 nota(s)");
        assert!(panel.tag_rename.is_none());
        assert_eq!(panel.selected_tag.as_deref(), Some("projeto/fase2"));
        assert_eq!(
            fs::read_to_string(v.0.join("A.md")).unwrap(),
            "x# A\n\n#Projeto e #Projeto/fase2\n"
        );
        assert_eq!(
            panel.note().unwrap().buffer.text(),
            "x# A\n\n#Projeto e #Projeto/fase2\n"
        );
        let tags: Vec<String> = panel.visible_tags().into_iter().map(|(t, _)| t).collect();
        assert!(tags.contains(&"projeto".to_string()));
        assert!(!tags.contains(&"orbit".to_string()));

        panel.begin_tag_rename(Some("sumiu"));
        panel.tag_rename.as_mut().unwrap().to = "x".into();
        assert_eq!(
            panel.tag_rename_preview(),
            Some(TagRenamePreview::Blocked("Nenhuma nota com #sumiu".into()))
        );
        panel.cancel_tag_rename();
        assert!(panel.tag_rename_preview().is_none());
    }

    #[test]
    fn leaving_a_note_saves_it_and_opening_it_again_keeps_the_cursor() {
        let (a, _b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let raiz = a.0.join("Raiz.md");
        panel.open_note(raiz.clone(), None).unwrap();
        panel.act(&Action::Step(Motion::End, false));
        panel.act(&Action::Insert("!".into()));
        panel.open_note(raiz.clone(), None).unwrap();
        assert_eq!(panel.note().unwrap().buffer.cursor(), 7);
        assert_eq!(fs::read_to_string(&raiz).unwrap(), "# Raiz");
        // A new index does not touch the text either.
        panel.rescan(std::slice::from_ref(&a.0));
        assert_eq!(panel.note().unwrap().buffer.text(), "# Raiz!");
        panel
            .open_note(a.0.join("Projects/Orbit.md"), None)
            .unwrap();
        assert_eq!(fs::read_to_string(&raiz).unwrap(), "# Raiz!");
    }

    #[test]
    fn a_conflict_keeps_the_note_open_until_a_choice() {
        let (a, _b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        let raiz = a.0.join("Raiz.md");
        panel.open_note(raiz.clone(), None).unwrap();
        panel.act(&Action::Step(Motion::End, false));
        panel.act(&Action::Insert("!".into()));
        a.write("Raiz.md", "# Outra");
        let other = a.0.join("Projects/Orbit.md");
        assert!(panel.open_note(other.clone(), None).is_err());
        assert!(panel.close_note().is_err());
        assert_eq!(panel.note().unwrap().buffer.text(), "# Raiz!");
        assert_eq!(fs::read_to_string(&raiz).unwrap(), "# Outra");
        panel.keep_mine();
        assert_eq!(fs::read_to_string(&raiz).unwrap(), "# Raiz!");
        panel.open_note(other, None).unwrap();
    }

    #[test]
    fn a_link_to_a_heading_moves_the_cursor_there() {
        let (a, _b) = two_vaults();
        a.write("Longa.md", "# Longa\n\ntexto\n\n## Decis\u{f5}es\n\nfim\n");
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        panel.open_wikilink("Longa#decis\u{f5}es").unwrap();
        assert_eq!(panel.note().unwrap().buffer.cursor(), 16);
        let (opened, _) = panel.place();
        panel.open_wikilink("#Longa").unwrap();
        assert_eq!(panel.note().unwrap().buffer.cursor(), 0);
        assert!(panel.place().0 > opened);
    }

    #[test]
    fn a_scan_older_than_the_index_is_dropped() {
        let (a, b) = two_vaults();
        let mut panel = NotesPanel::new(std::slice::from_ref(&a.0), true);
        assert_eq!(panel.start_scan(), None);
        panel.open_note(a.0.join("Raiz.md"), None).unwrap();
        panel.act(&Action::Insert("#nova ".into()));
        panel.save();
        let number = panel.start_scan().expect("a scan after the save");
        assert_eq!(panel.start_scan(), None);
        panel.rescan(&[a.0.clone(), b.0.clone()]);
        let old = VaultIndex::scan(std::slice::from_ref(&a.0));
        panel.finish_scan(number, Some(old));
        assert_eq!(panel.index().vaults().len(), 2);
    }

    #[test]
    fn renamed_filter_follows_hierarchy() {
        assert_eq!(renamed_filter("orbit", "orbit", "p"), "p");
        assert_eq!(renamed_filter("orbit/x", "orbit", "p"), "p/x");
        assert_eq!(renamed_filter("orbital", "orbit", "p"), "orbital");
        assert_eq!(renamed_filter("outra", "orbit", "p"), "outra");
    }
}
