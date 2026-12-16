//! Compositor de prompt multilinha para o terminal (Ctrl+Shift+I).
//!
//! Overlay ancorado no painel do terminal: o texto fica num `text_editor` e so vai ao PTY
//! quando o usuario confirma (Ctrl+Enter), numa unica escrita. O rascunho de cada sessao
//! (painel) vive em memoria e sobrevive a Esc, troca de aba e reabertura.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use iced::widget::text_editor;
use orbit_core::SessionId;
use orbit_term::{encode_paste, TermMode};

use crate::bang_command::{self, ComposerInput, LocalOutput, LocalRun};

pub struct ComposerState {
    /// Sessao cujo compositor esta aberto (o overlay so aparece se for a sessao ativa).
    open: Option<SessionId>,
    pub content: text_editor::Content,
    drafts: HashMap<SessionId, String>,
    /// Arquivos do workspace (caminhos relativos com `/`), coletados ao abrir.
    files: Vec<String>,
    suggestions: Vec<String>,
    active: usize,
    /// Esc fecha so a lista; ela volta na proxima edicao.
    dismissed: bool,
    /// Pasta dos rascunhos em disco (`<id da sessao>.txt`); `None` desliga a persistencia.
    drafts_dir: Option<PathBuf>,
    /// Comandos `!` de cada sessao de agente, cuja saida vai na proxima mensagem.
    local_runs: HashMap<SessionId, Vec<LocalRun>>,
    next_run_id: u64,
    /// Modo Vim (só usado quando a opção está ligada); volta à inserção ao abrir.
    pub vim: crate::composer_vim::VimState,
}

/// Envio do compositor de uma sessao de agente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSubmission {
    /// Bytes para o PTY do agente (mensagem, com o contexto dos comandos locais).
    Pty(SessionId, Vec<u8>),
    /// Comando `!` para rodar localmente: (sessao, id da execucao, comando).
    Local(SessionId, u64, String),
}

pub const MAX_SUGGESTIONS: usize = 6;
const MAX_SCAN_ENTRIES: usize = 5000;
const MAX_FILES: usize = 200;
const SKIP_DIRS: [&str; 6] = [".git", "target", "node_modules", ".venv", "dist", "build"];

impl Default for ComposerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ComposerState {
    pub fn new() -> Self {
        Self {
            open: None,
            content: text_editor::Content::new(),
            drafts: HashMap::new(),
            files: Vec::new(),
            suggestions: Vec::new(),
            active: 0,
            dismissed: false,
            drafts_dir: None,
            local_runs: HashMap::new(),
            next_run_id: 0,
            vim: crate::composer_vim::VimState::default(),
        }
    }

    /// Liga a persistencia dos rascunhos em `dir` (criada sob demanda).
    pub fn with_drafts_dir(mut self, dir: PathBuf) -> Self {
        self.drafts_dir = Some(dir);
        self
    }

    fn draft_path(&self, session: SessionId) -> Option<PathBuf> {
        self.drafts_dir
            .as_ref()
            .map(|d| d.join(format!("{session}.txt")))
    }

