//! Busca global do workspace (Ctrl+Shift+F): conteúdo e nomes de arquivos, notas dos vaults
//! e histórico de blocos (comandos e saída), com os resultados agrupados.
//!
//! A busca em arquivos roda numa thread própria a cada mudança na busca. Cada pedido tem uma
//! geração; pedidos antigos param no próximo arquivo e respostas atrasadas são descartadas.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_input, Column,
};
use iced::{event, Alignment, Element, Event, Font, Length, Task};
use ignore::WalkBuilder;
use orbit_core::notes::VaultIndex;
use orbit_core::{BlockId, CommandBlock, SessionId};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

const INPUT_ID: &str = "orbit-global-search";
/// Ocorrências em arquivos antes de parar a busca.
pub const MAX_FILE_HITS: usize = 200;
/// Arquivos lidos por busca.
pub const MAX_FILES_SCANNED: usize = 20_000;
/// Arquivos maiores que isso ficam de fora.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Linhas mostradas por grupo.
pub const MAX_ROWS_PER_GROUP: usize = 40;
/// Busca em arquivos só a partir deste tamanho de consulta.
pub const MIN_FILE_QUERY: usize = 2;
const SNIPPET_CHARS: usize = 160;
const SKIP_DIRS: [&str; 6] = [".git", "target", "node_modules", ".venv", "dist", "build"];

/// Ocorrência num arquivo; `line` é `None` quando só o nome bateu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHit {
    pub path: PathBuf,
    pub rel: String,
    pub line: Option<usize>,
    pub snippet: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileResults {
    pub hits: Vec<FileHit>,
    /// A busca parou num limite antes de ler tudo.
    pub truncated: bool,
}

/// Bloco de uma sessão do workspace, copiado ao abrir a busca.
#[derive(Debug, Clone)]
pub struct BlockDoc {
    pub session: SessionId,
    pub block: BlockId,
    pub tab: String,
    pub command: String,
    pub output: String,
}

impl BlockDoc {
    pub fn from_block(session: SessionId, tab: &str, block: &CommandBlock) -> Self {
        Self {
            session,
            block: block.id,
            tab: tab.to_string(),
            command: block.command.trim().to_string(),
            output: block.output.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteHit {
    pub path: PathBuf,
    pub title: String,
    pub rel: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockHit {
    pub session: SessionId,
    pub block: BlockId,
    pub tab: String,
    pub command: String,
    /// Linha da saída que bateu, se a busca não estava no comando.
    pub snippet: Option<String>,
}

fn snippet(line: &str) -> String {
    let t = line.trim();
    if t.chars().count() <= SNIPPET_CHARS {
        t.to_string()
    } else {
        let cut: String = t.chars().take(SNIPPET_CHARS).collect();
        format!("{cut}…")
    }
}

/// Procura `query` (sem diferenciar maiúsculas) nos nomes e no conteúdo dos arquivos de `root`,
/// respeitando o `.gitignore`. Para cedo se `still_wanted` responder `false`.
pub fn search_files(
    root: &Path,
    query: &str,
    still_wanted: &dyn Fn() -> bool,
) -> Option<FileResults> {
    let needle = query.trim().to_lowercase();
    let mut out = FileResults::default();
    if needle.chars().count() < MIN_FILE_QUERY {
        return Some(out);
    }
    let mut name_hits = Vec::new();
    let mut scanned = 0usize;
    let walker = WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        .parents(true)
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
        })
        .build();
    for entry in walker.flatten() {
        if !still_wanted() {
            return None;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        scanned += 1;
        if scanned > MAX_FILES_SCANNED || out.hits.len() >= MAX_FILE_HITS {
            out.truncated = true;
            break;
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.to_lowercase().contains(&needle) {
            name_hits.push(FileHit {
                path: path.to_path_buf(),
                rel: rel.clone(),
                line: None,
                snippet: String::new(),
            });
        }
        if entry.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes[..bytes.len().min(8192)].contains(&0) {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes);
        for (idx, line) in content.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                out.hits.push(FileHit {
                    path: path.to_path_buf(),
                    rel: rel.clone(),
                    line: Some(idx + 1),
                    snippet: snippet(line),
                });
                if out.hits.len() >= MAX_FILE_HITS {
                    out.truncated = true;
                    break;
                }
            }
        }
    }
    name_hits.extend(out.hits);
    out.hits = name_hits;
    Some(out)
}

/// Notas cujo título, caminho, tags ou texto contêm a busca.
pub fn search_notes(index: &VaultIndex, query: &str) -> Vec<NoteHit> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    index
        .search(query, None)
        .into_iter()
        .map(|n| NoteHit {
            path: n.path.clone(),
            title: n.title.clone(),
            rel: n.relative_path.clone(),
        })
        .collect()
}

/// Blocos cujo comando ou saída contêm a busca, do mais novo para o mais antigo da lista.
pub fn search_blocks(blocks: &[BlockDoc], query: &str) -> Vec<BlockHit> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for doc in blocks.iter().rev() {
        let in_command = doc.command.to_lowercase().contains(&needle);
        let line = if in_command {
            None
        } else {
            doc.output
                .lines()
                .find(|l| l.to_lowercase().contains(&needle))
                .map(snippet)
        };
        if in_command || line.is_some() {
            out.push(BlockHit {
                session: doc.session,
                block: doc.block,
                tab: doc.tab.clone(),
                command: doc.command.clone(),
                snippet: line,
            });
        }
    }
    out
}

