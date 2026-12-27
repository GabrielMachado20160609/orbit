use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Local;

use crate::i18n::{tr, trf};
use iced::widget::text_editor;
use orbit_core::{
    apply_tag_rename, atomic_write, clean_tag_name, create_note_in_vault, ensure_daily_note,
    ensure_project_note, notes_with_tag, preprocess_markdown_for_render,
    split_wikilink_target_and_heading, Backlink, NoteMeta, VaultIndex, VaultTreeRow,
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
    active_note_path: Option<PathBuf>,
    active_heading: Option<String>,
    active_content: String,
    segments: Vec<crate::note_cells::NoteSegment>,
    editing: bool,
    pub editor_content: text_editor::Content,
    /// Desfazer da última colagem de URL que virou link Markdown.
    history: crate::text_undo::History,
    editor_dirty: bool,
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
            active_note_path: None,
            active_heading: None,
            active_content: String::new(),
            segments: Vec::new(),
            editing: false,
            editor_content: text_editor::Content::new(),
            history: Default::default(),
            editor_dirty: false,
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
        self.active_note_path.as_deref()
    }

    pub fn active_note_meta(&self) -> Option<&NoteMeta> {
        let path = self.active_note_path.as_deref()?;
        self.index.note_by_path(path)
    }

    pub fn active_heading(&self) -> Option<&str> {
        self.active_heading.as_deref()
    }

    /// The note split into Markdown and runnable shell cells.
    pub fn segments(&self) -> &[crate::note_cells::NoteSegment] {
        &self.segments
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub fn is_editor_dirty(&self) -> bool {
        self.editor_dirty
    }

    pub fn active_backlinks(&self) -> &[Backlink] {
        match self.active_note_path.as_deref() {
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
        if let Some(path) = self.active_note_path.clone() {
            if !path.is_file() {
                self.clear_active_note();
            } else if !self.editor_dirty {
                let heading = self.active_heading.clone();
                let _ = self.open_note(path, heading);
            }
        }
    }

    pub fn clear_active_note(&mut self) {
        self.active_note_path = None;
        self.active_heading = None;
        self.active_content.clear();
        self.segments.clear();
        self.editing = false;
        self.editor_content = text_editor::Content::new();
        self.history.clear();
        self.editor_dirty = false;
    }

    pub fn open_note(&mut self, path: PathBuf, heading: Option<String>) -> Result<(), String> {
        let content = fs::read_to_string(&path).map_err(|err| {
            trf(
                "Não foi possível ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        let canonical = dunce::canonicalize(&path).unwrap_or(path);
        self.active_note_path = Some(canonical.clone());
        self.expand_ancestors_for_note(&canonical);
        self.active_heading = heading.filter(|h| !h.trim().is_empty());
        self.active_content = content;
        self.rebuild_markdown_preview();
        self.editor_content = text_editor::Content::with_text(&self.active_content);
        self.history.clear();
        self.editor_dirty = false;
        self.editing = false;
        self.error = None;
        Ok(())
    }

    pub fn open_wikilink(&mut self, raw_target: &str) -> Result<PathBuf, String> {
        let (target, heading) = split_wikilink_target_and_heading(raw_target);
        if target.is_empty() {
            if heading.is_some() && self.active_note_path.is_some() {
                self.active_heading = heading;
                return Ok(self.active_note_path.clone().unwrap_or_default());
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

    pub fn set_editing(&mut self, editing: bool) {
        if self.active_note_path.is_none() {
            self.editing = false;
            return;
        }
        if editing && !self.editing {
            self.editor_content = text_editor::Content::with_text(&self.active_content);
            self.history.clear();
            self.editor_dirty = false;
        }
        self.editing = editing;
    }

    pub fn apply_editor_action(&mut self, action: text_editor::Action) {
        let is_edit = action.is_edit();
        self.history.perform(&mut self.editor_content, action);
        if is_edit {
            self.mark_edited();
        }
    }

    /// Cola no editor da nota; sobre uma seleção, uma URL vira `[texto](url)`.
    pub fn paste_text(&mut self, clipboard: &str) {
        crate::markdown_paste::paste(&mut self.history, &mut self.editor_content, clipboard, true);
        self.mark_edited();
    }

    /// Desfaz (ou refaz) a última edição da nota.
    pub fn undo(&mut self, redo: bool) {
        let done = if redo {
            self.history.redo(&mut self.editor_content)
        } else {
            self.history.undo(&mut self.editor_content)
        };
        if done {
            self.mark_edited();
        }
    }

    fn mark_edited(&mut self) {
        self.editor_dirty = true;
        self.notice = None;
        self.error = None;
    }

    pub fn save_active_note(&mut self, vaults: &[PathBuf]) -> Result<(), String> {
        let Some(path) = self.active_note_path.clone() else {
            return Err(tr("Nenhuma nota aberta").to_string());
        };
        let text = self.editor_content.text();
        atomic_write(&path, text.as_bytes())
            .map_err(|err| trf("Erro ao salvar nota: {err}", &[("err", &err)]))?;
        self.active_content = text;
        self.rebuild_markdown_preview();
        self.editor_dirty = false;
        self.index = VaultIndex::scan(vaults);
        self.error = None;
        self.notice = Some(tr("Nota salva").to_string());
        Ok(())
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
        let (path, created) = ensure_project_note(primary, workspace_name)
            .map_err(|err| trf("Erro ao abrir nota do projeto: {err}", &[("err", &err)]))?;
        self.index = VaultIndex::scan(vaults);
        self.open_note(path.clone(), None)?;
        if created {
            self.set_editing(true);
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
        let (path, created) = ensure_daily_note(primary, today)
            .map_err(|err| trf("Erro ao abrir nota diária: {err}", &[("err", &err)]))?;
        self.index = VaultIndex::scan(vaults);
        self.open_note(path.clone(), None)?;
        if created {
            self.set_editing(true);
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
        let raw_name = self.new_note_input.trim().to_string();
        let path = create_note_in_vault(primary, &raw_name, template)
            .map_err(|err| trf("Erro ao criar nota: {err}", &[("err", &err)]))?;
        self.creating_note = false;
        self.new_note_input.clear();
        self.open_created_note(vaults, path)
    }

    fn open_created_note(&mut self, vaults: &[PathBuf], path: PathBuf) -> Result<PathBuf, String> {
        self.index = VaultIndex::scan(vaults);
        self.open_note(path.clone(), None)?;
        self.set_editing(true);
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
        let active = self.active_note_path.clone();
        let active_affected = active.as_ref().is_some_and(|p| affected.contains(p));
        if active_affected && self.editor_dirty {
            return Err(tr("Salve a nota aberta antes de renomear a tag").to_string());
        }
        let outcome = apply_tag_rename(&affected, &from, &to);
        let old_lower = from.to_lowercase();
        if let Some(selected) = self.selected_tag.clone() {
            self.selected_tag = Some(renamed_filter(&selected, &old_lower, &to.to_lowercase()));
        }
        // The re-scan reloads the open note from disk; keep the editor open if it was.
        let editing = self.editing;
        self.rescan(vaults);
        if editing && self.active_note_path.is_some() && self.active_note_path == active {
            self.set_editing(true);
        }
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

    fn rebuild_markdown_preview(&mut self) {
        let processed = preprocess_markdown_for_render(&self.active_content);
        self.segments = crate::note_cells::build_segments(&processed);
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
        assert!(!panel.is_editing());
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
        assert!(panel.is_editing());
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

        // Nota aberta com edição não salva bloqueia a troca.
        let a = panel
            .index()
            .notes()
            .iter()
            .find(|n| n.stem == "A")
            .unwrap()
            .path
            .clone();
        panel.open_note(a.clone(), None).unwrap();
        panel.set_editing(true);
        panel.apply_editor_action(text_editor::Action::Edit(text_editor::Edit::Insert('x')));
        assert!(panel.confirm_tag_rename(&vaults).is_err());
        panel.set_editing(false);
        panel.open_note(a.clone(), None).unwrap();

        let notice = panel.confirm_tag_rename(&vaults).unwrap();
        assert_eq!(notice, "#orbit renomeada para #projeto em 2 nota(s)");
        assert!(panel.tag_rename.is_none());
        assert_eq!(panel.selected_tag.as_deref(), Some("projeto/fase2"));
        assert_eq!(
            fs::read_to_string(v.0.join("A.md")).unwrap(),
            "# A\n\n#Projeto e #Projeto/fase2\n"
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
    fn renamed_filter_follows_hierarchy() {
        assert_eq!(renamed_filter("orbit", "orbit", "p"), "p");
        assert_eq!(renamed_filter("orbit/x", "orbit", "p"), "p/x");
        assert_eq!(renamed_filter("orbital", "orbit", "p"), "orbital");
        assert_eq!(renamed_filter("outra", "orbit", "p"), "outra");
    }
}