    fn write_draft(&self, session: SessionId, text: &str) {
        let Some(path) = self.draft_path(session) else {
            return;
        };
        if text.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    fn read_draft(&self, session: SessionId) -> Option<String> {
        let text = std::fs::read_to_string(self.draft_path(session)?).ok()?;
        (!text.is_empty()).then_some(text)
    }

    /// Insere texto no cursor (colagem).
    pub fn insert_text(&mut self, text: &str) {
        self.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            text.to_string().into(),
        )));
    }

    /// Insere o caminho de uma imagem colada, entre aspas, seguido de espaco.
    pub fn insert_image_path(&mut self, path: &Path) {
        self.insert_text(&format!("{} ", quote_path(path)));
    }

    /// Carrega a lista de arquivos de `root` (chamar ao abrir o compositor).
    pub fn load_files(&mut self, root: &Path) {
        self.files = collect_files(root);
        self.refresh_suggestions();
    }

    pub fn suggestions(&self) -> &[String] {
        if self.dismissed {
            &[]
        } else {
            &self.suggestions
        }
    }

    pub fn active_suggestion(&self) -> usize {
        self.active
    }

    pub fn list_open(&self) -> bool {
        !self.suggestions().is_empty()
    }

    pub fn suggestion_next(&mut self) {
        let n = self.suggestions.len();
        if n > 0 {
            self.active = (self.active + 1) % n;
        }
    }

    pub fn suggestion_prev(&mut self) {
        let n = self.suggestions.len();
        if n > 0 {
            self.active = (self.active + n - 1) % n;
        }
    }

    pub fn dismiss_suggestions(&mut self) {
        self.dismissed = true;
    }

    /// Insere o caminho escolhido no lugar do token (mantendo o `@`) e fecha a lista.
    pub fn accept_suggestion(&mut self) {
        if !self.list_open() {
            return;
        }
        let Some(path) = self.suggestions.get(self.active).cloned() else {
            return;
        };
        let (line, col) = self.content.cursor_position();
        let line_text = self
            .content
            .line(line)
            .map(|l| l.to_string())
            .unwrap_or_default();
        let Some(token) = at_token(&line_text, col) else {
            return;
        };
        for _ in 0..token.chars().count() {
            self.perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
        }
        self.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            format!("{path} ").into(),
        )));
        self.dismissed = true;
        self.suggestions.clear();
    }

    fn refresh_suggestions(&mut self) {
        let (line, col) = self.content.cursor_position();
        let token = self
            .content
            .line(line)
            .and_then(|l| at_token(&l, col).map(str::to_string));
        self.suggestions = match token {
            Some(t) => filter_files(&self.files, &t, MAX_SUGGESTIONS),
            None => Vec::new(),
        };
        if self.active >= self.suggestions.len() {
            self.active = 0;
        }
    }

    pub fn open_session(&self) -> Option<SessionId> {
        self.open
    }

    pub fn is_open_for(&self, session: SessionId) -> bool {
        self.open == Some(session)
    }

    /// Abre o compositor para `session`, restaurando o rascunho dela (se houver).
    /// O rascunho da sessao que estava aberta antes e preservado.
    pub fn open(&mut self, session: SessionId) {
        self.stash();
        let draft = self
            .drafts
            .get(&session)
            .cloned()
            .or_else(|| self.read_draft(session))
            .unwrap_or_default();
        self.content = text_editor::Content::with_text(&draft);
        self.content
            .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.open = Some(session);
        self.files.clear();
        self.suggestions.clear();
        self.active = 0;
        self.dismissed = false;
        self.vim = crate::composer_vim::VimState::default();
    }

    /// Fecha mantendo o rascunho (Esc).
    pub fn close(&mut self) {
        self.stash();
        self.open = None;
        self.content = text_editor::Content::new();
        self.suggestions.clear();
    }

    pub fn perform(&mut self, action: text_editor::Action) {
        let edit = action.is_edit();
        self.content.perform(action);
        if edit {
            self.stash();
            self.dismissed = false;
        }
        self.refresh_suggestions();
    }

    #[cfg(test)]
    /// Rascunho atual de `session` (o texto vivo, se estiver aberta).
    pub fn draft(&self, session: SessionId) -> String {
        if self.is_open_for(session) {
            return trim_text(&self.content.text());
        }
        self.drafts.get(&session).cloned().unwrap_or_default()
    }

    /// Descarta o rascunho de uma sessao encerrada.
    pub fn forget(&mut self, session: SessionId) {
        self.local_runs.remove(&session);
        self.drafts.remove(&session);
        self.write_draft(session, "");
        if self.open == Some(session) {
            self.open = None;
            self.content = text_editor::Content::new();
        }
    }

    /// Confirma o envio: devolve (sessao, bytes para o PTY) e limpa o rascunho.
    /// `None` quando nao ha nada para enviar.
    pub fn take_submission(&mut self, mode: TermMode) -> Option<(SessionId, Vec<u8>)> {
        let session = self.open?;
        let text = trim_text(&self.content.text());
        if text.trim().is_empty() {
            return None;
        }
        self.clear_draft(session);
        self.open = None;
        Some((session, submission_bytes(&text, mode)))
    }

    fn clear_draft(&mut self, session: SessionId) {
        self.drafts.remove(&session);
        self.write_draft(session, "");
        self.content = text_editor::Content::new();
    }

    /// Envio numa sessao de agente: `!cmd` vira execucao local (o compositor fica aberto para
    /// ver a saida); qualquer outra mensagem leva antes a saida dos comandos ja terminados.
    pub fn take_agent_submission(&mut self, mode: TermMode) -> Option<AgentSubmission> {
        let session = self.open?;
        let text = trim_text(&self.content.text());
        if text.trim().is_empty() {
            return None;
        }
        match bang_command::parse_composer_input(&text) {
            ComposerInput::Empty => None,
            ComposerInput::Local(command) => {
                self.clear_draft(session);
                self.next_run_id += 1;
                let id = self.next_run_id;
                self.local_runs
                    .entry(session)
                    .or_default()
                    .push(LocalRun::new(id, command.clone()));
                Some(AgentSubmission::Local(session, id, command))
            }
            ComposerInput::Message(message) => {
                let runs = self.local_runs.remove(&session).unwrap_or_default();
                let (done, running): (Vec<_>, Vec<_>) = runs.into_iter().partition(|r| !r.running);
                if !running.is_empty() {
                    self.local_runs.insert(session, running);
                }
                let full = bang_command::message_with_context(&done, &message);
                self.clear_draft(session);
                self.open = None;
                Some(AgentSubmission::Pty(session, submission_bytes(&full, mode)))
            }
        }
    }

    /// Comandos `!` pendentes de `session` (rodando ou aguardando a proxima mensagem).
    pub fn local_runs(&self, session: SessionId) -> &[LocalRun] {
        self.local_runs.get(&session).map_or(&[], Vec::as_slice)
    }

    /// Guarda o resultado de um comando `!`. Ignora execucoes ja removidas.
    pub fn finish_local(&mut self, session: SessionId, id: u64, result: LocalOutput) {
        if let Some(run) = self
            .local_runs
            .get_mut(&session)
            .and_then(|runs| runs.iter_mut().find(|r| r.id == id))
        {
            run.output = result.output;
            run.exit_code = result.exit_code;
            run.timed_out = result.timed_out;
            run.running = false;
        }
    }

    /// Tira um comando `!` do contexto da proxima mensagem.
    pub fn remove_local(&mut self, session: SessionId, id: u64) {
        if let Some(runs) = self.local_runs.get_mut(&session) {
            runs.retain(|r| r.id != id);
            if runs.is_empty() {
                self.local_runs.remove(&session);
            }
        }
    }

    fn stash(&mut self) {
        let Some(session) = self.open else {
            return;
        };
        let text = trim_text(&self.content.text());
        self.write_draft(session, &text);
        if text.is_empty() {
            self.drafts.remove(&session);
        } else {
            self.drafts.insert(session, text);
        }
    }
}