/// Item escolhível, na ordem em que aparece na lista.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    File(usize),
    Note(usize),
    Block(usize),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    FilesFound(u64, Option<FileResults>),
    Move(isize),
    Pick(usize),
    Accept,
    Close,
    Noop,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    OpenFile(PathBuf, Option<usize>),
    OpenNote(PathBuf),
    ShowBlock(SessionId, BlockId),
}

#[derive(Default)]
pub struct GlobalSearch {
    open: bool,
    workspace: String,
    root: Option<PathBuf>,
    notes_index: VaultIndex,
    blocks: Vec<BlockDoc>,
    query: String,
    generation: u64,
    current: Arc<AtomicU64>,
    files: FileResults,
    files_loading: bool,
    notes: Vec<NoteHit>,
    block_hits: Vec<BlockHit>,
    selected: usize,
}

impl GlobalSearch {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(
        &mut self,
        workspace: impl Into<String>,
        root: Option<PathBuf>,
        notes_index: VaultIndex,
        blocks: Vec<BlockDoc>,
    ) -> Task<Msg> {
        self.open = true;
        self.workspace = workspace.into();
        self.root = root;
        self.notes_index = notes_index;
        self.blocks = blocks;
        let query = std::mem::take(&mut self.query);
        let search = self.set_query(query);
        // A busca anterior volta selecionada: Enter repete, digitar substitui.
        Task::batch([
            text_input::focus(text_input::Id::new(INPUT_ID)),
            text_input::select_all(text_input::Id::new(INPUT_ID)),
            search,
        ])
    }

    pub fn close(&mut self) {
        self.open = false;
        self.generation += 1;
        self.current.store(self.generation, Ordering::Relaxed);
        self.blocks.clear();
        self.notes_index = VaultIndex::default();
        self.files = FileResults::default();
        self.notes.clear();
        self.block_hits.clear();
        self.files_loading = false;
        self.selected = 0;
    }

    fn set_query(&mut self, query: String) -> Task<Msg> {
        self.query = query;
        self.selected = 0;
        self.notes = search_notes(&self.notes_index, &self.query);
        self.block_hits = search_blocks(&self.blocks, &self.query);
        self.generation += 1;
        let gen = self.generation;
        self.current.store(gen, Ordering::Relaxed);
        self.files = FileResults::default();
        let Some(root) = self.root.clone() else {
            self.files_loading = false;
            return Task::none();
        };
        if self.query.trim().chars().count() < MIN_FILE_QUERY {
            self.files_loading = false;
            return Task::none();
        }
        self.files_loading = true;
        let query = self.query.clone();
        let current = Arc::clone(&self.current);
        Task::perform(
            run_blocking(move || {
                search_files(&root, &query, &|| current.load(Ordering::Relaxed) == gen)
            }),
            move |res| Msg::FilesFound(gen, res.flatten()),
        )
    }

