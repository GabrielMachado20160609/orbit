//! Painel Git: status do repositorio da sessao ativa, diff do arquivo selecionado,
//! preparar/tirar do indice e commit.
//!
//! Todas as chamadas ao `git` do sistema rodam numa thread propria por pedido; a UI so recebe
//! o resultado por mensagem. Cada leitura carrega uma geracao, e respostas atrasadas de uma
//! geracao antiga sao descartadas, entao atualizar rapido nunca mostra dados velhos.

use std::path::{Path, PathBuf};

use iced::keyboard::key::Named;
use iced::keyboard::Key;
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_editor, vertical_rule, Column,
};
use iced::{alignment, Alignment, Background, Border, Color, Element, Font, Length, Task, Theme};
use orbit_core::git::{
    self, ChangeKind, DiffLineKind, DiffSide, FileDiff, GitError, RepoStatus, StatusEntry,
};

use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Intervalo da atualizacao automatica enquanto o painel esta aberto.
pub const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(4);
/// Linhas de diff desenhadas; o resto fica para um editor ou terminal.
pub const MAX_RENDERED_DIFF_LINES: usize = 3_000;

/// Arquivo selecionado e qual versao dele comparar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub path: String,
    pub orig_path: Option<String>,
    pub side: DiffSide,
}

impl Selection {
    fn for_entry(entry: &StatusEntry, side: DiffSide) -> Self {
        Self {
            path: entry.path.clone(),
            // A origem so ajuda o `git diff --cached` a casar a renomeacao preparada.
            orig_path: if side == DiffSide::Staged {
                entry.orig_path.clone()
            } else {
                None
            },
            side,
        }
    }
}

/// Grupo de arquivos na lista, na ordem em que aparecem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Conflicts,
    Staged,
    Unstaged,
    Untracked,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Group::Conflicts,
        Group::Staged,
        Group::Unstaged,
        Group::Untracked,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Conflicts => "Conflitos",
            Group::Staged => "Preparadas",
            Group::Unstaged => "Alterações",
            Group::Untracked => "Não rastreados",
        }
    }

    /// Lado do diff mostrado ao clicar num arquivo do grupo.
    pub fn side(self) -> DiffSide {
        match self {
            Group::Staged => DiffSide::Staged,
            Group::Untracked => DiffSide::Untracked,
            Group::Conflicts | Group::Unstaged => DiffSide::Unstaged,
        }
    }

    /// Tipo de mudanca exibido na letra do arquivo dentro do grupo.
    pub fn kind(self, entry: &StatusEntry) -> Option<ChangeKind> {
        match self {
            Group::Conflicts => Some(ChangeKind::Unmerged),
            Group::Staged => entry.index,
            Group::Unstaged | Group::Untracked => entry.worktree,
        }
    }

    pub fn entries(self, status: &RepoStatus) -> Vec<&StatusEntry> {
        match self {
            Group::Conflicts => status.conflicted().collect(),
            Group::Staged => status.staged().collect(),
            Group::Unstaged => status.unstaged().collect(),
            Group::Untracked => status.untracked().collect(),
        }
    }
}

/// Primeira selecao disponivel, na ordem dos grupos.
pub fn first_selection(status: &RepoStatus) -> Option<Selection> {
    Group::ALL.iter().find_map(|group| {
        group
            .entries(status)
            .first()
            .map(|e| Selection::for_entry(e, group.side()))
    })
}

/// Mantem a selecao quando o arquivo continua no mesmo lado; senao cai na primeira.
pub fn reconcile_selection(status: &RepoStatus, current: Option<&Selection>) -> Option<Selection> {
    if let Some(sel) = current {
        let still_there = Group::ALL.iter().any(|group| {
            group.side() == sel.side && group.entries(status).iter().any(|e| e.path == sel.path)
        });
        if still_there {
            return Some(sel.clone());
        }
    }
    first_selection(status)
}