/// Caminho entre aspas duplas para inserir no prompt.
pub fn quote_path(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// Grava RGBA como PNG num arquivo novo (nome unico) em `dir`.
pub fn save_png(width: u32, height: u32, rgba: Vec<u8>, dir: &Path) -> Option<PathBuf> {
    let img = image::RgbaImage::from_raw(width, height, rgba)?;
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("orbit-paste-{}.png", uuid::Uuid::new_v4()));
    img.save_with_format(&path, image::ImageFormat::Png).ok()?;
    Some(path)
}

/// Imagem da area de transferencia (se houver) gravada como PNG no temp do sistema.
pub fn clipboard_image_to_temp() -> Option<PathBuf> {
    let img = arboard::Clipboard::new().ok()?.get_image().ok()?;
    save_png(
        u32::try_from(img.width).ok()?,
        u32::try_from(img.height).ok()?,
        img.bytes.into_owned(),
        &std::env::temp_dir(),
    )
}

/// Token `@...` em edicao ate o cursor (`col` em bytes): `@` no inicio da linha ou apos
/// espaco, seguido de caracteres sem espaco nem `@`. Devolve o texto depois do `@`.
pub fn at_token(line: &str, col: usize) -> Option<&str> {
    let mut end = col.min(line.len());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let before = &line[..end];
    let start = before.rfind(|c: char| c.is_whitespace() || c == '@')?;
    if !before[start..].starts_with('@') {
        return None;
    }
    let preceded_ok = start == 0 || before[..start].ends_with(char::is_whitespace);
    preceded_ok.then(|| &before[start + 1..])
}