    fn items(&self) -> Vec<Item> {
        let files = (0..self.files.hits.len().min(MAX_ROWS_PER_GROUP)).map(Item::File);
        let notes = (0..self.notes.len().min(MAX_ROWS_PER_GROUP)).map(Item::Note);
        let blocks = (0..self.block_hits.len().min(MAX_ROWS_PER_GROUP)).map(Item::Block);
        files.chain(notes).chain(blocks).collect()
    }

    pub fn update(&mut self, msg: Msg) -> (Outcome, Task<Msg>) {
        match msg {
            Msg::Query(q) => return (Outcome::None, self.set_query(q)),
            Msg::FilesFound(gen, res) => {
                if gen == self.generation && self.open {
                    self.files_loading = false;
                    let before = self.files.hits.len().min(MAX_ROWS_PER_GROUP);
                    self.files = res.unwrap_or_default();
                    let after = self.files.hits.len().min(MAX_ROWS_PER_GROUP);
                    // Os arquivos chegam depois de notas e blocos; quem ja tinha
                    // descido para um bloco continua no mesmo bloco.
                    if self.selected >= before {
                        self.selected = self.selected - before + after;
                    }
                }
            }
            Msg::Move(delta) => {
                let len = self.items().len();
                if len > 0 {
                    self.selected =
                        (self.selected as isize + delta).rem_euclid(len as isize) as usize;
                }
            }
            Msg::Pick(i) => {
                self.selected = i;
                return (self.accept(), Task::none());
            }
            Msg::Accept => return (self.accept(), Task::none()),
            Msg::Close => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            Msg::Noop => {}
        }
        (Outcome::None, Task::none())
    }