/// Divide `a/b/c.rs` em (`c.rs`, `a/b`) para a lista.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (name, dir),
        None => (path, ""),
    }
}

/// Operacao que altera o repositorio; roda uma por vez.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Stage(Vec<String>),
    /// `git add -u`: alteracoes de arquivos rastreados.
    StageTracked,
    Unstage(Vec<String>),
    UnstageAll,
    Commit(String),
}

/// Resultado de uma [`Op`] bem-sucedida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpOutcome {
    Changed,
    Committed(String),
}

/// Aviso curto mostrado sob o cabecalho.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

/// Caminhos a tirar do indice para uma entrada preparada (a origem de uma renomeacao junto).
pub fn unstage_paths(entry: &StatusEntry) -> Vec<String> {
    let mut paths = vec![entry.path.clone()];
    if let Some(orig) = &entry.orig_path {
        paths.push(orig.clone());
    }
    paths
}

/// O botao de commit so aparece ativo com algo preparado, mensagem e nada em andamento.
pub fn can_commit(status: &RepoStatus, message: &str, busy: bool) -> bool {
    !busy && status.staged().next().is_some() && git::normalize_commit_message(message).is_some()
}

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    Noop,
    Refresh,
    Tick,
    StatusLoaded(u64, Result<(PathBuf, RepoStatus), GitError>),
    Select(Selection),
    DiffLoaded(u64, Selection, Result<FileDiff, GitError>),
    Run(Op),
    OpDone(Result<OpOutcome, GitError>),
    MessageAction(text_editor::Action),
    Commit,
}

#[derive(Debug, Default)]
pub struct GitPanel {
    open: bool,
    /// Pasta de partida (cwd da sessao ativa ou raiz do workspace).
    cwd: Option<PathBuf>,
    root: Option<PathBuf>,
    status: Option<Result<RepoStatus, GitError>>,
    status_loading: bool,
    status_generation: u64,
    selected: Option<Selection>,
    diff: Option<Result<FileDiff, GitError>>,
    diff_loading: bool,
    diff_generation: u64,
    /// Mensagem de commit; sobrevive a fechar e reabrir o painel.
    message: text_editor::Content,
    /// Uma operacao de escrita (stage, unstage, commit) esta em andamento.
    busy: bool,
    notice: Option<Notice>,
}