/// Ate `limit` caminhos que contem `query` (case-insensitive); nome do arquivo primeiro,
/// depois caminho mais curto, depois alfabetico.
pub fn filter_files(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let q = query.to_lowercase();
    let mut hits: Vec<(bool, &String)> = files
        .iter()
        .filter_map(|f| {
            let lower = f.to_lowercase();
            if !lower.contains(&q) {
                return None;
            }
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            Some((name.contains(&q), f))
        })
        .collect();
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.len().cmp(&b.1.len()))
            .then(a.1.cmp(b.1))
    });
    hits.into_iter()
        .take(limit)
        .map(|(_, f)| f.clone())
        .collect()
}

/// Percorre `root` (largura primeiro) sem descer em pastas ignoradas, com limites de
/// entradas visitadas e de arquivos devolvidos.
pub fn collect_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    let mut queue: VecDeque<PathBuf> = VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            seen += 1;
            if seen > MAX_SCAN_ENTRIES || out.len() >= MAX_FILES {
                return out;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if kind.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    queue.push_back(entry.path());
                }
            } else if kind.is_file() {
                if let Ok(rel) = entry.path().strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    out
}

/// `text_editor::Content::text` acrescenta um `\n` final; remove-o sem mexer no resto.
fn trim_text(text: &str) -> String {
    text.strip_suffix('\n').unwrap_or(text).to_string()
}