    fn accept(&mut self) -> Outcome {
        let outcome = match self.items().get(self.selected) {
            Some(Item::File(i)) => {
                let hit = &self.files.hits[*i];
                Outcome::OpenFile(hit.path.clone(), hit.line)
            }
            Some(Item::Note(i)) => Outcome::OpenNote(self.notes[*i].path.clone()),
            Some(Item::Block(i)) => {
                let hit = &self.block_hits[*i];
                Outcome::ShowBlock(hit.session, hit.block)
            }
            None => return Outcome::None,
        };
        self.close();
        outcome
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let search_row = row![
            icons::icon(Icon::Search, 15.0, tokens.accent),
            text_input(
                tr("Buscar em arquivos, notas e blocos do workspace..."),
                &self.query
            )
            .id(text_input::Id::new(INPUT_ID))
            .on_input(Msg::Query)
            .on_submit(Msg::Accept)
            .font(tokens.font_regular())
            .padding([9, 12])
            .size(14)
            .style(theme::command_input_style),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let items = self.items();
        let mut list = Column::new().spacing(2);
        let row_btn = |content: Element<'static, Msg>, idx: usize| -> Element<'static, Msg> {
            button(content)
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::palette_item_button(idx == self.selected))
                .on_press(Msg::Pick(idx))
                .into()
        };
        let mut flat = 0usize;

        let trimmed = self.query.trim();
        if trimmed.is_empty() {
            list = list.push(empty_state(
                tr("Digite para buscar"),
                tr("Arquivos, notas dos vaults e comandos e saídas dos blocos deste workspace."),
                tokens,
            ));
        } else if items.is_empty() && !self.files_loading {
            list = list.push(empty_state(
                tr("Nada encontrado"),
                tr("Tente outras palavras. Arquivos ignorados pelo .gitignore ficam de fora."),
                tokens,
            ));
        }

        // Arquivos
        if !trimmed.is_empty() && (self.files_loading || !self.files.hits.is_empty()) {
            let label = if self.files_loading {
                tr("Arquivos · buscando...").to_string()
            } else if self.files.truncated {
                trf("Arquivos · {count}+", &[("count", &self.files.hits.len())])
            } else {
                trf("Arquivos · {count}", &[("count", &self.files.hits.len())])
            };
            list = list.push(group_label(label, tokens));
            for hit in self.files.hits.iter().take(MAX_ROWS_PER_GROUP) {
                let place = match hit.line {
                    Some(n) => format!("{}:{n}", hit.rel),
                    None => hit.rel.clone(),
                };
                let mut line = row![
                    icons::icon(Icon::File, 12.0, tokens.text_muted),
                    text(place)
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if !hit.snippet.is_empty() {
                    line = line.push(
                        text(hit.snippet.clone())
                            .size(12)
                            .font(mono)
                            .color(tokens.text_primary)
                            .wrapping(Wrapping::None),
                    );
                }
                list = list.push(row_btn(line.into(), flat));
                flat += 1;
            }
        }

        // Notas
        if !self.notes.is_empty() {
            list = list.push(group_label(
                trf("Notas · {count}", &[("count", &self.notes.len())]),
                tokens,
            ));
            for hit in self.notes.iter().take(MAX_ROWS_PER_GROUP) {
                let line = row![
                    icons::icon(Icon::FileMarkdown, 12.0, tokens.text_muted),
                    text(hit.title.clone())
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                    text(hit.rel.clone())
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                list = list.push(row_btn(line.into(), flat));
                flat += 1;
            }
        }

        // Blocos
        if !self.block_hits.is_empty() {
            list = list.push(group_label(
                trf("Blocos · {count}", &[("count", &self.block_hits.len())]),
                tokens,
            ));
            for hit in self.block_hits.iter().take(MAX_ROWS_PER_GROUP) {
                let mut line = row![
                    icons::icon(Icon::Terminal, 12.0, tokens.text_muted),
                    text(hit.command.clone())
                        .size(12)
                        .font(mono)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if let Some(s) = &hit.snippet {
                    line = line.push(
                        text(s.clone())
                            .size(12)
                            .font(mono)
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                    );
                }
                line = line.push(horizontal_space()).push(
                    text(hit.tab.clone())
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                );
                list = list.push(row_btn(line.into(), flat));
                flat += 1;
            }
        }

        let footer = row![
            text(tr("Setas: Navegar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Enter: Abrir"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Esc: Fechar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            text(self.workspace.clone())
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        container(
            column![
                search_row,
                horizontal_rule(1).style(theme::subtle_rule),
                scrollable(list)
                    .height(Length::Shrink)
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar),
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(760.0))
        .max_height(560.0)
        .style(theme::palette_card)
        .into()
    }
}

fn group_label(label: String, tokens: ThemeTokens) -> Element<'static, Msg> {
    container(
        text(label)
            .size(11)
            .font(tokens.font_medium())
            .color(tokens.text_muted),
    )
    .padding([6, 4])
    .into()
}

fn empty_state(
    title: &'static str,
    hint: &'static str,
    tokens: ThemeTokens,
) -> Element<'static, Msg> {
    container(
        column![
            text(title)
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_secondary),
            text(hint)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        ]
        .spacing(5)
        .align_x(Alignment::Center),
    )
    .padding([22, 16])
    .width(Length::Fill)
    .center_x(Length::Fill)
    .into()
}

/// Teclas enquanto a busca está aberta. `toggle` diz se a tecla é o próprio atalho (fecha).
pub fn key_msg(event: &Event, status: event::Status, toggle: bool) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    if toggle {
        return Some(Msg::Close);
    }
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::ArrowUp) => Some(Msg::Move(-1)),
        Key::Named(Named::ArrowDown) => Some(Msg::Move(1)),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Accept),
        _ => None,
    }
}