impl GitPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Abre o painel para a pasta `cwd` e dispara a primeira leitura.
    pub fn open(&mut self, cwd: Option<PathBuf>) -> Task<Msg> {
        if self.cwd != cwd {
            self.root = None;
            self.status = None;
            self.selected = None;
            self.diff = None;
            self.notice = None;
        }
        self.open = true;
        self.cwd = cwd;
        self.load_status()
    }

    pub fn close(&mut self) {
        self.open = false;
        // Invalida respostas em voo.
        self.status_generation += 1;
        self.diff_generation += 1;
        self.status_loading = false;
        self.diff_loading = false;
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Close => {
                self.close();
                Task::none()
            }
            Msg::Noop => Task::none(),
            Msg::Refresh => self.load_status(),
            Msg::Tick => {
                if self.open && !self.status_loading && !self.diff_loading && !self.busy {
                    self.load_status()
                } else {
                    Task::none()
                }
            }
            Msg::StatusLoaded(generation, result) => {
                if generation != self.status_generation || !self.open {
                    return Task::none();
                }
                self.status_loading = false;
                match result {
                    Ok((root, status)) => {
                        let next = reconcile_selection(&status, self.selected.as_ref());
                        self.root = Some(root);
                        self.status = Some(Ok(status));
                        match next {
                            Some(sel) => self.load_diff(sel),
                            None => {
                                self.selected = None;
                                self.diff = None;
                                Task::none()
                            }
                        }
                    }
                    Err(err) => {
                        self.root = None;
                        self.status = Some(Err(err));
                        self.selected = None;
                        self.diff = None;
                        Task::none()
                    }
                }
            }
            Msg::Select(sel) => self.load_diff(sel),
            Msg::Run(op) => self.run_op(op),
            Msg::Commit => {
                let ready = matches!(
                    &self.status,
                    Some(Ok(status)) if can_commit(status, &self.message.text(), self.busy)
                );
                if ready {
                    self.run_op(Op::Commit(self.message.text()))
                } else {
                    Task::none()
                }
            }
            Msg::MessageAction(action) => {
                self.message.perform(action);
                Task::none()
            }
            Msg::OpDone(result) => {
                self.busy = false;
                match result {
                    Ok(OpOutcome::Committed(oid)) => {
                        self.message = text_editor::Content::new();
                        self.notice = Some(Notice {
                            text: format!("Commit {oid} criado"),
                            is_error: false,
                        });
                    }
                    Ok(OpOutcome::Changed) => self.notice = None,
                    Err(err) => {
                        self.notice = Some(Notice {
                            text: err.to_string(),
                            is_error: true,
                        });
                    }
                }
                if self.open {
                    self.load_status()
                } else {
                    Task::none()
                }
            }
            Msg::DiffLoaded(generation, sel, result) => {
                if generation != self.diff_generation || self.selected.as_ref() != Some(&sel) {
                    return Task::none();
                }
                self.diff_loading = false;
                // Evita redesenhar quando nada mudou numa atualizacao automatica.
                if self.diff.as_ref() != Some(&result) {
                    self.diff = Some(result);
                }
                Task::none()
            }
        }
    }

    fn run_op(&mut self, op: Op) -> Task<Msg> {
        if self.busy {
            return Task::none();
        }
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        let has_head = matches!(&self.status, Some(Ok(s)) if s.branch.oid.is_some());
        self.busy = true;
        self.notice = None;
        Task::perform(
            run_blocking(move || match op {
                Op::Stage(paths) => git::stage(&root, &paths).map(|_| OpOutcome::Changed),
                Op::StageTracked => git::stage_tracked(&root).map(|_| OpOutcome::Changed),
                Op::Unstage(paths) => {
                    git::unstage(&root, &paths, has_head).map(|_| OpOutcome::Changed)
                }
                Op::UnstageAll => git::unstage_all(&root, has_head).map(|_| OpOutcome::Changed),
                Op::Commit(message) => git::commit(&root, &message).map(OpOutcome::Committed),
            }),
            |result| {
                Msg::OpDone(
                    result.unwrap_or_else(|| Err(GitError::Failed("Operação interrompida".into()))),
                )
            },
        )
    }

    fn load_status(&mut self) -> Task<Msg> {
        let Some(cwd) = self.cwd.clone() else {
            self.status = Some(Err(GitError::NotARepository));
            return Task::none();
        };
        self.status_generation += 1;
        self.status_loading = true;
        let generation = self.status_generation;
        Task::perform(
            run_blocking(move || {
                let root = git::discover_root(&cwd)?;
                let status = git::read_status(&root)?;
                Ok((root, status))
            }),
            move |result| {
                Msg::StatusLoaded(
                    generation,
                    result.unwrap_or_else(|| Err(GitError::Failed("Leitura interrompida".into()))),
                )
            },
        )
    }

    fn load_diff(&mut self, sel: Selection) -> Task<Msg> {
        let Some(root) = self.root.clone() else {
            return Task::none();
        };
        if self.selected.as_ref() != Some(&sel) {
            self.diff = None;
        }
        self.selected = Some(sel.clone());
        self.diff_generation += 1;
        self.diff_loading = true;
        let generation = self.diff_generation;
        let request = sel.clone();
        Task::perform(
            run_blocking(move || {
                git::read_diff(
                    &root,
                    &request.path,
                    request.orig_path.as_deref(),
                    request.side,
                )
            }),
            move |result| {
                Msg::DiffLoaded(
                    generation,
                    sel.clone(),
                    result.unwrap_or_else(|| Err(GitError::Failed("Leitura interrompida".into()))),
                )
            },
        )
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let header = self.view_header(tokens, mono);

        let body: Element<'_, Msg> = match &self.status {
            None => muted_line("Lendo o repositório...", tokens).into(),
            Some(Err(err)) => self.view_error(err, tokens, mono),
            Some(Ok(status)) => row![
                container(
                    column![
                        container(self.view_file_list(status, tokens, mono)).height(Length::Fill),
                        self.view_commit_box(status, tokens, mono),
                    ]
                    .spacing(10)
                )
                .width(Length::Fixed(320.0))
                .height(Length::Fill),
                vertical_rule(1).style(theme::hairline_rule),
                container(self.view_diff(status, tokens, mono))
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .spacing(0)
            .height(Length::Fixed(540.0))
            .into(),
        };

        container(column![header, horizontal_rule(1).style(theme::hairline_rule), body].spacing(12))
            .padding(16)
            .width(Length::Fixed(1040.0))
            .style(theme::palette_card)
            .into()
    }

    fn view_header(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut title = row![
            icons::icon(Icon::GitBranch, 16.0, tokens.text_secondary),
            text("Git")
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if let Some(Ok(status)) = &self.status {
            title = title.push(
                text(status.branch.display_name())
                    .font(mono)
                    .size(12.5)
                    .color(tokens.text_secondary),
            );
            if status.branch.ahead > 0 {
                title = title.push(counter(Icon::ChevronUp, status.branch.ahead, tokens, mono));
            }
            if status.branch.behind > 0 {
                title = title.push(counter(
                    Icon::ChevronDown,
                    status.branch.behind,
                    tokens,
                    mono,
                ));
            }
            if let Some(upstream) = &status.branch.upstream {
                title = title.push(
                    text(upstream.clone())
                        .font(mono)
                        .size(11.5)
                        .color(tokens.text_muted),
                );
            }
        }

        let refresh_color = if self.status_loading {
            tokens.accent
        } else {
            tokens.text_muted
        };
        let notice: Element<'_, Msg> = match &self.notice {
            Some(notice) => text(notice.text.clone())
                .font(tokens.font_regular())
                .size(12.5)
                .color(if notice.is_error {
                    tokens.danger
                } else {
                    tokens.success
                })
                .into(),
            None => horizontal_space().width(0).into(),
        };
        row![
            title,
            horizontal_space(),
            notice,
            button(icons::icon(Icon::Refresh, 14.0, refresh_color))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Refresh),
            button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_error(&self, err: &GitError, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut col = column![text(err.to_string())
            .font(tokens.font_regular())
            .size(13)
            .color(tokens.text_secondary)]
        .spacing(6);
        if let Some(cwd) = &self.cwd {
            col = col.push(
                text(cwd.display().to_string())
                    .font(mono)
                    .size(11.5)
                    .color(tokens.text_muted),
            );
        }
        if matches!(err, GitError::NotInstalled) {
            col = col.push(muted_line(
                "Instale o git e deixe-o no PATH para usar este painel.",
                tokens,
            ));
        }
        container(col).padding([24, 8]).into()
    }

    fn view_file_list<'a>(
        &'a self,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let mut list = Column::new().spacing(2).padding([0, 8]);
        if let Some(root) = &self.root {
            list = list.push(
                container(
                    text(root_label(root))
                        .font(mono)
                        .size(11.5)
                        .color(tokens.text_muted),
                )
                .padding([0, 6]),
            );
        }
        if status.is_clean() {
            list = list.push(container(muted_line("Nada para commitar", tokens)).padding([12, 6]));
        }
        for group in Group::ALL {
            let entries = group.entries(status);
            if entries.is_empty() {
                continue;
            }
            let mut header = row![
                text(group.title())
                    .font(tokens.font_medium())
                    .size(11.5)
                    .color(tokens.text_muted),
                text(entries.len().to_string())
                    .font(mono)
                    .size(11.5)
                    .color(tokens.text_muted),
                horizontal_space(),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if let Some((icon, op)) = group_action(group, &entries) {
                header = header.push(self.action_button(icon, op, tokens));
            }
            list = list.push(container(header).padding(iced::Padding {
                top: 10.0,
                right: 0.0,
                bottom: 2.0,
                left: 6.0,
            }));
            for entry in entries {
                let sel = Selection::for_entry(entry, group.side());
                let selected = self.selected.as_ref() == Some(&sel);
                let kind = group.kind(entry);
                let (name, dir) = split_path(&entry.path);
                let letter = kind.map(ChangeKind::letter).unwrap_or(' ');
                let mut label = row![
                    text(letter.to_string())
                        .font(mono)
                        .size(12)
                        .color(kind_color(kind, tokens))
                        .width(Length::Fixed(12.0)),
                    text(name.to_string())
                        .font(tokens.font_regular())
                        .size(13)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if !dir.is_empty() {
                    label = label.push(
                        text(dir.to_string())
                            .font(tokens.font_regular())
                            .size(11.5)
                            .color(tokens.text_muted)
                            .wrapping(Wrapping::None),
                    );
                }
                let (icon, op) = match group {
                    Group::Staged => (Icon::Minus, Op::Unstage(unstage_paths(entry))),
                    _ => (Icon::Plus, Op::Stage(vec![entry.path.clone()])),
                };
                list = list.push(
                    row![
                        button(label)
                            .width(Length::Fill)
                            .padding([4, 6])
                            .style(theme::palette_row_button(selected))
                            .on_press(Msg::Select(sel)),
                        self.action_button(icon, op, tokens),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center),
                );
            }
        }
        if status.truncated {
            list = list.push(
                container(muted_line(
                    "Lista cortada: há mais arquivos do que o painel mostra.",
                    tokens,
                ))
                .padding([8, 6]),
            );
        }
        scrollable(list)
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    fn action_button<'a>(&self, icon: Icon, op: Op, tokens: ThemeTokens) -> Element<'a, Msg> {
        let color = if self.busy {
            tokens.text_muted
        } else {
            tokens.text_secondary
        };
        button(icons::icon(icon, 13.0, color))
            .padding([5, 5])
            .style(theme::icon_ghost_button)
            .on_press_maybe((!self.busy).then_some(Msg::Run(op)))
            .into()
    }

    fn view_commit_box<'a>(
        &'a self,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let staged = status.staged().count();
        let editor = text_editor(&self.message)
            .placeholder("Mensagem do commit")
            .font(mono)
            .size(12.5)
            .padding(8)
            .height(Length::Fixed(76.0))
            .key_binding(commit_key_binding)
            .on_action(Msg::MessageAction)
            .style(commit_editor_style);
        let enabled = can_commit(status, &self.message.text(), self.busy);
        let label = if self.busy { "Aguarde..." } else { "Commit" };
        let hint = if staged == 0 {
            "Nada preparado".to_string()
        } else if staged == 1 {
            "1 arquivo · Ctrl Enter".to_string()
        } else {
            format!("{staged} arquivos · Ctrl Enter")
        };
        column![
            editor,
            row![
                text(hint)
                    .font(tokens.font_regular())
                    .size(11.5)
                    .color(tokens.text_muted),
                horizontal_space(),
                button(text(label).font(tokens.font_medium()).size(12.5))
                    .padding([5, 14])
                    .style(theme::primary_button)
                    .on_press_maybe(enabled.then_some(Msg::Commit)),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .padding([0, 8])
        .into()
    }

    fn view_diff<'a>(
        &'a self,
        status: &'a RepoStatus,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let Some(sel) = &self.selected else {
            let msg = if status.is_clean() {
                "Árvore de trabalho limpa"
            } else {
                "Selecione um arquivo"
            };
            return container(muted_line(msg, tokens)).padding([12, 16]).into();
        };

        let mut head = row![text(sel.path.clone())
            .font(mono)
            .size(12.5)
            .color(tokens.text_primary)
            .wrapping(Wrapping::None)]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(Ok(diff)) = &self.diff {
            head = head.push(
                text(format!("+{}", diff.added()))
                    .font(mono)
                    .size(12)
                    .color(tokens.success),
            );
            head = head.push(
                text(format!("-{}", diff.removed()))
                    .font(mono)
                    .size(12)
                    .color(tokens.danger),
            );
        }
        head = head.push(horizontal_space());
        head = head.push(
            text(match sel.side {
                DiffSide::Staged => "Preparado",
                DiffSide::Unstaged => "Árvore de trabalho",
                DiffSide::Untracked => "Novo arquivo",
            })
            .font(tokens.font_regular())
            .size(11.5)
            .color(tokens.text_muted),
        );

        let body: Element<'a, Msg> = match &self.diff {
            None => muted_line("Carregando diff...", tokens).into(),
            Some(Err(err)) => muted_line(err.to_string(), tokens).into(),
            Some(Ok(diff)) if diff.binary => muted_line("Arquivo binário", tokens).into(),
            Some(Ok(diff)) if diff.is_empty() => {
                muted_line("Sem diferenças de conteúdo", tokens).into()
            }
            Some(Ok(diff)) => view_diff_lines(diff, tokens, mono),
        };

        column![
            container(head).padding([0, 16]),
            container(body).padding(iced::Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 8.0,
            }),
        ]
        .spacing(10)
        .into()
    }
}

