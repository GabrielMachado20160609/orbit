use std::fs;
use std::path::{Path, PathBuf};

use iced::alignment;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path as CanvasPath, Text as CanvasText};
use iced::widget::text::{LineHeight, Shaping};
use iced::widget::{scrollable, text_editor, text_input};
use iced::{Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Theme};
use ignore::WalkBuilder;
use uuid::Uuid;

use crate::i18n::{tr, trf};
use crate::palette::fuzzy_score;
use crate::tabs::FileId;
use crate::theme::ThemeTokens;

/// Maximum file size opened in the built-in editor (5 MiB) to keep UI responsive.
pub const MAX_EDITOR_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// Maximum number of files indexed by the workspace fuzzy finder (`Ctrl+P`).
pub const MAX_INDEXED_FILES: usize = 15_000;

/// Upper bound on step-by-step cursor motion in Iced 0.13 `text_editor::Content`
/// (which lacks a direct absolute offset jump API). Scrolling still jumps to any line.
pub const MAX_CURSOR_JUMP_LINES: usize = 4_000;

/// Line ending style detected when loading a file so saves preserve original formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

/// Single occurrence returned by in-file search (`Ctrl+F`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    /// 0-based line index.
    pub line: usize,
    /// 0-based character column within `line`.
    pub col_char: usize,
    /// Match length in Unicode scalar values.
    pub len_chars: usize,
}

/// State of an open text file tab in Orbit's built-in editor.
pub struct EditorDocument {
    pub id: FileId,
    pub path: PathBuf,
    pub content: text_editor::Content,
    saved_text: String,
    pub line_ending: LineEnding,
    pub trailing_newline: bool,
    pub syntax_token: String,
    pub language_label: &'static str,
    pub scroll_id: scrollable::Id,
    pub find_open: bool,
    pub find_query: String,
    pub find_case_sensitive: bool,
    pub find_matches: Vec<SearchMatch>,
    pub find_current: Option<usize>,
    pub find_input_id: text_input::Id,
    /// Linha de substituicao da barra de busca aberta.
    pub replace_open: bool,
    pub replace_text: String,
    pub replace_input_id: text_input::Id,
    history: crate::text_undo::History,
    pub highlight_line: Option<usize>,
    pub status_notice: Option<String>,
    /// Last known vertical scroll offset of the editor viewport (px).
    pub viewport_y: f32,
    /// Last known height of the editor viewport (px); `0.0` until the first scroll event.
    pub viewport_h: f32,
    /// `Some` quando o buffer é virtual (sem arquivo em disco): título exibido na aba.
    virtual_title: Option<String>,
    dirty: bool,
    /// Tamanho e data do arquivo no disco quando foi lido ou salvo pela última vez.
    disk_stamp: Option<DiskStamp>,
    /// Versão do disco que a pessoa já viu avisada: o próximo salvar a substitui. Se o arquivo
    /// mudar de novo, a marca é outra e o aviso volta.
    overwrite_armed: Option<DiskStamp>,
    /// O arquivo mudou fora do Orbit enquanto era editado aqui, e a pessoa ainda não escolheu.
    conflict: Option<Conflict>,
    /// O arquivo foi apagado do disco com a aba aberta.
    missing: bool,
}

/// Buffer do editor com todas as linhas de `text`. O `with_text` do iced ignora a ultima
/// linha quando ela e vazia, e o arquivo perderia uma linha em branco a cada vez que abre.
pub(crate) fn content_with_text(text: &str) -> text_editor::Content {
    if text.ends_with('\n') {
        text_editor::Content::with_text(&format!("{text}\n"))
    } else {
        text_editor::Content::with_text(text)
    }
}

/// Marca do arquivo no disco para perceber mudanças feitas fora do Orbit (agentes, Git,
/// outro editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiskStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

/// Aviso de que o arquivo mudou fora do Orbit com edições não salvas aqui.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Conflict {
    stamp: DiskStamp,
    note: ConflictNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictNote {
    New,
    /// Tentou salvar: o próximo salvar substitui a versão do disco.
    SaveAgain,
    /// As duas versões mudaram as mesmas linhas.
    SameLines,
    /// O `git` não está instalado ou falhou.
    NoMerge,
}