/// Bytes enviados ao PTY: o prompt como colagem (bracketed quando o modo pede) seguido de
/// um unico Enter, numa unica escrita.
pub fn submission_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    let body = text.trim_end_matches(['\n', '\r', ' ', '\t']);
    let mut bytes = encode_paste(body, mode);
    bytes.push(b'\r');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn twenty_lines() -> String {
        (1..=20)
            .map(|i| format!("linha {i}: reunião, ação, não, coração"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn count(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .filter(|w| *w == needle)
            .count()
    }

    #[test]
    fn bracketed_submission_is_one_paste_plus_one_enter() {
        let text = twenty_lines();
        let bytes = submission_bytes(&text, TermMode::BRACKETED_PASTE);
        assert!(bytes.starts_with(b"\x1b[200~"));
        assert!(bytes.ends_with(b"\x1b[201~\r"));
        assert_eq!(count(&bytes, b"\x1b[200~"), 1);
        assert_eq!(count(&bytes, b"\x1b[201~"), 1);
        // Unico Enter fora da colagem: o final.
        let end = bytes.len() - 1;
        let marker = bytes.windows(6).rposition(|w| w == b"\x1b[201~").unwrap();
        assert_eq!(marker + 6, end);
        // Dentro da colagem, um separador por quebra de linha (19), nenhum extra.
        let inner = &bytes[6..marker];
        assert_eq!(inner.iter().filter(|b| **b == b'\r').count(), 19);
        assert!(!inner.windows(2).any(|w| w == b"\r\r"));
        let decoded = String::from_utf8(inner.to_vec()).unwrap();
        assert_eq!(decoded.replace('\r', "\n"), text);
        assert!(decoded.contains("reunião") && decoded.contains("coração"));
    }

    #[test]
    fn trailing_newlines_do_not_add_enters() {
        let bytes = submission_bytes("oi\n\n", TermMode::BRACKETED_PASTE);
        assert_eq!(bytes, b"\x1b[200~oi\x1b[201~\r".to_vec());
        let plain = submission_bytes("oi", TermMode::empty());
        assert_eq!(plain, b"oi\r".to_vec());
    }

    #[test]
    fn paste_end_marker_is_stripped() {
        let bytes = submission_bytes("a\x1b[201~b", TermMode::BRACKETED_PASTE);
        assert_eq!(count(&bytes, b"\x1b[201~"), 1);
    }

    #[test]
    fn draft_survives_esc_and_tab_switch_per_session() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut c = ComposerState::new();

        c.open(a);
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "rascunho A\nsegunda".to_string().into(),
        )));
        c.close(); // Esc
        assert_eq!(c.open_session(), None);
        assert_eq!(c.draft(a), "rascunho A\nsegunda");

        // Outra aba tem rascunho proprio e comeca vazio.
        c.open(b);
        assert_eq!(c.content.text().trim(), "");
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "so B".to_string().into(),
        )));
        // Trocar direto de A para B sem Esc tambem preserva.
        c.open(a);
        assert_eq!(trim_text(&c.content.text()), "rascunho A\nsegunda");
        assert_eq!(c.draft(b), "so B");
    }

    #[test]
    fn at_token_extraction() {
        assert_eq!(at_token("revise @apps/or", 15), Some("apps/or"));
        assert_eq!(at_token("@app", 4), Some("app"));
        assert_eq!(at_token("revise @", 8), Some(""));
        assert_eq!(at_token("revise apps", 11), None);
        assert_eq!(at_token("mail a@b.com", 12), None);
        assert_eq!(at_token("revise @apps e", 14), None);
        assert_eq!(at_token("@a@b", 4), None);
        assert_eq!(at_token("x @abc", 4), Some("a"));
    }

    #[test]
    fn filter_orders_name_match_then_short_then_alpha() {
        let files: Vec<String> = [
            "apps/orbit/src/app.rs",
            "app.rs",
            "docs/app-notes/readme.md",
            "apps/zeta.rs",
            "apps/alpha.rs",
            "other/x.txt",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let r = filter_files(&files, "APP", 6);
        assert_eq!(
            r,
            vec![
                "app.rs",
                "apps/orbit/src/app.rs",
                "apps/zeta.rs",
                "apps/alpha.rs",
                "docs/app-notes/readme.md"
            ]
        );
        assert_eq!(filter_files(&files, "app", 2).len(), 2);
        assert!(filter_files(&files, "zzz", 6).is_empty());
    }

    #[test]
    fn accept_replaces_token_keeping_at() {
        let mut c = ComposerState::new();
        c.open(Uuid::new_v4());
        c.files = vec!["apps/orbit/src/app.rs".into(), "README.md".into()];
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "revise @apps/or".to_string().into(),
        )));
        assert_eq!(c.suggestions(), ["apps/orbit/src/app.rs"]);
        c.accept_suggestion();
        assert_eq!(
            trim_text(&c.content.text()),
            "revise @apps/orbit/src/app.rs "
        );
        assert!(!c.list_open());
    }

    #[test]
    fn list_hidden_without_token_and_esc_dismisses_until_edit() {
        let mut c = ComposerState::new();
        c.open(Uuid::new_v4());
        c.files = vec!["a/bar.rs".into()];
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "sem token".to_string().into(),
        )));
        assert!(!c.list_open());
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            " @b".to_string().into(),
        )));
        assert!(c.list_open());
        c.dismiss_suggestions();
        assert!(!c.list_open());
        // Nova edicao reabre a lista quando ainda ha resultado.
        c.perform(text_editor::Action::Edit(text_editor::Edit::Insert('a')));
        assert!(c.list_open());
    }

    #[test]
    fn navigation_wraps() {
        let mut c = ComposerState::new();
        c.open(Uuid::new_v4());
        c.files = vec!["x1.rs".into(), "x2.rs".into()];
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "@x".to_string().into(),
        )));
        assert_eq!(c.active_suggestion(), 0);
        c.suggestion_prev();
        assert_eq!(c.active_suggestion(), 1);
        c.suggestion_next();
        assert_eq!(c.active_suggestion(), 0);
    }

    #[test]
    fn collect_skips_ignored_dirs() {
        let base = std::env::temp_dir().join(format!("orbit-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::create_dir_all(base.join("target")).unwrap();
        std::fs::create_dir_all(base.join("node_modules/x")).unwrap();
        std::fs::write(base.join("src/a.rs"), "").unwrap();
        std::fs::write(base.join("target/b.rs"), "").unwrap();
        std::fs::write(base.join("node_modules/x/c.js"), "").unwrap();
        std::fs::write(base.join("top.md"), "").unwrap();
        let mut f = collect_files(&base);
        f.sort();
        assert_eq!(f, vec!["src/a.rs", "top.md"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn submit_clears_draft_and_closes() {
        let a = Uuid::new_v4();
        let mut c = ComposerState::new();
        assert!(c.take_submission(TermMode::empty()).is_none());
        c.open(a);
        assert!(c.take_submission(TermMode::empty()).is_none());
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            "x\ny".to_string().into(),
        )));
        let (sid, bytes) = c.take_submission(TermMode::BRACKETED_PASTE).unwrap();
        assert_eq!(sid, a);
        assert_eq!(bytes, b"\x1b[200~x\ry\x1b[201~\r".to_vec());
        assert_eq!(c.open_session(), None);
        assert_eq!(c.draft(a), "");
    }
    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("orbit-composer-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pasted_image_inserts_quoted_absolute_path() {
        let dir = tmp_dir("img");
        let path = save_png(2, 2, vec![255; 16], &dir).expect("png");
        assert!(path.is_absolute());
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("png"));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"\x89PNG");
        let other = save_png(2, 2, vec![0; 16], &dir).unwrap();
        assert_ne!(path, other, "nome unico");

        let mut c = ComposerState::new();
        c.open(Uuid::new_v4());
        c.insert_text("veja ");
        c.insert_image_path(&path);
        assert_eq!(
            c.content.text().trim_end(),
            format!("veja \"{}\"", path.display())
        );
        assert!(
            save_png(3, 3, vec![0; 4], &dir).is_none(),
            "buffer invalido"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pasted_plain_text_is_not_turned_into_a_path() {
        let mut c = ComposerState::new();
        c.open(Uuid::new_v4());
        c.insert_text("/tmp/x.png e texto\ncom linhas");
        assert_eq!(
            c.content.text().trim_end(),
            "/tmp/x.png e texto\ncom linhas"
        );
        assert!(!c.content.text().contains('"'));
    }

    #[test]
    fn draft_persists_to_disk_and_reloads() {
        let dir = tmp_dir("draft");
        let sid = Uuid::new_v4();
        let mut a = ComposerState::new().with_drafts_dir(dir.clone());
        a.open(sid);
        a.insert_text("rascunho\nmultilinha");
        let file = dir.join(format!("{sid}.txt"));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "rascunho\nmultilinha"
        );

        // Nova execucao: estado vazio em memoria, le do disco.
        let mut b = ComposerState::new().with_drafts_dir(dir.clone());
        b.open(sid);
        assert_eq!(b.draft(sid), "rascunho\nmultilinha");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn draft_file_is_removed_after_send_and_when_emptied() {
        let dir = tmp_dir("send");
        let sid = Uuid::new_v4();
        let file = dir.join(format!("{sid}.txt"));
        let mut c = ComposerState::new().with_drafts_dir(dir.clone());
        c.open(sid);
        c.insert_text("enviar");
        assert!(file.exists());
        assert!(c.take_submission(TermMode::empty()).is_some());
        assert!(!file.exists(), "enviado limpa o disco");

        c.open(sid);
        c.insert_text("x");
        assert!(file.exists());
        c.perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
        assert!(!file.exists(), "rascunho vazio some do disco");

        c.insert_text("y");
        c.close();
        assert!(file.exists(), "Esc mantem o rascunho");
        c.forget(sid);
        assert!(!file.exists(), "sessao encerrada limpa o disco");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bang_runs_locally_and_its_output_rides_on_the_next_message() {
        let mut c = ComposerState::new();
        let sid = Uuid::new_v4();
        c.open(sid);
        c.insert_text("!git status");
        let Some(AgentSubmission::Local(s, id, cmd)) = c.take_agent_submission(TermMode::empty())
        else {
            panic!("esperava comando local");
        };
        assert_eq!((s, cmd.as_str()), (sid, "git status"));
        // O compositor continua aberto e vazio, com a execucao pendente.
        assert!(c.is_open_for(sid));
        assert_eq!(c.draft(sid), "");
        assert!(c.local_runs(sid)[0].running);
        c.finish_local(
            sid,
            id,
            LocalOutput {
                output: "On branch main".into(),
                exit_code: Some(0),
                timed_out: false,
            },
        );
        c.insert_text("o que mudou?");
        let Some(AgentSubmission::Pty(_, bytes)) = c.take_agent_submission(TermMode::empty())
        else {
            panic!("esperava mensagem");
        };
        let sent = String::from_utf8(bytes).unwrap();
        assert!(sent.starts_with("Saída do comando local `git status` (exit 0):"));
        assert!(sent.contains("On branch main"));
        assert!(sent.trim_end().ends_with("o que mudou?"));
        // O contexto vai uma vez so.
        assert!(c.local_runs(sid).is_empty());
        assert!(!c.is_open_for(sid));
    }

    #[test]
    fn escaped_bang_goes_to_the_agent_and_empty_bang_does_nothing() {
        let mut c = ComposerState::new();
        let sid = Uuid::new_v4();
        c.open(sid);
        c.insert_text("!");
        assert_eq!(c.take_agent_submission(TermMode::empty()), None);
        assert_eq!(c.draft(sid), "!");
        c.content = text_editor::Content::with_text("\\!lista");
        let Some(AgentSubmission::Pty(_, bytes)) = c.take_agent_submission(TermMode::empty())
        else {
            panic!("esperava mensagem");
        };
        assert_eq!(bytes, b"!lista\r");
    }

    #[test]
    fn running_commands_wait_for_a_later_message_and_can_be_removed() {
        let mut c = ComposerState::new();
        let sid = Uuid::new_v4();
        c.open(sid);
        c.insert_text("!sleep 10");
        let Some(AgentSubmission::Local(_, id, _)) = c.take_agent_submission(TermMode::empty())
        else {
            panic!("esperava comando local");
        };
        c.insert_text("oi");
        let Some(AgentSubmission::Pty(_, bytes)) = c.take_agent_submission(TermMode::empty())
        else {
            panic!("esperava mensagem");
        };
        assert_eq!(bytes, b"oi\r");
        assert_eq!(c.local_runs(sid).len(), 1);
        c.remove_local(sid, id);
        assert!(c.local_runs(sid).is_empty());
        // Resultado de uma execucao removida e ignorado.
        c.finish_local(
            sid,
            id,
            LocalOutput {
                output: String::new(),
                exit_code: Some(0),
                timed_out: false,
            },
        );
        assert!(c.local_runs(sid).is_empty());
    }
}