fn view_diff_lines<'a>(diff: &'a FileDiff, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(0);
    let mut shown = 0usize;
    for line in &diff.lines {
        if line.kind == DiffLineKind::Meta {
            continue;
        }
        if shown >= MAX_RENDERED_DIFF_LINES {
            break;
        }
        shown += 1;
        let (marker, fg, bg) = match line.kind {
            DiffLineKind::Added => (
                "+",
                tokens.text_primary,
                tint(tokens.raised, tokens.success, 0.12),
            ),
            DiffLineKind::Removed => (
                "-",
                tokens.text_primary,
                tint(tokens.raised, tokens.danger, 0.12),
            ),
            DiffLineKind::Hunk => ("", tokens.accent, Color::TRANSPARENT),
            DiffLineKind::NoNewline => ("", tokens.text_muted, Color::TRANSPARENT),
            DiffLineKind::Context | DiffLineKind::Meta => {
                (" ", tokens.text_secondary, Color::TRANSPARENT)
            }
        };
        let number = |n: Option<u32>| {
            text(n.map(|n| n.to_string()).unwrap_or_default())
                .font(mono)
                .size(11.5)
                .color(tokens.text_muted)
                .width(Length::Fixed(40.0))
                .align_x(alignment::Horizontal::Right)
        };
        let content = row![
            number(line.old_no),
            number(line.new_no),
            text(marker)
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fixed(14.0))
                .align_x(alignment::Horizontal::Center),
            text(line.text.clone())
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        ]
        .spacing(6);
        col = col.push(
            container(content)
                .width(Length::Fill)
                .padding([1, 8])
                .style(move |_theme| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border::default(),
                    ..container::Style::default()
                }),
        );
    }
    let rendered = diff
        .lines
        .iter()
        .filter(|l| l.kind != DiffLineKind::Meta)
        .count();
    if diff.truncated || rendered > shown {
        col = col.push(
            container(muted_line(
                "Diff grande: só o início aparece aqui. Use git diff no terminal para ver tudo.",
                tokens,
            ))
            .padding([8, 8]),
        );
    }
    scrollable(col)
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
}