/// Roda `f` numa thread dedicada e devolve o resultado sem bloquear a UI.
async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-search".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!("orbit-gs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            "fn main() {\n    let Foco = 1;\n}\n",
        )
        .unwrap();
        std::fs::write(root.join("src/foco.txt"), "nada aqui\n").unwrap();
        std::fs::write(root.join("target/out.txt"), "foco escondido\n").unwrap();
        std::fs::write(root.join("bin.dat"), b"foco\0\x01\x02").unwrap();
        root
    }

    #[test]
    fn files_match_names_then_lines_and_skip_noise() {
        let root = temp_tree();
        let res = search_files(&root, "foco", &|| true).unwrap();
        let places: Vec<(String, Option<usize>)> =
            res.hits.iter().map(|h| (h.rel.clone(), h.line)).collect();
        assert_eq!(
            places,
            [
                ("src/foco.txt".to_string(), None),
                ("src/main.rs".to_string(), Some(2)),
            ]
        );
        assert_eq!(res.hits[1].snippet, "let Foco = 1;");
        assert!(!res.truncated);
        assert!(search_files(&root, "f", &|| true).unwrap().hits.is_empty());
        assert!(search_files(&root, "foco", &|| false).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn doc(cmd: &str, out: &str) -> BlockDoc {
        BlockDoc {
            session: SessionId::nil(),
            block: BlockId::new_v4(),
            tab: "bash".into(),
            command: cmd.into(),
            output: out.into(),
        }
    }

    #[test]
    fn blocks_match_command_or_output_newest_first() {
        let blocks = [
            doc("cargo test", "test ok\nerro: falhou em x\n"),
            doc("echo erro", "erro\n"),
            doc("ls", "a b"),
        ];
        let hits = search_blocks(&blocks, "ERRO");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].command, "echo erro");
        assert_eq!(hits[0].snippet, None);
        assert_eq!(hits[1].snippet.as_deref(), Some("erro: falhou em x"));
        assert!(search_blocks(&blocks, "  ").is_empty());
    }

    #[test]
    fn selection_walks_groups_in_order_and_accept_opens() {
        let mut gs = GlobalSearch::default();
        let blocks = vec![doc("echo foco", "")];
        let _ = gs.open("ws", None, VaultIndex::default(), blocks.clone());
        let _ = gs.update(Msg::Query("foco".into()));
        assert_eq!(gs.items(), [Item::Block(0)]);
        let (out, _) = gs.update(Msg::Accept);
        assert_eq!(out, Outcome::ShowBlock(blocks[0].session, blocks[0].block));
        assert!(!gs.is_open());
    }

    #[test]
    fn stale_file_results_are_ignored() {
        let mut gs = GlobalSearch::default();
        let _ = gs.open(
            "ws",
            Some(PathBuf::from(".")),
            VaultIndex::default(),
            Vec::new(),
        );
        let _ = gs.update(Msg::Query("ab".into()));
        let old = gs.generation;
        let _ = gs.update(Msg::Query("abc".into()));
        let stale = FileResults {
            hits: vec![FileHit {
                path: PathBuf::from("x"),
                rel: "x".into(),
                line: Some(1),
                snippet: "ab".into(),
            }],
            truncated: false,
        };
        let _ = gs.update(Msg::FilesFound(old, Some(stale)));
        assert!(gs.files.hits.is_empty());
        assert!(gs.files_loading);
    }

    #[test]
    fn late_files_keep_the_selected_block() {
        let mut gs = GlobalSearch {
            open: true,
            block_hits: vec![BlockHit {
                session: SessionId::new_v4(),
                block: BlockId::new_v4(),
                tab: "bash".into(),
                command: "echo hi".into(),
                snippet: None,
            }],
            ..Default::default()
        };
        let gen = gs.generation;
        let hit = FileHit {
            path: PathBuf::from("/tmp/a.rs"),
            rel: "a.rs".into(),
            line: Some(1),
            snippet: "hi".into(),
        };
        let found = FileResults {
            hits: vec![hit.clone(), hit],
            truncated: false,
        };
        let _ = gs.update(Msg::FilesFound(gen, Some(found)));
        assert_eq!(gs.selected, 2);
        assert!(matches!(gs.items()[gs.selected], Item::Block(0)));
    }
}