impl DiskStamp {
    pub(crate) fn read(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        meta.is_file().then(|| Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// Nome de um arquivo na aba. Toda skill se chama `SKILL.md`: o que a distingue é a pasta.
fn file_label(path: &Path) -> String {
    let name = |path: &Path| path.file_name()?.to_str().map(str::to_string);
    let Some(file) = name(path).filter(|n| !n.is_empty()) else {
        return tr("arquivo").to_string();
    };
    match path.parent().and_then(name) {
        Some(folder) if file == "SKILL.md" => format!("{folder}/{file}"),
        _ => file,
    }
}

impl EditorDocument {
    /// Read a UTF-8 text file from disk into an [`EditorDocument`].
    pub fn from_file(path: PathBuf) -> Result<Self, String> {
        let meta = fs::metadata(&path).map_err(|err| {
            trf(
                "Não foi possível abrir {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        if meta.is_dir() {
            return Err(trf("{path} é um diretório", &[("path", &path.display())]));
        }
        if meta.len() > MAX_EDITOR_FILE_BYTES {
            let mb = meta.len() as f64 / (1024.0 * 1024.0);
            return Err(trf(
                "Arquivo muito grande ({size} MiB; limite de {limit} MiB)",
                &[
                    ("size", &format!("{mb:.1}")),
                    ("limit", &(MAX_EDITOR_FILE_BYTES / (1024 * 1024))),
                ],
            ));
        }

        let bytes = fs::read(&path).map_err(|err| {
            trf(
                "Erro ao ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;

        // Reject obvious binary files (NUL byte in first 8 KiB).
        let probe_len = bytes.len().min(8192);
        if bytes[..probe_len].contains(&0) {
            return Err(trf(
                "Arquivo binário não suportado no editor: {path}",
                &[("path", &path.display())],
            ));
        }

        let raw = String::from_utf8(bytes).map_err(|_| {
            trf(
                "Arquivo não é UTF-8 válido: {path}",
                &[("path", &path.display())],
            )
        })?;

        let stamp = DiskStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
        };
        let mut doc = Self::from_raw(path, &raw);
        doc.disk_stamp = Some(stamp);
        Ok(doc)
    }

    /// Construct an [`EditorDocument`] directly from an in-memory string.
    pub fn from_raw(path: PathBuf, raw: &str) -> Self {
        let line_ending = if raw.contains("\r\n") {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        };
        let trailing_newline = raw.ends_with('\n');
        let normalized = if line_ending == LineEnding::Crlf {
            raw.replace("\r\n", "\n")
        } else {
            raw.to_string()
        };
        let stripped = normalized.strip_suffix('\n').unwrap_or(&normalized);

        let content = content_with_text(stripped);
        let (syntax_token, language_label) = detect_syntax(&path);

        let mut doc = Self {
            id: Uuid::new_v4(),
            path,
            content,
            saved_text: String::new(),
            line_ending,
            trailing_newline,
            syntax_token: syntax_token.to_string(),
            language_label,
            scroll_id: scrollable::Id::unique(),
            find_open: false,
            find_query: String::new(),
            find_case_sensitive: false,
            find_matches: Vec::new(),
            find_current: None,
            find_input_id: text_input::Id::unique(),
            replace_open: false,
            replace_text: String::new(),
            replace_input_id: text_input::Id::unique(),
            history: Default::default(),
            highlight_line: None,
            status_notice: None,
            viewport_y: 0.0,
            viewport_h: 0.0,
            virtual_title: None,
            dirty: false,
            disk_stamp: None,
            overwrite_armed: None,
            conflict: None,
            missing: false,
        };
        doc.saved_text = doc.serialize_text();
        doc
    }

    /// Cria um buffer virtual (sem arquivo em disco) com `title` e `text` iniciais.
    pub fn from_virtual(title: String, text: &str) -> Self {
        let mut doc = Self::from_raw(PathBuf::new(), text);
        let (token, label) = infer_virtual_syntax(text);
        doc.syntax_token = token.to_string();
        doc.language_label = label;
        doc.virtual_title = Some(title);
        doc
    }

    pub fn is_virtual(&self) -> bool {
        self.virtual_title.is_some()
    }

    /// Buffers virtuais nunca contam como "sujos": fechar descarta sem perguntar.
    pub fn is_dirty(&self) -> bool {
        self.dirty && !self.is_virtual()
    }

    /// Grava um buffer virtual em `path`; depois disso ele passa a ser um arquivo normal.
    /// Returns the text the buffer had before this save.
    pub fn save_as(&mut self, path: PathBuf) -> Result<String, String> {
        let serialized = self.serialize_text();
        fs::write(&path, serialized.as_bytes()).map_err(|err| {
            trf(
                "Erro ao salvar {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        let (token, label) = detect_syntax(&path);
        if token != "txt" {
            self.syntax_token = token.to_string();
            self.language_label = label;
        }
        self.disk_stamp = DiskStamp::read(&path);
        self.overwrite_armed = None;
        self.conflict = None;
        self.path = path;
        self.virtual_title = None;
        let previous = std::mem::replace(&mut self.saved_text, serialized);
        self.dirty = false;
        self.status_notice = None;
        Ok(previous)
    }

    /// O arquivo mudou de nome ou de pasta; o texto e o que falta salvar continuam aqui.
    pub fn renamed_to(&mut self, path: PathBuf) {
        self.color_as(&path);
        self.path = path;
    }

    pub fn file_name(&self) -> String {
        if let Some(title) = &self.virtual_title {
            return title.clone();
        }
        file_label(&self.path)
    }

    pub fn display_path(&self, workspace_root: Option<&Path>) -> String {
        if let Some(title) = &self.virtual_title {
            return title.clone();
        }
        if let Some(root) = workspace_root {
            if let Ok(rel) = self.path.strip_prefix(root) {
                let s = rel.display().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        self.path.display().to_string()
    }

    pub fn cursor_position(&self) -> (usize, usize) {
        self.content.cursor_position()
    }

    pub fn line_count(&self) -> usize {
        self.content.line_count().max(1)
    }

    /// Serialize the current editor buffer preserving the file's detected line endings
    /// and trailing newline convention.
    pub fn serialize_text(&self) -> String {
        let sep = self.line_ending.as_str();
        let mut out = String::new();
        let mut count = 0usize;
        for (idx, line) in self.content.lines().enumerate() {
            if idx > 0 {
                out.push_str(sep);
            }
            out.push_str(&line);
            count += 1;
        }
        if self.trailing_newline && (count > 1 || !out.is_empty()) {
            out.push_str(sep);
        }
        out
    }

    /// O mesmo que `self.serialize_text() == other`, sem montar o texto: compara linha a
    /// linha e para na primeira diferença. Roda a cada tecla, então não pode copiar o
    /// arquivo inteiro.
    pub fn text_equals(&self, other: &str) -> bool {
        let sep = self.line_ending.as_str();
        let mut rest = other;
        let mut count = 0usize;
        let mut first_empty = true;
        for (idx, line) in self.content.lines().enumerate() {
            let line: &str = &line;
            if idx > 0 {
                match rest.strip_prefix(sep) {
                    Some(after) => rest = after,
                    None => return false,
                }
            }
            match rest.strip_prefix(line) {
                Some(after) => rest = after,
                None => return false,
            }
            if idx == 0 {
                first_empty = line.is_empty();
            }
            count += 1;
        }
        let out_empty = count == 0 || (count == 1 && first_empty);
        if self.trailing_newline && (count > 1 || !out_empty) {
            match rest.strip_prefix(sep) {
                Some(after) => rest = after,
                None => return false,
            }
        }
        rest.is_empty()
    }

    /// Apply a `text_editor::Action`, keeping dirty state and search matches synchronized.
    pub fn perform(&mut self, action: text_editor::Action) {
        let is_edit = action.is_edit();
        self.history.perform(&mut self.content, action);
        if is_edit {
            self.after_edit();
        }
    }

    /// Cola `clipboard`; em Markdown, sobre uma seleção, uma URL vira `[texto](url)`.
    pub fn paste_text(&mut self, clipboard: &str) {
        let markdown = crate::markdown_paste::is_markdown_path(&self.path);
        crate::markdown_paste::paste(&mut self.history, &mut self.content, clipboard, markdown);
        self.after_edit();
    }

    /// Desfaz a última edição (escrita, colagem ou substituição). `false` sem nada a desfazer.
    pub fn undo(&mut self) -> bool {
        let done = self.history.undo(&mut self.content);
        if done {
            self.after_edit();
        }
        done
    }

    /// Refaz a última edição desfeita.
    pub fn redo(&mut self) -> bool {
        let done = self.history.redo(&mut self.content);
        if done {
            self.after_edit();
        }
        done
    }

    /// `PageUp` e `PageDown`: anda uma tela. O editor fica dentro de uma rolagem e tem a
    /// altura do arquivo, então a página do iced ia direto para uma das pontas.
    pub fn move_page(&mut self, down: bool, select: bool, line_height_px: f32) {
        let height = if self.viewport_h > 0.0 {
            self.viewport_h
        } else {
            400.0
        };
        let motion = if down {
            text_editor::Motion::Down
        } else {
            text_editor::Motion::Up
        };
        for _ in 0..((height / line_height_px) as usize)
            .saturating_sub(1)
            .max(1)
        {
            self.content.perform(if select {
                text_editor::Action::Select(motion)
            } else {
                text_editor::Action::Move(motion)
            });
        }
    }

    fn after_edit(&mut self) {
        self.dirty = !self.text_equals(&self.saved_text);
        self.status_notice = None;
        if self.find_open && !self.find_query.is_empty() {
            self.recompute_matches();
        }
    }

    /// Write current buffer contents to disk and clear the dirty indicator.
    /// Returns the previously saved text.
    pub fn save(&mut self) -> Result<String, String> {
        if self.is_virtual() {
            return Err(tr("Buffer virtual: use Salvar como").to_string());
        }
        let now = DiskStamp::read(&self.path);
        if (self.overwrite_armed.is_none() || self.overwrite_armed != now) && self.changed_on_disk()
        {
            // Um agente, o Git ou outro editor gravou o arquivo depois que ele foi aberto:
            // salvar agora apagaria essas mudanças sem aviso. O segundo salvar confirma.
            self.overwrite_armed = now;
            self.conflict = now.map(|stamp| Conflict {
                stamp,
                note: ConflictNote::SaveAgain,
            });
            let message = trf(
                "{name} mudou fora do Orbit depois de aberto. Salve de novo para substituir a versão do disco.",
                &[("name", &self.file_name())],
            );
            self.status_notice = Some(message.clone());
            return Err(message);
        }
        let serialized = self.serialize_text();
        if self.missing {
            // A pasta pode ter sido apagada junto; sem ela, o texto não teria onde ficar.
            if let Some(parent) = self.path.parent() {
                let _ = fs::create_dir_all(parent);
            }
        }
        fs::write(&self.path, serialized.as_bytes()).map_err(|err| {
            trf(
                "Erro ao salvar {path}: {err}",
                &[("path", &self.path.display()), ("err", &err)],
            )
        })?;
        let previous = std::mem::replace(&mut self.saved_text, serialized);
        self.dirty = false;
        self.disk_stamp = DiskStamp::read(&self.path);
        self.overwrite_armed = None;
        self.conflict = None;
        self.missing = false;
        // The status bar already shows a "Salvo" state badge; keep notices for other messages.
        self.status_notice = None;
        Ok(previous)
    }

    /// The text as last read from or written to disk.
    pub fn saved_text(&self) -> &str {
        &self.saved_text
    }

    /// O arquivo no disco tem outro conteúdo que o lido ou salvo pela última vez.
    /// Só lê o arquivo quando o tamanho ou a data mudaram.
    fn changed_on_disk(&self) -> bool {
        if self.is_virtual() {
            return false;
        }
        let Some(known) = self.disk_stamp else {
            return false;
        };
        let Some(now) = DiskStamp::read(&self.path) else {
            // Apagado ou inacessível: salvar recria o arquivo.
            return false;
        };
        if now == known {
            return false;
        }
        match fs::read(&self.path) {
            Ok(bytes) => bytes != self.saved_text.as_bytes(),
            Err(_) => false,
        }
    }

    /// Confere se o arquivo com edições não salvas mudou no disco. `true` quando o aviso é novo.
    pub fn check_conflict(&mut self) -> bool {
        let Some(known) = self.disk_stamp.filter(|_| self.is_dirty()) else {
            self.conflict = None;
            return false;
        };
        self.missing = matches!(self.path.try_exists(), Ok(false));
        let Some(now) = DiskStamp::read(&self.path) else {
            return false;
        };
        if now == known {
            self.conflict = None;
            return false;
        }
        if self.overwrite_armed == Some(now) || self.conflict.is_some_and(|c| c.stamp == now) {
            return false;
        }
        let Ok(disk) = Self::from_file(self.path.clone()) else {
            // Binário, grande demais ou ilegível agora: quem salvar ainda recebe o aviso.
            return false;
        };
        if disk.saved_text == self.saved_text {
            self.disk_stamp = Some(now);
            self.conflict = None;
            return false;
        }
        if self.text_equals(&disk.saved_text) {
            // Quem mudou o arquivo escreveu o mesmo que está aqui.
            self.saved_text = disk.saved_text;
            self.disk_stamp = Some(now);
            self.dirty = false;
            self.conflict = None;
            return false;
        }
        self.conflict = Some(Conflict {
            stamp: now,
            note: ConflictNote::New,
        });
        true
    }

    /// O que dizer embaixo do aviso de arquivo mudado; `None` sem aviso.
    pub fn conflict_note(&self) -> Option<&'static str> {
        Some(match self.conflict?.note {
            ConflictNote::New => tr("Nada foi perdido. Escolha com qual versão continuar."),
            ConflictNote::SaveAgain => tr("Salve de novo para substituir a versão do disco."),
            ConflictNote::SameLines => {
                tr("As duas versões mudaram as mesmas linhas. Escolha uma delas.")
            }
            ConflictNote::NoMerge => {
                tr("Não foi possível juntar as duas agora. Escolha uma delas.")
            }
        })
    }

    /// Continua com o texto daqui: salvar substitui a versão do disco que foi avisada.
    pub fn keep_mine(&mut self) {
        if let Some(conflict) = self.conflict.take() {
            self.overwrite_armed = Some(conflict.stamp);
            self.status_notice = None;
        }
    }

    /// Troca o texto pelo do disco. `Ctrl+Z` traz o daqui de volta.
    pub fn use_disk(&mut self, line_height_px: f32) {
        if let Ok(disk) = Self::from_file(self.path.clone()) {
            let text = disk.buffer_text();
            self.adopt_disk(disk, &text, line_height_px);
        }
    }

    /// Junta as mudanças daqui com as do disco, quando são em linhas diferentes.
    pub fn merge_disk(&mut self, line_height_px: f32) {
        let Ok(disk) = Self::from_file(self.path.clone()) else {
            return;
        };
        let base = Self::from_raw(PathBuf::new(), &self.saved_text).buffer_text();
        match crate::disk_merge::merge(&base, &self.buffer_text(), &disk.buffer_text()) {
            Ok(Some(text)) => {
                self.adopt_disk(disk, &text, line_height_px);
                self.status_notice =
                    Some(tr("As duas versões foram juntadas. Confira e salve.").to_string());
            }
            failed => {
                let note = if failed.is_ok() {
                    ConflictNote::SameLines
                } else {
                    ConflictNote::NoMerge
                };
                if let Some(conflict) = self.conflict.as_mut() {
                    conflict.note = note;
                }
            }
        }
    }

    /// `disk` passa a ser a versão salva, com `text` no editor, num passo que dá para desfazer.
    fn adopt_disk(&mut self, disk: Self, text: &str, line_height_px: f32) {
        let mine = self.buffer_text();
        let cursor = self.cursor_position();
        let viewport_y = self.viewport_y;
        self.line_ending = disk.line_ending;
        self.trailing_newline = disk.trailing_newline;
        self.saved_text = disk.saved_text;
        self.disk_stamp = disk.disk_stamp;
        self.overwrite_armed = None;
        self.conflict = None;
        self.status_notice = None;
        self.history.record_whole(&mine, text);
        self.set_buffer(text, cursor, line_height_px);
        self.highlight_line = None;
        self.viewport_y = viewport_y;
    }

    /// Cores e linguagem de `path`, para um texto que não é um arquivo.
    pub fn color_as(&mut self, path: &Path) {
        let (token, label) = detect_syntax(path);
        self.syntax_token = token.to_string();
        self.language_label = label;
    }

    /// O arquivo da aba não está mais no disco; salvar cria de novo.
    pub fn is_missing(&self) -> bool {
        self.missing
    }

    /// Recarrega o arquivo quando ele mudou fora do Orbit e a aba não tem alterações
    /// próprias. Devolve `true` quando o texto do buffer mudou.
    pub fn reload_if_changed_on_disk(&mut self, line_height_px: f32) -> bool {
        let Some(known) = self.disk_stamp.filter(|_| !self.is_virtual()) else {
            return false;
        };
        self.missing = matches!(self.path.try_exists(), Ok(false));
        if self.dirty {
            return false;
        }
        let Some(now) = DiskStamp::read(&self.path) else {
            return false;
        };
        if now == known {
            return false;
        }
        let Ok(fresh) = Self::from_file(self.path.clone()) else {
            // Binário, grande demais ou ilegível agora: mantém o que está na tela e
            // não tenta de novo até o arquivo mudar outra vez.
            self.disk_stamp = Some(now);
            return false;
        };
        self.disk_stamp = fresh.disk_stamp;
        self.overwrite_armed = None;
        self.conflict = None;
        if fresh.saved_text == self.saved_text {
            return false;
        }
        let cursor = self.cursor_position();
        let viewport_y = self.viewport_y;
        let text = fresh.buffer_text();
        self.line_ending = fresh.line_ending;
        self.trailing_newline = fresh.trailing_newline;
        self.saved_text = fresh.saved_text;
        self.history.clear();
        self.set_buffer(&text, cursor, line_height_px);
        self.highlight_line = None;
        self.viewport_y = viewport_y;
        self.status_notice = Some(tr("Recarregado: o arquivo mudou fora do Orbit").to_string());
        true
    }

    pub fn open_find(&mut self) {
        self.find_open = true;
        self.recompute_matches();
    }

    pub fn close_find(&mut self) {
        self.find_open = false;
        self.highlight_line = None;
    }

    pub fn set_find_query(&mut self, query: String) {
        self.find_query = query;
        self.find_current = None;
        self.recompute_matches();
    }

    pub fn toggle_find_case_sensitive(&mut self) {
        self.find_case_sensitive = !self.find_case_sensitive;
        self.find_current = None;
        self.recompute_matches();
    }

    pub fn recompute_matches(&mut self) {
        // As linhas são emprestadas do editor, sem cópia do arquivo a cada tecla.
        let matches = {
            let lines: Vec<_> = self.content.lines().collect();
            let line_refs: Vec<&str> = lines.iter().map(|l| &**l).collect();
            find_text_matches(&line_refs, &self.find_query, self.find_case_sensitive)
        };
        self.find_matches = matches;

        if self.find_matches.is_empty() {
            self.find_current = None;
            self.highlight_line = None;
        } else {
            let idx = self
                .find_current
                .map(|i| i.min(self.find_matches.len() - 1))
                .unwrap_or(0);
            self.find_current = Some(idx);
            self.highlight_line = Some(self.find_matches[idx].line);
        }
    }

    /// Navigate to a 1-based line (and optional 1-based column), optionally selecting
    /// `select_chars` characters, and return the vertical scroll offset to bring the line into view.
    pub fn goto_line_and_col(
        &mut self,
        line_1based: usize,
        col_1based: Option<usize>,
        select_chars: usize,
        line_height_px: f32,
    ) -> scrollable::AbsoluteOffset {
        let max_line = self.line_count().saturating_sub(1);
        let target_line = line_1based.saturating_sub(1).min(max_line);
        let target_col = col_1based.unwrap_or(1).saturating_sub(1);

        self.highlight_line = Some(target_line);

        // Iced 0.13 `text_editor::Content` does not expose a direct absolute cursor setter,
        // so we step deterministically from DocumentStart (bounded for huge files).
        if target_line <= MAX_CURSOR_JUMP_LINES {
            self.content.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentStart,
            ));
            for _ in 0..target_line {
                self.content
                    .perform(text_editor::Action::Move(text_editor::Motion::Down));
            }
            self.content
                .perform(text_editor::Action::Move(text_editor::Motion::Home));
            for _ in 0..target_col {
                self.content
                    .perform(text_editor::Action::Move(text_editor::Motion::Right));
            }
            for _ in 0..select_chars {
                self.content
                    .perform(text_editor::Action::Select(text_editor::Motion::Right));
            }
        }

        let offset = scroll_offset_for_line(target_line, line_height_px);
        self.viewport_y = offset.y;
        offset
    }

    /// Focus the current match (if any) without advancing the index.
    pub fn focus_current_match(
        &mut self,
        line_height_px: f32,
    ) -> Option<scrollable::AbsoluteOffset> {
        let idx = self.find_current?;
        let m = *self.find_matches.get(idx)?;
        Some(self.goto_line_and_col(
            m.line + 1,
            Some(m.col_char + 1),
            m.len_chars,
            line_height_px,
        ))
    }

    /// Advance to the next search match (wrapping around).
    pub fn select_next_match(&mut self, line_height_px: f32) -> Option<scrollable::AbsoluteOffset> {
        let len = self.find_matches.len();
        if len == 0 {
            return None;
        }
        let next = match self.find_current {
            Some(idx) => (idx + 1) % len,
            None => 0,
        };
        self.find_current = Some(next);
        self.focus_current_match(line_height_px)
    }

    /// Move to the previous search match (wrapping around).
    pub fn select_prev_match(&mut self, line_height_px: f32) -> Option<scrollable::AbsoluteOffset> {
        let len = self.find_matches.len();
        if len == 0 {
            return None;
        }
        let prev = match self.find_current {
            Some(idx) => (idx + len - 1) % len,
            None => len - 1,
        };
        self.find_current = Some(prev);
        self.focus_current_match(line_height_px)
    }

    /// Scroll offset needed to keep the cursor line inside the last known viewport, if any.
    ///
    /// Iced 0.13's `text_editor` sized with `Length::Shrink` inside an outer `scrollable`
    /// (needed to keep the line-number gutter aligned) cannot auto-scroll on keyboard
    /// navigation, so the app nudges the outer scrollable after each non-mouse action.
    pub fn cursor_scroll_adjustment(
        &self,
        line_height_px: f32,
        padding_top: f32,
    ) -> Option<scrollable::AbsoluteOffset> {
        cursor_scroll_adjustment(
            self.cursor_position().0,
            line_height_px,
            padding_top,
            self.viewport_y,
            self.viewport_h,
        )
    }

    pub fn toggle_replace(&mut self) {
        self.replace_open = !self.replace_open;
    }

    pub fn set_replace_text(&mut self, text: String) {
        self.replace_text = text;
    }

    /// Texto do buffer com `\n` entre as linhas (sem converter o fim de linha do arquivo).
    fn buffer_text(&self) -> String {
        self.content
            .lines()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Troca o buffer inteiro, poe o cursor em `cursor` e atualiza alterado e ocorrencias.
    fn set_buffer(
        &mut self,
        text: &str,
        cursor: (usize, usize),
        line_height_px: f32,
    ) -> scrollable::AbsoluteOffset {
        self.content = content_with_text(text);
        self.dirty = !self.text_equals(&self.saved_text);
        let (line, col) = clamp_cursor(text, cursor);
        let offset = self.goto_line_and_col(line + 1, Some(col + 1), 0, line_height_px);
        if self.find_open && !self.find_query.is_empty() {
            self.recompute_matches();
        }
        offset
    }

    /// Substitui a ocorrencia atual e seleciona a proxima. Devolve o deslocamento para rolar.
    pub fn replace_current(&mut self, line_height_px: f32) -> Option<scrollable::AbsoluteOffset> {
        let idx = self.find_current?;
        let m = *self.find_matches.get(idx)?;
        let text = self.buffer_text();
        let lines: Vec<&str> = text.split('\n').collect();
        let replaced = replace_matches(&lines, &[m], &self.replace_text).join("\n");
        self.history.record_whole(&text, &replaced);
        let after_col = m.col_char + self.replace_text.chars().count();
        let offset = self.set_buffer(&replaced, (m.line, after_col), line_height_px);
        self.status_notice = None;
        if self.find_matches.is_empty() {
            return Some(offset);
        }
        // Continua da posicao logo depois do texto novo, como nos outros editores.
        let next = next_match_from(&self.find_matches, m.line, after_col);
        self.find_current = Some(next);
        self.focus_current_match(line_height_px).or(Some(offset))
    }

    /// Substitui todas as ocorrencias num unico passo de desfazer. Devolve quantas trocou.
    pub fn replace_all(&mut self, line_height_px: f32) -> usize {
        let count = self.find_matches.len();
        if count == 0 {
            return 0;
        }
        let cursor = self.cursor_position();
        let text = self.buffer_text();
        let lines: Vec<&str> = text.split('\n').collect();
        let replaced = replace_matches(&lines, &self.find_matches, &self.replace_text).join("\n");
        self.history.record_whole(&text, &replaced);
        self.set_buffer(&replaced, cursor, line_height_px);
        self.status_notice = Some(replacement_count_label(count));
        count
    }

    /// Unique sorted 0-based line indices that contain at least one search match.
    pub fn match_lines(&self) -> Vec<usize> {
        let mut lines = Vec::new();
        for m in &self.find_matches {
            if lines.last().copied() != Some(m.line) {
                lines.push(m.line);
            }
        }
        lines
    }
}

/// Pure helper behind [`EditorDocument::cursor_scroll_adjustment`]: returns a new vertical
/// offset when `cursor_line` falls outside `[viewport_y, viewport_y + viewport_h]`,
/// keeping one line of context. Returns `None` when the viewport is unknown or already fits.
pub fn cursor_scroll_adjustment(
    cursor_line: usize,
    line_height_px: f32,
    padding_top: f32,
    viewport_y: f32,
    viewport_h: f32,
) -> Option<scrollable::AbsoluteOffset> {
    if viewport_h <= 0.0 || line_height_px <= 0.0 {
        return None;
    }
    let top = padding_top + cursor_line as f32 * line_height_px;
    let bottom = top + line_height_px;
    if top < viewport_y {
        let y = (top - line_height_px).max(0.0);
        return Some(scrollable::AbsoluteOffset { x: 0.0, y });
    }
    if bottom > viewport_y + viewport_h {
        let y = (bottom + line_height_px - viewport_h).max(0.0);
        return Some(scrollable::AbsoluteOffset { x: 0.0, y });
    }
    None
}

/// Compute a comfortable scroll offset showing ~4 lines of context above `target_line`.
pub fn scroll_offset_for_line(
    target_line: usize,
    line_height_px: f32,
) -> scrollable::AbsoluteOffset {
    let context_line = target_line.saturating_sub(4);
    let y = (context_line as f32) * line_height_px.max(12.0);
    scrollable::AbsoluteOffset { x: 0.0, y }
}

/// Troca as ocorrencias `matches` (ordenadas e sem sobreposicao, como as de
/// [`find_text_matches`]) por `replacement`. Colunas e tamanhos contam caracteres.
pub fn replace_matches(lines: &[&str], matches: &[SearchMatch], replacement: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut pending = matches.iter().peekable();
    for (line_idx, line) in lines.iter().enumerate() {
        let mut here: Vec<&SearchMatch> = Vec::new();
        while let Some(m) = pending.peek() {
            if m.line < line_idx {
                pending.next();
            } else if m.line == line_idx {
                here.push(pending.next().expect("peeked"));
            } else {
                break;
            }
        }
        if here.is_empty() {
            out.push((*line).to_string());
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut new_line = String::with_capacity(line.len());
        let mut pos = 0usize;
        for m in here {
            let start = m.col_char.min(chars.len());
            if start < pos {
                continue;
            }
            let end = (start + m.len_chars).min(chars.len());
            new_line.extend(&chars[pos..start]);
            new_line.push_str(replacement);
            pos = end;
        }
        new_line.extend(&chars[pos..]);
        out.push(new_line);
    }
    out
}

/// Mantem o cursor dentro do texto: ultima linha e fim da linha como limites.
pub fn clamp_cursor(text: &str, cursor: (usize, usize)) -> (usize, usize) {
    let lines: Vec<&str> = text.split('\n').collect();
    let line = cursor.0.min(lines.len().saturating_sub(1));
    let len = lines.get(line).map_or(0, |l| l.chars().count());
    (line, cursor.1.min(len))
}

/// Indice da primeira ocorrencia em ou depois de (`line`, `col`), voltando ao inicio no fim.
pub fn next_match_from(matches: &[SearchMatch], line: usize, col: usize) -> usize {
    matches
        .iter()
        .position(|m| (m.line, m.col_char) >= (line, col))
        .unwrap_or(0)
}

/// "1 substituição" / "40 substituições".
pub fn replacement_count_label(count: usize) -> String {
    if count == 1 {
        tr("1 substituição").to_string()
    } else {
        trf("{count} substituições", &[("count", &count)])
    }
}

/// Pure text search across lines returning all non-overlapping occurrences.
pub fn find_text_matches(lines: &[&str], query: &str, case_sensitive: bool) -> Vec<SearchMatch> {
    if query.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    if case_sensitive {
        let len_chars = query.chars().count();
        for (line_idx, line) in lines.iter().enumerate() {
            let mut search_from = 0usize;
            while search_from <= line.len() {
                let Some(rel_byte) = line[search_from..].find(query) else {
                    break;
                };
                let abs_byte = search_from + rel_byte;
                let col_char = line[..abs_byte].chars().count();
                matches.push(SearchMatch {
                    line: line_idx,
                    col_char,
                    len_chars,
                });
                search_from = abs_byte + query.len().max(1);
            }
        }
    } else {
        let query_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
        let q_len = query_lower.len();
        if q_len == 0 {
            return Vec::new();
        }
        let ascii_query = query.is_ascii();
        for (line_idx, line) in lines.iter().enumerate() {
            if ascii_query && line.is_ascii() {
                // Caminho rápido (quase todo código): sem alocar nada por linha.
                find_ascii_ignore_case(line, query.as_bytes(), line_idx, &mut matches);
                continue;
            }
            let line_chars: Vec<char> = line.chars().collect();
            let line_lower: Vec<char> = line_chars
                .iter()
                .map(|c| c.to_lowercase().next().unwrap_or(*c))
                .collect();
            if line_lower.len() < q_len {
                continue;
            }
            let mut pos = 0usize;
            while pos + q_len <= line_lower.len() {
                if line_lower[pos..pos + q_len] == query_lower[..] {
                    matches.push(SearchMatch {
                        line: line_idx,
                        col_char: pos,
                        len_chars: q_len,
                    });
                    pos += q_len;
                } else {
                    pos += 1;
                }
            }
        }
    }
    matches
}

/// Ocorrências sem diferenciar maiúsculas de `query` em `line`, os dois em ASCII. Mesmo
/// resultado do caminho por caracteres: posições em caracteres, sem sobreposição.
fn find_ascii_ignore_case(line: &str, query: &[u8], line_idx: usize, out: &mut Vec<SearchMatch>) {
    let hay = line.as_bytes();
    let q_len = query.len();
    if q_len == 0 || hay.len() < q_len {
        return;
    }
    let mut pos = 0usize;
    while pos + q_len <= hay.len() {
        if hay[pos..pos + q_len].eq_ignore_ascii_case(query) {
            out.push(SearchMatch {
                line: line_idx,
                col_char: pos,
                len_chars: q_len,
            });
            pos += q_len;
        } else {
            pos += 1;
        }
    }
}

/// Infere `(token, rótulo)` do conteúdo de um buffer virtual: JSON, log/erro de compilador
/// (linhas `arquivo:linha:col: ...`) ou texto puro.
pub fn infer_virtual_syntax(text: &str) -> (&'static str, &'static str) {
    let trimmed = text.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<serde_json::Value>(text).is_ok()
    {
        return ("json", "JSON");
    }
    let hits = text
        .lines()
        .take(400)
        .filter(|l| {
            let l = l.trim_start();
            let l = l.strip_prefix("--> ").unwrap_or(l);
            let mut it = l.splitn(4, ':');
            let (Some(f), Some(a), Some(b)) = (it.next(), it.next(), it.next()) else {
                return false;
            };
            !f.is_empty()
                && f.contains('.')
                && a.trim().parse::<usize>().is_ok()
                && b.trim().parse::<usize>().is_ok()
        })
        .count();
    if hits > 0 {
        return ("txt", "Log");
    }
    ("txt", "Plain Text")
}

/// Detect `(syntect_token, human_language_label)` from a file's extension or basename.
pub fn detect_syntax(path: &Path) -> (&'static str, &'static str) {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower_name = name.to_ascii_lowercase();
        match lower_name.as_str() {
            "dockerfile" => return ("Dockerfile", "Dockerfile"),
            "makefile" | "gnumakefile" => return ("Makefile", "Makefile"),
            "cargo.lock" => return ("toml", "TOML"),
            ".gitignore" | ".ignore" | ".dockerignore" => return ("sh", "Ignore"),
            ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => return ("sh", "Shell"),
            _ => {}
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    match ext.as_deref() {
        Some("rs") => ("rs", "Rust"),
        Some("toml") => ("toml", "TOML"),
        Some("json" | "jsonc") => ("json", "JSON"),
        Some("md" | "markdown") => ("md", "Markdown"),
        Some("js" | "mjs" | "cjs") => ("js", "JavaScript"),
        Some("jsx") => ("jsx", "JSX"),
        Some("ts" | "mts" | "cts") => ("ts", "TypeScript"),
        Some("tsx") => ("tsx", "TSX"),
        Some("py" | "pyi") => ("py", "Python"),
        Some("sh" | "bash" | "zsh") => ("sh", "Shell"),
        Some("ps1" | "psm1") => ("ps1", "PowerShell"),
        Some("yml" | "yaml") => ("yaml", "YAML"),
        Some("html" | "htm") => ("html", "HTML"),
        Some("css") => ("css", "CSS"),
        Some("scss" | "sass") => ("scss", "SCSS"),
        Some("xml" | "svg") => ("xml", "XML"),
        Some("c") => ("c", "C"),
        Some("h") => ("h", "C/C++ Header"),
        Some("cpp" | "cc" | "cxx" | "hpp" | "hh") => ("cpp", "C++"),
        Some("go") => ("go", "Go"),
        Some("java") => ("java", "Java"),
        Some("rb") => ("rb", "Ruby"),
        Some("php") => ("php", "PHP"),
        Some("sql") => ("sql", "SQL"),
        Some("lua") => ("lua", "Lua"),
        Some("ini" | "cfg" | "conf") => ("ini", "INI"),
        Some("diff" | "patch") => ("diff", "Diff"),
        Some("bat" | "cmd") => ("bat", "Batch"),
        _ => ("txt", "Plain Text"),
    }
}

/// Total pixel height of the editor content (also used by the gutter so both stay aligned).
///
/// The `text_editor` gets this as a fixed height: with `Length::Shrink` inside a
/// `scrollable` Iced 0.13 lays the editor out with infinite bounds, which yields NaN
/// damage regions in the tiny-skia renderer.
pub fn editor_content_height(
    line_count: usize,
    line_height: f32,
    padding_top: f32,
    padding_bottom: f32,
) -> f32 {
    (line_count.max(1) as f32 * line_height) + padding_top + padding_bottom
}

/// Compute the pixel width needed for the line-number gutter given `line_count` and `font_size`.
pub fn gutter_width(line_count: usize, font_size: f32) -> f32 {
    let digits = line_count.max(1).ilog10() as usize + 1;
    let shown_digits = digits.max(3) as f32;
    let char_w = (font_size * 0.62).max(6.0);
    (shown_digits * char_w + 22.0).ceil()
}

/// How a line is marked in the gutter / current-line band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineMark {
    None,
    /// Line holding the text cursor: `hover` background, number in fg-2.
    Cursor,
    /// Current search match (or jump target): accent tint.
    Match,
}

/// Pure classification of a line: a search match wins over the plain cursor line.
pub fn line_mark(line: usize, cursor_line: usize, highlight_line: Option<usize>) -> LineMark {
    if highlight_line == Some(line) {
        LineMark::Match
    } else if line == cursor_line {
        LineMark::Cursor
    } else {
        LineMark::None
    }
}

/// Full-width canvas drawn *behind* the (transparent) `text_editor`, so the current-line
/// background extends over the code and not only the gutter.
pub struct CurrentLineBand {
    pub cursor_line: usize,
    pub highlight_line: Option<usize>,
    pub line_height: f32,
    pub padding_top: f32,
    pub height: f32,
    pub tokens: ThemeTokens,
}

impl CurrentLineBand {
    pub fn into_element<'a, Message: 'a>(self) -> Element<'a, Message> {
        let height = self.height;
        Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .into()
    }
}

impl<Message> canvas::Program<Message> for CurrentLineBand {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let t = self.tokens;
        let (line, color) = match self.highlight_line {
            Some(l) => (
                l,
                Color::from_rgba(t.accent.r, t.accent.g, t.accent.b, 0.14),
            ),
            None => (self.cursor_line, t.hover),
        };
        let y = self.padding_top + line as f32 * self.line_height;
        frame.fill_rectangle(
            Point::new(0.0, y),
            Size::new(bounds.width, self.line_height),
            color,
        );
        vec![frame.into_geometry()]
    }
}

/// Monochrome vector canvas rendering synchronized line numbers, current-line highlight,
/// and search-match indicators alongside the Iced `text_editor`.
pub struct LineNumberGutter {
    pub line_count: usize,
    pub cursor_line: usize,
    pub highlight_line: Option<usize>,
    pub match_lines: Vec<usize>,
    pub font: Font,
    pub font_size: f32,
    pub line_height: f32,
    pub padding_top: f32,
    pub padding_bottom: f32,
    /// Só estas linhas são desenhadas; o resto está fora da tela.
    pub visible: std::ops::Range<usize>,
    pub tokens: ThemeTokens,
}

/// Linhas à mostra num editor rolado até `viewport_y`, com folga de uma tela para cada lado: a
/// rolagem do iced chega aqui um quadro depois.
pub fn visible_lines(
    viewport_y: f32,
    height: f32,
    line_height: f32,
    padding_top: f32,
) -> std::ops::Range<usize> {
    let line_at = |y: f32| ((y - padding_top) / line_height.max(1.0)).max(0.0) as usize;
    line_at(viewport_y - height)..line_at(viewport_y + height * 2.0) + 1
}

impl LineNumberGutter {
    pub fn into_element<'a, Message: 'a>(self) -> Element<'a, Message> {
        let width = gutter_width(self.line_count, self.font_size);
        let height = editor_content_height(
            self.line_count,
            self.line_height,
            self.padding_top,
            self.padding_bottom,
        );
        Canvas::new(self)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .into()
    }
}

impl<Message> canvas::Program<Message> for LineNumberGutter {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let t = self.tokens;

        let lines = self.line_count.max(1);
        for line_idx in self.visible.start..self.visible.end.min(lines) {
            let y = self.padding_top + (line_idx as f32) * self.line_height;
            if y > bounds.height {
                break;
            }

            let mark = line_mark(line_idx, self.cursor_line, self.highlight_line);
            let has_match = self.match_lines.binary_search(&line_idx).is_ok();

            match mark {
                LineMark::Match => {
                    frame.fill_rectangle(
                        Point::new(0.0, y),
                        Size::new(bounds.width, self.line_height),
                        Color::from_rgba(t.accent.r, t.accent.g, t.accent.b, 0.14),
                    );
                    frame.fill_rectangle(
                        Point::new(0.0, y),
                        Size::new(2.0, self.line_height),
                        t.accent,
                    );
                }
                LineMark::Cursor => {
                    frame.fill_rectangle(
                        Point::new(0.0, y),
                        Size::new(bounds.width, self.line_height),
                        t.hover,
                    );
                }
                LineMark::None => {}
            }

            if has_match && mark != LineMark::Match {
                let dot_y = y + self.line_height * 0.5;
                frame.fill(&CanvasPath::circle(Point::new(5.5, dot_y), 2.3), t.warning);
            }

            // So a cor destaca a linha do cursor: o JetBrains Mono do Orbit nao tem peso medio,
            // e no Windows o numero saia numa fonte de simbolos.
            let num_color = match mark {
                LineMark::None => t.fg4,
                LineMark::Cursor | LineMark::Match => t.text_secondary,
            };

            frame.fill_text(CanvasText {
                content: (line_idx + 1).to_string(),
                position: Point::new(bounds.width - 9.0, y + self.line_height * 0.5),
                color: num_color,
                size: iced::Pixels((self.font_size - 1.0).max(10.0)),
                line_height: LineHeight::Absolute(iced::Pixels(self.line_height)),
                font: self.font,
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Center,
                shaping: Shaping::Basic,
            });
        }

        vec![frame.into_geometry()]
    }
}

/// Entry indexed in the workspace fuzzy file finder (`Ctrl+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFileEntry {
    pub rel_path: String,
    pub file_name: String,
    pub abs_path: PathBuf,
}

/// Walk `root` respecting `.gitignore` (via `ignore::WalkBuilder`) and explicitly skipping
/// `.git`, `target`, and `node_modules` directories even when unignored.
pub fn scan_workspace_files(root: &Path) -> Vec<WorkspaceFileEntry> {
    if !root.is_dir() {
        return Vec::new();
    }

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                if let Some(name) = entry.file_name().to_str() {
                    if matches!(name, ".git" | "target" | "node_modules") {
                        return false;
                    }
                }
            }
            true
        });

    let mut files = Vec::new();
    for result in builder.build() {
        let Ok(entry) = result else {
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let abs_path = entry.into_path();
        let Ok(rel) = abs_path.strip_prefix(root) else {
            continue;
        };
        let rel_path = rel.to_string_lossy().replace('\\', "/");
        if rel_path.is_empty() {
            continue;
        }
        let file_name = abs_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&rel_path)
            .to_string();
        files.push(WorkspaceFileEntry {
            rel_path,
            file_name,
            abs_path,
        });
        if files.len() >= MAX_INDEXED_FILES {
            break;
        }
    }

    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    files
}

/// Split an optional `:line` suffix from a quick-open query (e.g. `app.rs:42` -> `("app.rs", Some(42))`).
pub fn split_query_line_suffix(query: &str) -> (&str, Option<usize>) {
    let trimmed = query.trim();
    if let Some((before, after)) = trimmed.rsplit_once(':') {
        if !before.is_empty() && !after.is_empty() && after.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(line) = after.parse::<usize>() {
                if line > 0 {
                    return (before, Some(line));
                }
            }
        }
    }
    (trimmed, None)
}

/// Score a workspace file entry against a fuzzy query, favoring direct filename matches.
pub fn score_workspace_file(query: &str, entry: &WorkspaceFileEntry) -> Option<i32> {
    let (path_query, _) = split_query_line_suffix(query);
    if path_query.is_empty() {
        return Some(0);
    }

    let name_score = fuzzy_score(path_query, &entry.file_name).map(|s| s + 140);
    let path_score = fuzzy_score(path_query, &entry.rel_path);

    match (name_score, path_score) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Interactive state for the `Ctrl+P` Workspace Quick-Open file modal.
pub struct FileFinder {
    open: bool,
    loading: bool,
    root: Option<PathBuf>,
    query: String,
    selected_index: usize,
    input_id: text_input::Id,
    files: Vec<WorkspaceFileEntry>,
}

impl Default for FileFinder {
    fn default() -> Self {
        Self::new()
    }
}

impl FileFinder {
    pub fn new() -> Self {
        Self {
            open: false,
            loading: false,
            root: None,
            query: String::new(),
            selected_index: 0,
            input_id: text_input::Id::unique(),
            files: Vec::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn input_id(&self) -> text_input::Id {
        self.input_id.clone()
    }

    pub fn total_files(&self) -> usize {
        self.files.len()
    }

    pub fn open_for_root(&mut self, root: PathBuf) {
        self.open = true;
        self.query.clear();
        self.selected_index = 0;
        self.loading = true;
        if self.root.as_deref() != Some(root.as_path()) {
            self.files.clear();
            self.root = Some(root);
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.loading = false;
        self.query.clear();
        self.selected_index = 0;
    }

    pub fn set_indexed_files(&mut self, root: &Path, files: Vec<WorkspaceFileEntry>) {
        if self.root.as_deref() == Some(root) {
            self.files = files;
            self.loading = false;
            self.clamp_selection();
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected_index = 0;
    }

    pub fn filtered_entries(&self) -> Vec<&WorkspaceFileEntry> {
        let (path_query, _) = split_query_line_suffix(&self.query);
        if path_query.is_empty() {
            return self.files.iter().take(60).collect();
        }

        let mut scored: Vec<(i32, usize, &WorkspaceFileEntry)> = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                score_workspace_file(&self.query, entry).map(|s| (s, idx, entry))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(60)
            .map(|(_, _, entry)| entry)
            .collect()
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_entries().len();
        if len == 0 {
            self.selected_index = 0;
            return;
        }
        let current = self.selected_index.min(len - 1) as isize;
        self.selected_index = (current + delta).rem_euclid(len as isize) as usize;
    }

    pub fn selected_target(&self) -> Option<(PathBuf, Option<usize>)> {
        let items = self.filtered_entries();
        let entry = items.get(self.selected_index).or_else(|| items.first())?;
        let (_, line) = split_query_line_suffix(&self.query);
        Some((entry.abs_path.clone(), line))
    }

    fn clamp_selection(&mut self) {
        let len = self.filtered_entries().len();
        if len == 0 {
            self.selected_index = 0;
        } else if self.selected_index >= len {
            self.selected_index = len - 1;
        }
    }
}

pub use orbit_core::{extract_path_link_at_col, parse_path_link_token, ParsedPathLink};

/// Resolve a [`ParsedPathLink`] against `terminal_cwd` (falling back to `workspace_root`)
/// and return the concrete path if it points to an existing regular file.
pub fn resolve_path_link(
    link: &ParsedPathLink,
    terminal_cwd: &Path,
    workspace_root: Option<&Path>,
) -> Option<PathBuf> {
    let raw = link.raw_path.trim();
    if raw.is_empty() {
        return None;
    }

    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    };

    if expanded.is_absolute() {
        return expanded.is_file().then_some(expanded);
    }

    let from_cwd = terminal_cwd.join(&expanded);
    if from_cwd.is_file() {
        return Some(from_cwd);
    }

    if let Some(root) = workspace_root {
        let from_root = root.join(&expanded);
        if from_root.is_file() {
            return Some(from_root);
        }
    }

    None
}

/// Resolve a Command Palette (`Ctrl+K`) query as a workspace-relative file path
/// (supporting optional `:line` suffix and optional `open ` / `abrir ` prefix).
pub fn resolve_workspace_file_query(
    query: &str,
    workspace_root: &Path,
) -> Option<(PathBuf, String, Option<usize>)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = trimmed
        .strip_prefix("open ")
        .or_else(|| trimmed.strip_prefix("abrir "))
        .or_else(|| trimmed.strip_prefix("edit "))
        .unwrap_or(trimmed)
        .trim();

    let link = parse_path_link_token(candidate)?;
    let resolved = resolve_path_link(&link, workspace_root, Some(workspace_root))?;
    let rel_display = resolved
        .strip_prefix(workspace_root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| resolved.display().to_string());
    Some((resolved, rel_display, link.line))
}

/// Open a native OS file picker dialog asynchronously using `rfd`.
pub async fn pick_open_file(start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(tr("Abrir arquivo no Orbit"));
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_skill_tab_shows_which_skill_it_is() {
        for (path, label) in [
            ("/casa/.claude/skills/deploy/SKILL.md", "deploy/SKILL.md"),
            ("/casa/loja/README.md", "README.md"),
            ("SKILL.md", "SKILL.md"),
        ] {
            assert_eq!(super::file_label(std::path::Path::new(path)), label);
        }
    }

    #[test]
    fn virtual_syntax_inference() {
        use super::infer_virtual_syntax;
        assert_eq!(infer_virtual_syntax("{\"a\": 1}\n").1, "JSON");
        assert_eq!(infer_virtual_syntax("[1, 2]").1, "JSON");
        assert_eq!(infer_virtual_syntax("{ nao json").1, "Plain Text");
        assert_eq!(
            infer_virtual_syntax("error: x\nsrc/main.rs:12:5: error: boom\n").1,
            "Log"
        );
        assert_eq!(infer_virtual_syntax("oi\nmundo").1, "Plain Text");
    }

    #[test]
    fn virtual_buffer_is_never_dirty_and_saves_as_file() {
        let mut doc = super::EditorDocument::from_virtual("Saída - ls".into(), "a\nb\n");
        assert!(doc.is_virtual());
        assert_eq!(doc.file_name(), "Saída - ls");
        assert!(!doc.is_dirty());
        assert!(doc.save().is_err());
        let dir = std::env::temp_dir().join(format!("orbit-vb-{}", doc.id));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.txt");
        doc.save_as(path.clone()).unwrap();
        assert!(!doc.is_virtual());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\n");
        assert_eq!(doc.file_name(), "out.txt");
        std::fs::remove_dir_all(&dir).ok();
    }

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn line_mark_prefers_match_over_cursor() {
        assert_eq!(line_mark(3, 3, None), LineMark::Cursor);
        assert_eq!(line_mark(3, 3, Some(3)), LineMark::Match);
        assert_eq!(line_mark(2, 3, Some(3)), LineMark::None);
        assert_eq!(line_mark(5, 3, Some(5)), LineMark::Match);
    }

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orbit-editor-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn blank_lines_at_the_end_survive_open_and_save() {
        for raw in [
            "a\n",
            "a\n\n",
            "a\n\n\n",
            "a\r\n\r\n",
            "\na\n",
            "a",
            "a\n b",
        ] {
            let doc = EditorDocument::from_raw(PathBuf::from("t.txt"), raw);
            assert_eq!(doc.serialize_text(), raw);
        }
        // Substituir refaz o buffer, e a linha em branco do fim continua la.
        let mut doc = EditorDocument::from_raw(PathBuf::from("t.txt"), "foo\n\n");
        doc.open_find();
        doc.set_find_query("foo".into());
        doc.set_replace_text("bar".into());
        assert_eq!(doc.replace_all(18.0), 1);
        assert_eq!(doc.serialize_text(), "bar\n\n");
    }

    #[test]
    fn text_equals_agrees_with_serialize_text() {
        let samples = [
            "",
            "\n",
            "a",
            "a\n",
            "a\nb",
            "a\nb\n",
            "a\n\n",
            "\n\n",
            "a\r\nb\r\n",
            "a\r\nb",
            "x\r\n\r\n",
            "fn main() {}\n",
        ];
        for raw in samples {
            let doc = EditorDocument::from_raw(PathBuf::from("t.txt"), raw);
            let serialized = doc.serialize_text();
            assert!(doc.text_equals(&serialized), "{raw:?}");
            for other in samples {
                assert_eq!(
                    doc.text_equals(other),
                    serialized == other,
                    "{raw:?} vs {other:?}"
                );
            }
            assert!(!doc.text_equals(&format!("{serialized}x")), "{raw:?}");
        }
    }

    #[test]
    fn ascii_search_matches_the_unicode_path() {
        let lines = [
            "Foo foo FOO fOo",
            "aaaa",
            "",
            "sem nada aqui",
            "foofoo",
            "x",
        ];
        for query in ["foo", "AA", "a", "Aqui", "xyz", "o f"] {
            let fast = find_text_matches(&lines, query, false);
            let mut slow = Vec::new();
            let q: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
            for (idx, line) in lines.iter().enumerate() {
                let lower: Vec<char> = line.chars().flat_map(|c| c.to_lowercase()).collect();
                let mut pos = 0;
                while pos + q.len() <= lower.len() {
                    if lower[pos..pos + q.len()] == q[..] {
                        slow.push(SearchMatch {
                            line: idx,
                            col_char: pos,
                            len_chars: q.len(),
                        });
                        pos += q.len();
                    } else {
                        pos += 1;
                    }
                }
            }
            assert_eq!(fast, slow, "{query}");
        }
        // Linha com acento continua no caminho por caracteres.
        let m = find_text_matches(&["ação AÇÃO"], "ação", false);
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].col_char, 5);
    }

    #[test]
    fn detects_syntax_tokens_for_common_extensions_and_special_filenames() {
        assert_eq!(detect_syntax(Path::new("src/main.rs")), ("rs", "Rust"));
        assert_eq!(detect_syntax(Path::new("Cargo.toml")), ("toml", "TOML"));
        assert_eq!(detect_syntax(Path::new("package.json")), ("json", "JSON"));
        assert_eq!(detect_syntax(Path::new("README.md")), ("md", "Markdown"));
        assert_eq!(detect_syntax(Path::new("web/app.tsx")), ("tsx", "TSX"));
        assert_eq!(
            detect_syntax(Path::new("scripts/deploy.sh")),
            ("sh", "Shell")
        );
        assert_eq!(
            detect_syntax(Path::new("Dockerfile")),
            ("Dockerfile", "Dockerfile")
        );
        assert_eq!(
            detect_syntax(Path::new("Makefile")),
            ("Makefile", "Makefile")
        );
        assert_eq!(
            detect_syntax(Path::new("notes.unknown")),
            ("txt", "Plain Text")
        );
    }

    #[test]
    fn save_does_not_silently_overwrite_changes_made_outside_orbit() {
        let dir = temp_dir("disk-conflict");
        let file = dir.join("lib.rs");
        fs::write(&file, "fn a() {}\n").unwrap();
        let mut doc = EditorDocument::from_file(file.clone()).expect("load");
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('/')));
        assert!(doc.is_dirty());

        // Um agente grava o arquivo enquanto a aba tem alterações próprias.
        fs::write(&file, "fn a() {}\nfn b() {}\n").unwrap();
        let first = doc.save();
        assert!(first.is_err(), "first save must warn");
        assert!(doc.is_dirty());
        assert!(doc.status_notice.is_some());
        assert_eq!(fs::read_to_string(&file).unwrap(), "fn a() {}\nfn b() {}\n");

        // O segundo salvar confirma e substitui a versão do disco.
        doc.save().expect("second save overwrites");
        assert!(!doc.is_dirty());
        assert_eq!(fs::read_to_string(&file).unwrap(), "/fn a() {}\n");

        // Depois de salvar, um novo salvar sem mudança externa não avisa.
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('/')));
        doc.save().expect("save without external change");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_ignores_touch_without_content_change() {
        let dir = temp_dir("disk-touch");
        let file = dir.join("notes.md");
        fs::write(&file, "# a\n").unwrap();
        let mut doc = EditorDocument::from_file(file.clone()).expect("load");
        // Mesmo conteúdo regravado (data nova): não é conflito.
        doc.disk_stamp = Some(DiskStamp {
            len: 0,
            modified: None,
        });
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('x')));
        doc.save().expect("same content on disk is not a conflict");
        assert_eq!(fs::read_to_string(&file).unwrap(), "x# a\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_lines_near_the_screen_get_a_number() {
        assert_eq!(visible_lines(0.0, 800.0, 20.0, 10.0), 0..80);
        assert_eq!(visible_lines(10_010.0, 800.0, 20.0, 10.0), 460..581);
    }

    #[test]
    fn clean_tab_reloads_when_file_changes_on_disk_and_dirty_tab_waits() {
        let dir = temp_dir("disk-reload");
        let file = dir.join("main.py");
        fs::write(&file, "print(1)\n").unwrap();
        let mut doc = EditorDocument::from_file(file.clone()).expect("load");
        assert!(!doc.reload_if_changed_on_disk(18.0));

        fs::write(&file, "print(1)\nprint(2)\n").unwrap();
        assert!(doc.reload_if_changed_on_disk(18.0));
        assert!(!doc.is_dirty());
        assert_eq!(doc.line_count(), 2);
        assert_eq!(doc.serialize_text(), "print(1)\nprint(2)\n");
        assert!(doc.status_notice.is_some());
        // Nada mudou desde a recarga.
        assert!(!doc.reload_if_changed_on_disk(18.0));

        // Com alterações próprias, a aba não é trocada pelo disco.
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('#')));
        fs::write(&file, "print(3)\n").unwrap();
        assert!(!doc.reload_if_changed_on_disk(18.0));
        assert!(doc.is_dirty());
        assert!(doc.serialize_text().starts_with('#'));

        // Apagado com a aba aberta: avisa, e salvar cria de novo.
        fs::remove_file(&file).unwrap();
        assert!(!doc.reload_if_changed_on_disk(18.0));
        assert!(doc.is_missing());
        doc.save().expect("save file");
        assert!(!doc.is_missing() && file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_edits_tracks_dirty_and_saves_preserving_line_endings() {
        let dir = temp_dir("save-roundtrip");
        let file_lf = dir.join("sample.rs");
        fs::write(&file_lf, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();

        let mut doc = EditorDocument::from_file(file_lf.clone()).expect("load LF file");
        assert!(!doc.is_dirty());
        assert_eq!(doc.line_ending, LineEnding::Lf);
        assert!(doc.trailing_newline);
        assert_eq!(doc.syntax_token, "rs");
        assert_eq!(doc.line_count(), 3);

        // Edit inserts a character -> becomes dirty
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('/')));
        assert!(doc.is_dirty());

        // Saving writes updated buffer and clears dirty flag
        doc.save().expect("save file");
        assert!(!doc.is_dirty());
        assert_eq!(doc.status_notice, None);
        let on_disk = fs::read_to_string(&file_lf).unwrap();
        assert!(on_disk.starts_with("/fn main()"));
        assert!(on_disk.ends_with('\n'));
        assert!(!on_disk.contains("\r\n"));

        // CRLF file preserves CRLF on save
        let file_crlf = dir.join("win.txt");
        fs::write(&file_crlf, "line1\r\nline2\r\n").unwrap();
        let mut doc_crlf = EditorDocument::from_file(file_crlf.clone()).expect("load CRLF file");
        assert_eq!(doc_crlf.line_ending, LineEnding::Crlf);
        doc_crlf.save().expect("save CRLF");
        assert_eq!(
            fs::read_to_string(&file_crlf).unwrap(),
            "line1\r\nline2\r\n"
        );

        // Binary file is rejected cleanly
        let bin = dir.join("blob.bin");
        fs::write(&bin, [0x7f, b'E', b'L', b'F', 0x00, 0x01]).unwrap();
        assert!(EditorDocument::from_file(bin).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_matches_handles_several_per_line_unicode_and_empty() {
        use super::{find_text_matches, replace_matches};
        let lines = ["foo bar foo", "ação foo-ação", "nada"];
        let matches = find_text_matches(&lines, "foo", true);
        assert_eq!(
            replace_matches(&lines, &matches, "baz"),
            vec!["baz bar baz", "ação baz-ação", "nada"]
        );
        let accents = find_text_matches(&lines, "AÇÃO", false);
        assert_eq!(accents.len(), 2);
        assert_eq!(
            replace_matches(&lines, &accents, ""),
            vec!["foo bar foo", " foo-", "nada"]
        );
        // Substituto que contem o termo nao entra em laco.
        let matches = find_text_matches(&["aa"], "a", true);
        assert_eq!(replace_matches(&["aa"], &matches, "aa"), vec!["aaaa"]);
        assert_eq!(replace_matches(&["x"], &[], "y"), vec!["x"]);
    }

    #[test]
    fn next_match_and_cursor_clamp() {
        use super::{clamp_cursor, next_match_from, replacement_count_label, SearchMatch};
        let m = |line, col_char| SearchMatch {
            line,
            col_char,
            len_chars: 1,
        };
        let matches = [m(0, 2), m(1, 0), m(1, 5)];
        assert_eq!(next_match_from(&matches, 0, 3), 1);
        assert_eq!(next_match_from(&matches, 1, 5), 2);
        assert_eq!(next_match_from(&matches, 1, 6), 0);
        assert_eq!(clamp_cursor("ab\ncde", (1, 9)), (1, 3));
        assert_eq!(clamp_cursor("ab\ncde", (7, 1)), (1, 1));
        assert_eq!(clamp_cursor("", (3, 3)), (0, 0));
        assert_eq!(replacement_count_label(1), "1 substituição");
        assert_eq!(replacement_count_label(40), "40 substituições");
    }

    #[test]
    fn replace_all_is_one_undo_step_and_marks_the_file_changed() {
        use super::EditorDocument;
        let text: String = (0..20).map(|i| format!("valor {i} = valor\n")).collect();
        let mut doc = EditorDocument::from_raw(std::path::PathBuf::from("a.txt"), &text);
        doc.open_find();
        doc.set_find_query("valor".to_string());
        assert_eq!(doc.find_matches.len(), 40);
        doc.set_replace_text("total".to_string());

        assert_eq!(doc.replace_all(18.0), 40);
        assert_eq!(doc.status_notice.as_deref(), Some("40 substituições"));
        assert!(doc.is_dirty());
        assert!(doc.serialize_text().starts_with("total 0 = total\n"));
        assert!(doc.find_matches.is_empty());

        assert!(doc.undo());
        assert_eq!(doc.serialize_text(), text);
        assert!(!doc.is_dirty());
        assert_eq!(doc.find_matches.len(), 40);
        assert!(!doc.undo());
    }

    #[test]
    fn replace_current_respects_case_and_moves_on() {
        use super::EditorDocument;
        let mut doc = EditorDocument::from_raw(std::path::PathBuf::from("a.txt"), "Foo foo\nfoo\n");
        doc.open_find();
        doc.toggle_find_case_sensitive();
        doc.set_find_query("foo".to_string());
        assert_eq!(doc.find_matches.len(), 2);
        doc.set_replace_text("bar".to_string());
        assert!(doc.replace_current(18.0).is_some());
        assert_eq!(doc.serialize_text(), "Foo bar\nfoo\n");
        // A proxima ocorrencia e a da linha seguinte.
        assert_eq!(doc.find_current, Some(0));
        assert_eq!(doc.find_matches[0].line, 1);
        doc.replace_current(18.0);
        assert_eq!(doc.serialize_text(), "Foo bar\nbar\n");
        // Cada substituicao avulsa e um passo; dois desfazer voltam ao original.
        doc.undo();
        doc.undo();
        assert_eq!(doc.serialize_text(), "Foo foo\nfoo\n");
    }

    #[test]
    fn undo_goes_back_through_typing_replace_and_paste() {
        use super::EditorDocument;
        use iced::widget::text_editor::{Action, Edit, Motion};
        let mut doc = EditorDocument::from_raw(std::path::PathBuf::from("a.md"), "docs aqui\n");
        for _ in 0..4 {
            doc.perform(Action::Select(Motion::Right));
        }
        doc.paste_text("https://x.io");
        assert_eq!(doc.serialize_text(), "[docs](https://x.io) aqui\n");
        doc.open_find();
        doc.set_find_query("aqui".to_string());
        doc.set_replace_text("ali".to_string());
        assert_eq!(doc.replace_all(18.0), 1);
        doc.perform(Action::Move(Motion::DocumentEnd));
        doc.perform(Action::Edit(Edit::Insert('!')));
        assert!(doc.serialize_text().contains('!'));

        assert!(doc.undo());
        assert_eq!(doc.serialize_text(), "[docs](https://x.io) ali\n");
        assert!(doc.undo());
        assert_eq!(doc.serialize_text(), "[docs](https://x.io) aqui\n");
        assert!(doc.is_dirty());
        assert!(doc.undo());
        assert_eq!(doc.serialize_text(), "docs aqui\n");
        assert!(!doc.is_dirty() && !doc.undo());
        assert!(doc.redo() && doc.is_dirty());
        assert_eq!(doc.serialize_text(), "[docs](https://x.io) aqui\n");
    }

    #[test]
    fn a_file_changed_elsewhere_while_edited_warns_and_loses_nothing() {
        use super::EditorDocument;
        use iced::widget::text_editor::{Action, Edit, Motion};
        let dir = std::env::temp_dir().join(format!("orbit-conflito-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let open = |text: &str| {
            std::fs::write(&path, text).unwrap();
            let mut doc = EditorDocument::from_file(path.clone()).unwrap();
            doc.perform(Action::Edit(Edit::Insert('X')));
            doc
        };

        // Mudanças em linhas diferentes se juntam; salvar já não pergunta nada.
        let mut doc = open("um\ndois\ntres\nquatro\n");
        assert!(!doc.check_conflict());
        std::fs::write(&path, "um\ndois\ntres\nquatro\ncinco\n").unwrap();
        assert!(doc.check_conflict());
        assert!(!doc.check_conflict(), "o aviso só é novo uma vez");
        doc.merge_disk(18.0);
        assert!(doc.conflict_note().is_none() && doc.is_dirty());
        assert_eq!(doc.serialize_text(), "Xum\ndois\ntres\nquatro\ncinco\n");
        doc.save().unwrap();

        // Na mesma linha, não junta e diz por quê. Usar a do disco dá para desfazer.
        let mut doc = open("um\ndois\n");
        std::fs::write(&path, "outro\ndois\n").unwrap();
        assert!(doc.check_conflict());
        doc.merge_disk(18.0);
        assert!(doc.conflict_note().is_some());
        assert_eq!(doc.serialize_text(), "Xum\ndois\n");
        doc.use_disk(18.0);
        assert_eq!(doc.serialize_text(), "outro\ndois\n");
        assert!(!doc.is_dirty() && doc.conflict_note().is_none());
        assert!(doc.undo() && doc.is_dirty());
        assert_eq!(doc.serialize_text(), "Xum\ndois\n");

        // Ficar com a minha vale para a versão avisada; se o arquivo muda de novo, avisa.
        let mut doc = open("um\n");
        std::fs::write(&path, "agente\n").unwrap();
        assert!(doc.check_conflict());
        doc.keep_mine();
        assert!(!doc.check_conflict());
        std::fs::write(&path, "agente de novo\n").unwrap();
        assert!(doc.check_conflict());
        assert!(doc.save().is_err(), "a versão nova ainda não foi avisada");
        doc.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Xum\n");

        // O agente escreveu o mesmo que está aqui: nada a escolher.
        let mut doc = open("um\n");
        std::fs::write(&path, "Xum\n").unwrap();
        assert!(!doc.check_conflict() && !doc.is_dirty());

        // A pasta foi apagada: salvar cria de novo.
        doc.perform(Action::Move(Motion::DocumentEnd));
        doc.perform(Action::Edit(Edit::Insert('!')));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!doc.check_conflict() && doc.is_missing());
        doc.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Xum!\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_page_is_one_screen_and_not_the_whole_file() {
        use super::EditorDocument;
        let text: String = (0..200).map(|i| format!("{i}\n")).collect();
        let mut doc = EditorDocument::from_raw(std::path::PathBuf::from("a.txt"), &text);
        doc.viewport_h = 400.0;
        doc.move_page(true, false, 20.0);
        doc.move_page(true, true, 20.0);
        assert_eq!(doc.cursor_position().0, 38);
        assert_eq!(doc.content.selection().map(|s| s.lines().count()), Some(19));
        doc.move_page(false, true, 20.0);
        assert_eq!(doc.cursor_position().0, 19);
    }

    #[test]
    fn finds_case_insensitive_and_sensitive_matches_and_wraps_navigation() {
        let lines = vec!["Alpha beta alpha", "ALPHA gamma", "delta"];
        let ci = find_text_matches(&lines, "alpha", false);
        assert_eq!(
            ci,
            vec![
                SearchMatch {
                    line: 0,
                    col_char: 0,
                    len_chars: 5,
                },
                SearchMatch {
                    line: 0,
                    col_char: 11,
                    len_chars: 5,
                },
                SearchMatch {
                    line: 1,
                    col_char: 0,
                    len_chars: 5,
                },
            ]
        );

        let cs = find_text_matches(&lines, "alpha", true);
        assert_eq!(
            cs,
            vec![SearchMatch {
                line: 0,
                col_char: 11,
                len_chars: 5,
            }]
        );

        let mut doc =
            EditorDocument::from_raw(PathBuf::from("test.rs"), "alpha one\nbeta\nalpha two\n");
        doc.open_find();
        doc.set_find_query("alpha".to_string());
        assert_eq!(doc.find_matches.len(), 2);
        assert_eq!(doc.find_current, Some(0));
        assert_eq!(doc.match_lines(), vec![0, 2]);

        let off1 = doc.select_next_match(18.0).expect("second match");
        assert_eq!(doc.find_current, Some(1));
        assert_eq!(doc.highlight_line, Some(2));
        assert_eq!(doc.content.selection().as_deref(), Some("alpha"));
        assert_eq!(off1.y, 0.0);

        // Wrap around to index 0
        doc.select_next_match(18.0).expect("wrap forward");
        assert_eq!(doc.find_current, Some(0));
        assert_eq!(doc.highlight_line, Some(0));

        // Wrap backward to index 1
        doc.select_prev_match(18.0).expect("wrap backward");
        assert_eq!(doc.find_current, Some(1));
    }

    #[test]
    fn keeps_cursor_line_inside_viewport_with_minimal_scroll() {
        // Unknown viewport: never scroll.
        assert_eq!(cursor_scroll_adjustment(50, 20.0, 10.0, 0.0, 0.0), None);
        // Line 5 (y=110..130) fits in a 0..400 viewport.
        assert_eq!(cursor_scroll_adjustment(5, 20.0, 10.0, 0.0, 400.0), None);
        // Line 30 (y=610..630) below a 0..400 viewport: scroll so it is visible + 1 line.
        let down = cursor_scroll_adjustment(30, 20.0, 10.0, 0.0, 400.0).unwrap();
        assert!((down.y - 250.0).abs() < f32::EPSILON);
        // Line 2 (y=50) above a 300..700 viewport: scroll up with 1 line of context.
        let up = cursor_scroll_adjustment(2, 20.0, 10.0, 300.0, 400.0).unwrap();
        assert!((up.y - 30.0).abs() < f32::EPSILON);
        // First line never produces a negative offset.
        let first = cursor_scroll_adjustment(0, 20.0, 10.0, 100.0, 400.0).unwrap();
        assert!(first.y >= 0.0);
    }

    #[test]
    fn parses_terminal_path_line_col_tokens_across_compiler_formats() {
        // rustc / cargo format
        let rustc_line = "  --> apps/orbit/src/app.rs:142:9";
        let col = rustc_line.find("orbit").unwrap();
        assert_eq!(
            extract_path_link_at_col(rustc_line, col),
            Some(ParsedPathLink {
                raw_path: "apps/orbit/src/app.rs".to_string(),
                line: Some(142),
                col: Some(9),
            })
        );

        // Simple path:line
        assert_eq!(
            parse_path_link_token("src/main.rs:42"),
            Some(ParsedPathLink {
                raw_path: "src/main.rs".to_string(),
                line: Some(42),
                col: None,
            })
        );

        // Quoted path with trailing punctuation
        assert_eq!(
            parse_path_link_token("(\"crates/orbit-core/src/lib.rs:10:3\",)"),
            Some(ParsedPathLink {
                raw_path: "crates/orbit-core/src/lib.rs".to_string(),
                line: Some(10),
                col: Some(3),
            })
        );

        // MSVC / TypeScript parenthesis format
        assert_eq!(
            parse_path_link_token("src/index.ts(88,12)"),
            Some(ParsedPathLink {
                raw_path: "src/index.ts".to_string(),
                line: Some(88),
                col: Some(12),
            })
        );

        // Windows drive letter path with line number
        assert_eq!(
            parse_path_link_token(r"C:\dev\orbit\main.rs:25:4"),
            Some(ParsedPathLink {
                raw_path: r"C:\dev\orbit\main.rs".to_string(),
                line: Some(25),
                col: Some(4),
            })
        );

        // URLs and whitespace are ignored
        assert_eq!(parse_path_link_token("https://example.com:8080/a"), None);
        assert_eq!(extract_path_link_at_col("   ", 1), None);
    }

    #[test]
    fn scans_workspace_respecting_gitignore_and_filters_fuzzy_with_line_suffix() {
        let dir = temp_dir("workspace-scan");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();

        fs::write(dir.join(".gitignore"), "ignored.log\n").unwrap();
        fs::write(dir.join("ignored.log"), "secret").unwrap();
        fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        fs::write(dir.join("target/debug/orbit"), "bin").unwrap();
        fs::write(dir.join("node_modules/pkg/index.js"), "js").unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();

        let files = scan_workspace_files(&dir);
        let rels: Vec<&str> = files.iter().map(|f| f.rel_path.as_str()).collect();
        assert!(rels.contains(&"Cargo.toml"));
        assert!(rels.contains(&"src/main.rs"));
        assert!(
            !rels.contains(&"ignored.log"),
            "gitignore must be respected"
        );
        assert!(!rels.iter().any(|p| p.starts_with(".git/")));
        assert!(!rels.iter().any(|p| p.starts_with("target/")));
        assert!(!rels.iter().any(|p| p.starts_with("node_modules/")));

        let mut finder = FileFinder::new();
        finder.open_for_root(dir.clone());
        finder.set_indexed_files(&dir, files);
        finder.set_query("main.rs:12".to_string());
        let (target_path, target_line) = finder.selected_target().expect("matched main.rs");
        assert_eq!(target_path, dir.join("src/main.rs"));
        assert_eq!(target_line, Some(12));

        // Direct workspace-relative resolution (used by Ctrl+K palette)
        let (resolved, display, line) =
            resolve_workspace_file_query("src/main.rs:7", &dir).expect("resolve relative");
        assert_eq!(resolved, dir.join("src/main.rs"));
        assert_eq!(display, "src/main.rs");
        assert_eq!(line, Some(7));

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod saved_text_tests {
    use super::*;

    #[test]
    fn saving_returns_the_previously_saved_text() {
        let dir = std::env::temp_dir().join(format!("orbit-saved-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let mut doc = EditorDocument::from_virtual("out".to_string(), "one\n");
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('!')));
        let before = doc.save_as(path.clone()).unwrap();
        assert_eq!(before, "one\n");
        assert_eq!(doc.saved_text(), "!one\n");
        doc.perform(text_editor::Action::Edit(text_editor::Edit::Insert('?')));
        assert_eq!(doc.save().unwrap(), "!one\n");
        assert_eq!(doc.saved_text(), "!?one\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