/// Acao em massa do cabecalho de um grupo.
fn group_action(group: Group, entries: &[&StatusEntry]) -> Option<(Icon, Op)> {
    match group {
        Group::Staged => Some((Icon::Minus, Op::UnstageAll)),
        Group::Unstaged => Some((Icon::Plus, Op::StageTracked)),
        Group::Untracked => Some((
            Icon::Plus,
            Op::Stage(entries.iter().map(|e| e.path.clone()).collect()),
        )),
        // Conflitos sao resolvidos um a um.
        Group::Conflicts => None,
    }
}

/// Ctrl+Enter faz o commit; os demais atalhos globais nao viram texto.
fn commit_key_binding(press: text_editor::KeyPress) -> Option<text_editor::Binding<Msg>> {
    if press.status != text_editor::Status::Focused {
        return None;
    }
    if matches!(press.key.as_ref(), Key::Named(Named::Enter)) && press.modifiers.control() {
        return Some(text_editor::Binding::Custom(Msg::Commit));
    }
    text_editor::Binding::from_key_press(press)
}

fn commit_editor_style(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let t = theme::tokens_from_theme(theme);
    let border = match status {
        text_editor::Status::Focused => t.border_active,
        _ => t.border_subtle,
    };
    text_editor::Style {
        background: Background::Color(t.bg_input),
        border: Border {
            color: border,
            width: 1.0,
            radius: theme::radius::CONTROL.into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: theme::with_alpha(t.accent, if t.is_light { 0.25 } else { 0.34 }),
    }
}

fn counter<'a>(icon: Icon, n: u32, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    row![
        icons::icon(icon, 12.0, tokens.text_muted),
        text(n.to_string())
            .font(mono)
            .size(12)
            .color(tokens.text_secondary),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}

fn muted_line<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content)
        .font(tokens.font_regular())
        .size(12.5)
        .color(tokens.text_muted)
}

fn kind_color(kind: Option<ChangeKind>, tokens: ThemeTokens) -> Color {
    match kind {
        Some(ChangeKind::Added | ChangeKind::Untracked) => tokens.success,
        Some(ChangeKind::Deleted | ChangeKind::Unmerged) => tokens.danger,
        Some(_) => tokens.warning,
        None => tokens.text_muted,
    }
}

/// Cor opaca entre o fundo do cartao e `over`, para faixas de diff discretas e previsiveis
/// (a mistura por alpha fica forte demais com blending linear).
fn tint(base: Color, over: Color, t: f32) -> Color {
    Color::from_rgb(
        base.r + (over.r - base.r) * t,
        base.g + (over.g - base.g) * t,
        base.b + (over.b - base.b) * t,
    )
}

fn root_label(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// Roda `f` numa thread dedicada e devolve o resultado sem bloquear o executor da UI.
async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-git".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(records: &[&str]) -> RepoStatus {
        let mut raw = Vec::new();
        for r in records {
            raw.extend_from_slice(r.as_bytes());
            raw.push(0);
        }
        git::parse_status_v2(&raw)
    }

    fn sample() -> RepoStatus {
        status(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 a b src/both.rs",
            "1 .M N... 100644 100644 100644 a b README.md",
            "? new.txt",
        ])
    }

    #[test]
    fn groups_split_entries_by_side() {
        let st = sample();
        let staged: Vec<_> = Group::Staged
            .entries(&st)
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        let unstaged: Vec<_> = Group::Unstaged
            .entries(&st)
            .iter()
            .map(|e| e.path.as_str())
            .collect();
        assert_eq!(staged, vec!["src/both.rs"]);
        assert_eq!(unstaged, vec!["src/both.rs", "README.md"]);
        assert_eq!(Group::Untracked.entries(&st).len(), 1);
        assert!(Group::Conflicts.entries(&st).is_empty());
    }

    #[test]
    fn first_selection_follows_group_order() {
        let sel = first_selection(&sample()).unwrap();
        assert_eq!(sel.path, "src/both.rs");
        assert_eq!(sel.side, DiffSide::Staged);

        let clean = status(&["# branch.head main"]);
        assert_eq!(first_selection(&clean), None);
    }

    #[test]
    fn reconcile_keeps_selection_or_falls_back() {
        let st = sample();
        let keep = Selection {
            path: "README.md".into(),
            orig_path: None,
            side: DiffSide::Unstaged,
        };
        assert_eq!(reconcile_selection(&st, Some(&keep)), Some(keep.clone()));

        // README.md nao esta preparado: a selecao cai no primeiro arquivo.
        let gone = Selection {
            side: DiffSide::Staged,
            ..keep
        };
        let next = reconcile_selection(&st, Some(&gone)).unwrap();
        assert_eq!(next.path, "src/both.rs");
    }

    #[test]
    fn staged_rename_keeps_origin_for_diff() {
        let st = status(&["2 R. N... 100644 100644 100644 a b R100 new.rs", "old.rs"]);
        let sel = first_selection(&st).unwrap();
        assert_eq!(sel.side, DiffSide::Staged);
        assert_eq!(sel.orig_path.as_deref(), Some("old.rs"));
    }

    #[test]
    fn unstaging_a_rename_includes_origin() {
        let st = status(&["2 R. N... 100644 100644 100644 a b R100 new.rs", "old.rs"]);
        let entry = st.find("new.rs").unwrap();
        assert_eq!(unstage_paths(entry), vec!["new.rs", "old.rs"]);
    }

    #[test]
    fn commit_needs_staged_files_and_message() {
        let st = sample();
        assert!(can_commit(&st, "feat: x", false));
        assert!(!can_commit(&st, "  \n ", false));
        assert!(!can_commit(&st, "feat: x", true));
        let nothing_staged = status(&["1 .M N... 100644 100644 100644 a b README.md"]);
        assert!(!can_commit(&nothing_staged, "feat: x", false));
    }

    #[test]
    fn group_actions() {
        let st = sample();
        let untracked = Group::Untracked.entries(&st);
        assert_eq!(
            group_action(Group::Untracked, &untracked).map(|(_, op)| op),
            Some(Op::Stage(vec!["new.txt".into()]))
        );
        assert_eq!(
            group_action(Group::Unstaged, &[]).map(|(_, op)| op),
            Some(Op::StageTracked)
        );
        assert_eq!(
            group_action(Group::Staged, &[]).map(|(_, op)| op),
            Some(Op::UnstageAll)
        );
        assert!(group_action(Group::Conflicts, &[]).is_none());
    }

    #[test]
    fn failed_op_shows_error_and_unblocks() {
        let mut panel = GitPanel {
            busy: true,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::OpDone(Err(GitError::Failed("boom".into()))));
        assert!(!panel.busy);
        assert_eq!(
            panel.notice,
            Some(Notice {
                text: "boom".into(),
                is_error: true
            })
        );
        let _ = panel.update(Msg::OpDone(Ok(OpOutcome::Committed("abc1234".into()))));
        assert_eq!(panel.notice.unwrap().text, "Commit abc1234 criado");
    }

    #[test]
    fn split_path_separates_name_and_dir() {
        assert_eq!(split_path("a/b/c.rs"), ("c.rs", "a/b"));
        assert_eq!(split_path("top.rs"), ("top.rs", ""));
    }

    #[test]
    fn stale_responses_are_ignored() {
        let mut panel = GitPanel {
            open: true,
            status_generation: 5,
            ..GitPanel::default()
        };
        let _ = panel.update(Msg::StatusLoaded(4, Ok((PathBuf::from("/repo"), sample()))));
        assert!(panel.status.is_none());

        let _ = panel.update(Msg::StatusLoaded(5, Err(GitError::NotARepository)));
        assert_eq!(panel.status, Some(Err(GitError::NotARepository)));
    }

    #[test]
    fn close_invalidates_in_flight_reads() {
        let mut panel = GitPanel {
            open: true,
            status_generation: 1,
            ..GitPanel::default()
        };
        panel.close();
        let _ = panel.update(Msg::StatusLoaded(1, Ok((PathBuf::from("/r"), sample()))));
        assert!(panel.status.is_none());
        assert!(!panel.is_open());
    }
}
