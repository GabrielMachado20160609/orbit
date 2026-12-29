//! Telas da area de Git: barra lateral, barra de ferramentas, historico com grafo, detalhe
//! do commit, alteracoes locais com diff e caixa de commit, janelas de confirmacao.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use iced::widget::text::Wrapping;
use iced::widget::{
    button, checkbox, column, container, horizontal_rule, horizontal_space, mouse_area, rich_text,
    row, scrollable, span, stack, text, text_editor, text_input, tooltip, vertical_rule, Column,
    Row, Space,
};
use iced::{
    alignment, Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme,
};
use orbit_core::git::{
    ChangeKind, DiffLine, DiffLineKind, DiffSide, FileDiff, GitError, RepoStatus,
};
use orbit_core::git_files;
use orbit_core::git_history::{
    self, BranchRef, HunkAction, InProgress, RefKind, RefLabel, ResetMode,
};

use orbit_core::git_conflict::{Choice, Segment};
use orbit_core::git_rebase::{self, RebaseAction};

use super::graph::{self, GraphCell};
use super::syntax::LineSpans;

use super::{
    commit_list_id, dialog_input_id, summary_input_id, ChangeSel, Confirm, DetailTab, Dialog,
    DiffLayout, FileTab, GitView, Mode, Msg, Op, Section, SideItem, ROW_HEIGHT,
};
use crate::diff_comments::OnDiff;
use crate::i18n::{language, tr, trf, Language};
use crate::icons::{self, Icon};
use crate::theme::{self, with_alpha, ThemeTokens};

/// Linhas de diff desenhadas por arquivo.
const MAX_DIFF_ROWS: usize = 3_000;
const FILES_WIDTH: f32 = 340.0;

// ---------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------

fn label<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content).font(tokens.font_regular()).size(13)
}

fn muted<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content)
        .font(tokens.font_regular())
        .size(12)
        .color(tokens.text_muted)
}

fn caption<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content)
        .font(tokens.font_medium())
        .size(11)
        .color(tokens.text_muted)
}

fn tint(base: Color, over: Color, t: f32) -> Color {
    Color::from_rgb(
        base.r + (over.r - base.r) * t,
        base.g + (over.g - base.g) * t,
        base.b + (over.b - base.b) * t,
    )
}

fn row_button_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style + 'static {
    move |theme, status| {
        let t = theme::tokens_from_theme(theme);
        let bg = if selected {
            t.sel
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            t.hover
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border::default(),
            ..Default::default()
        }
    }
}

fn side_row_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style + 'static {
    move |theme, status| {
        let t = theme::tokens_from_theme(theme);
        let bg = if selected {
            t.sel
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            t.hover
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: theme::radius::TREE.into(),
            },
            ..Default::default()
        }
    }
}

/// Botao da barra de ferramentas: icone em cima, rotulo embaixo, como nos clientes de git.
fn tool_button<'a>(
    icon: Icon,
    text_label: &'a str,
    tip: &'a str,
    badge: Option<u32>,
    msg: Option<Msg>,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let enabled = msg.is_some();
    let color = if enabled {
        tokens.text_secondary
    } else {
        with_alpha(tokens.text_muted, 0.5)
    };
    let mut icon_el: Element<'a, Msg> = icons::icon(icon, 18.0, color);
    if let Some(n) = badge.filter(|n| *n > 0) {
        icon_el = row![
            icon_el,
            container(
                text(n.to_string())
                    .size(10)
                    .font(tokens.font_semibold())
                    .color(tokens.on_accent)
            )
            .padding([0, 4])
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(tokens.accent)),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..Default::default()
            }),
        ]
        .spacing(2)
        .align_y(Alignment::Start)
        .into();
    }
    let content = column![
        icon_el,
        text(text_label)
            .size(11)
            .font(tokens.font_medium())
            .color(if enabled {
                tokens.text_secondary
            } else {
                with_alpha(tokens.text_muted, 0.6)
            }),
    ]
    .spacing(3)
    .align_x(Alignment::Center);
    let mut b = button(content)
        .padding([5, 10])
        .style(theme::icon_ghost_button);
    if let Some(msg) = msg {
        b = b.on_press(msg);
    }
    tooltip(
        b,
        container(text(tip).size(11).font(tokens.font_medium()))
            .max_width(260)
            .padding([4, 8])
            .style(theme::tooltip_box),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .into()
}

fn small_button<'a>(
    icon: Option<Icon>,
    text_label: impl Into<String>,
    msg: Option<Msg>,
    danger: bool,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let color = if danger {
        tokens.danger
    } else {
        tokens.text_secondary
    };
    let mut content = Row::new().spacing(5).align_y(Alignment::Center);
    if let Some(icon) = icon {
        content = content.push(icons::icon(icon, 12.0, color));
    }
    content = content.push(
        text(text_label.into())
            .size(12)
            .font(tokens.font_medium())
            .color(color)
            .wrapping(Wrapping::None),
    );
    let mut b = button(content).padding([4, 8]).style(if danger {
        theme::danger_ghost_button
    } else {
        theme::secondary_button
    });
    if let Some(msg) = msg {
        b = b.on_press(msg);
    }
    b.into()
}

/// Linha de acao no menu do item da barra lateral.
fn menu_item<'a>(
    icon: Option<Icon>,
    text_label: impl Into<String>,
    msg: Option<Msg>,
    danger: bool,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let enabled = msg.is_some();
    let color = match (danger, enabled) {
        (_, false) => with_alpha(tokens.text_muted, 0.5),
        (true, true) => tokens.danger,
        (false, true) => tokens.text_secondary,
    };
    let content = row![
        container(icon.map_or_else(
            || Element::from(Space::with_width(Length::Fixed(13.0))),
            |icon| icons::icon(icon, 13.0, color)
        ))
        .width(Length::Fixed(14.0)),
        text(text_label.into())
            .size(12)
            .font(tokens.font_medium())
            .color(color)
            .wrapping(Wrapping::None),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    button(content)
        .width(Length::Fill)
        .padding([5, 8])
        .style(side_row_style(false))
        .on_press_maybe(msg)
        .into()
}

fn icon_button<'a>(icon: Icon, tip: &'a str, msg: Msg, tokens: ThemeTokens) -> Element<'a, Msg> {
    tooltip(
        button(icons::icon(icon, 14.0, tokens.text_muted))
            .padding([4, 5])
            .style(theme::icon_ghost_button)
            .on_press(msg),
        container(text(tip).size(11).font(tokens.font_medium()))
            .padding([4, 8])
            .style(theme::tooltip_box),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .into()
}

fn kind_color(kind: ChangeKind, tokens: ThemeTokens) -> Color {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => tokens.success,
        ChangeKind::Deleted | ChangeKind::Unmerged => tokens.danger,
        ChangeKind::Renamed | ChangeKind::Copied => tokens.accent,
        _ => tokens.warning,
    }
}

/// Letra do tipo de alteracao num quadrado colorido.
fn kind_badge<'a>(kind: ChangeKind, tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let color = kind_color(kind, tokens);
    container(
        text(kind.letter().to_string())
            .font(mono)
            .size(10)
            .color(color),
    )
    .width(Length::Fixed(16.0))
    .height(Length::Fixed(16.0))
    .center_x(Length::Fixed(16.0))
    .center_y(Length::Fixed(16.0))
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(with_alpha(color, 0.16))),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..Default::default()
    })
    .into()
}

/// Nome do arquivo em destaque e a pasta apagada ao lado.
fn path_label<'a>(path: &str, tokens: ThemeTokens) -> Element<'a, Msg> {
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), path.to_string()),
    };
    let mut r = Row::new().spacing(6).align_y(Alignment::Center).push(
        text(name)
            .font(tokens.font_medium())
            .size(13)
            .color(tokens.text_primary)
            .wrapping(Wrapping::None),
    );
    if !dir.is_empty() {
        r = r.push(muted(dir, tokens).wrapping(Wrapping::None));
    }
    r.into()
}

/// Iniciais do autor num circulo com cor fixa por email.
fn avatar<'a>(name: &str, email: &str, size: f32, tokens: ThemeTokens) -> Element<'a, Msg> {
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    email.to_lowercase().hash(&mut hasher);
    let palette = graph::lane_palette(&tokens);
    let color = palette[(hasher.finish() % palette.len() as u64) as usize];
    container(
        text(if initials.is_empty() {
            "?".to_string()
        } else {
            initials
        })
        .size((size * 0.42).round())
        .font(tokens.font_semibold())
        .color(color),
    )
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .center_x(Length::Fixed(size))
    .center_y(Length::Fixed(size))
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(with_alpha(color, 0.18))),
        border: Border {
            radius: (size / 2.0).into(),
            width: 1.0,
            color: with_alpha(color, 0.35),
        },
        ..Default::default()
    })
    .into()
}

pub(super) fn format_time(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(dt) = Local.timestamp_opt(secs, 0).single() else {
        return String::new();
    };
    match language() {
        Language::English => dt.format("%b %d, %Y %H:%M").to_string(),
        Language::Portuguese => {
            const MONTHS: [&str; 12] = [
                "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
            ];
            use chrono::Datelike;
            format!(
                "{:02} {} {} {}",
                dt.day(),
                MONTHS[dt.month0() as usize],
                dt.year(),
                dt.format("%H:%M")
            )
        }
    }
}

/// Rotulo de ref (branch local, remota ou tag) ao lado do titulo do commit.
fn ref_pill<'a>(l: &RefLabel, tokens: ThemeTokens) -> Element<'a, Msg> {
    let (icon, color, strong) = match l.kind {
        RefKind::Local if l.is_head => (Icon::Check, tokens.accent, true),
        RefKind::Local => (Icon::GitBranch, tokens.accent, false),
        RefKind::Remote => (Icon::Globe, tokens.text_secondary, false),
        RefKind::Tag => (Icon::Tag, tokens.warning, false),
    };
    let (bg, border, fg) = if strong {
        (color, color, tokens.on_accent)
    } else {
        (with_alpha(color, 0.12), with_alpha(color, 0.45), color)
    };
    container(
        row![
            icons::icon(icon, 11.0, fg),
            text(l.name.clone())
                .size(11)
                .font(tokens.font_semibold())
                .color(fg)
                .wrapping(Wrapping::None),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding([1, 6])
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border,
            width: 1.0,
            radius: 5.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn error_text(err: &GitError) -> String {
    match err {
        GitError::NotInstalled => tr("Instale o git e deixe-o no PATH para usar esta área.").into(),
        GitError::NotARepository => {
            tr("A pasta do workspace ou do terminal ativo não está num repositório git.").into()
        }
        GitError::Failed(msg) => msg.clone(),
    }
}

fn empty_state<'a>(
    icon: Icon,
    title: String,
    body: String,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    container(
        column![
            icons::icon(icon, 28.0, tokens.text_muted),
            text(title)
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            muted(body, tokens).align_x(alignment::Horizontal::Center),
        ]
        .spacing(8)
        .max_width(420)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

/// Corta `text` em `max` caracteres, com reticencias no fim.
pub(super) fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// Ref completa de uma branch da barra lateral (`refs/heads/...` ou `refs/remotes/...`).
pub(super) fn full_ref(item: &SideItem) -> String {
    match item {
        SideItem::Local(name) => format!("refs/heads/{name}"),
        SideItem::Remote(name) => format!("refs/remotes/{name}"),
        SideItem::Tag(name) => format!("refs/tags/{name}"),
        SideItem::Stash(sel) => sel.clone(),
        SideItem::Submodule(path) => path.clone(),
        SideItem::Worktree(path) => path.display().to_string(),
        SideItem::PullRequest(n) => format!("#{n}"),
    }
}

/// Botoes de historico e blame de um arquivo a partir de uma versao.
fn file_buttons<'a>(path: &str, rev: Option<&str>, tokens: ThemeTokens) -> Element<'a, Msg> {
    let open = |tab: FileTab| Msg::OpenFile {
        path: path.to_string(),
        rev: rev.map(str::to_string),
        tab,
    };
    row![
        icon_button(
            Icon::History,
            tr("Histórico do arquivo"),
            open(FileTab::History),
            tokens
        ),
        icon_button(
            Icon::FileText,
            tr("Blame: quem mudou cada linha"),
            open(FileTab::Blame),
            tokens
        ),
    ]
    .spacing(2)
    .into()
}

pub(super) fn side_click_index(item: &SideItem) -> usize {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{item:?}").hash(&mut hasher);
    hasher.finish() as usize
}

// ---------------------------------------------------------------------------------------
// Linhas de alteracoes locais
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeGroup {
    Conflict,
    Unstaged,
    Staged,
}

pub struct ChangeRow {
    pub sel: ChangeSel,
    pub kind: ChangeKind,
    pub group: ChangeGroup,
}

/// Textos de um lado do conflito.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SideWords {
    mine: bool,
    title: &'static str,
    named: &'static str,
    all: &'static str,
    pick: &'static str,
}

const MY_SIDE: SideWords = SideWords {
    mine: true,
    title: "Minha versão",
    named: "Minha versão ({name})",
    all: "Minha em todos",
    pick: "Usar a minha",
};

const THEIR_SIDE: SideWords = SideWords {
    mine: false,
    title: "Versão deles",
    named: "Versão deles ({name})",
    all: "Deles em todos",
    pick: "Usar a deles",
};

/// Textos dos lados `ours` e `theirs` do git. Num rebase o git troca os papeis: ele parte da
/// outra branch e reaplica os commits da pessoa, entao a versao dela e `theirs`.
fn side_words(op: Option<InProgress>) -> (SideWords, SideWords) {
    if op == Some(InProgress::Rebase) {
        (THEIR_SIDE, MY_SIDE)
    } else {
        (MY_SIDE, THEIR_SIDE)
    }
}

/// Arquivos das duas listas: conflitos e nao preparados (inclusive novos), depois os
/// preparados.
pub fn change_rows(status: &RepoStatus) -> Vec<ChangeRow> {
    let mut rows = Vec::new();
    for e in status.conflicted() {
        rows.push(ChangeRow {
            sel: ChangeSel {
                path: e.path.clone(),
                orig_path: None,
                side: DiffSide::Unstaged,
            },
            kind: ChangeKind::Unmerged,
            group: ChangeGroup::Conflict,
        });
    }
    let mut unstaged: Vec<ChangeRow> = Vec::new();
    for e in &status.entries {
        if e.is_conflicted() {
            continue;
        }
        if e.is_untracked() {
            unstaged.push(ChangeRow {
                sel: ChangeSel {
                    path: e.path.clone(),
                    orig_path: None,
                    side: DiffSide::Untracked,
                },
                kind: ChangeKind::Untracked,
                group: ChangeGroup::Unstaged,
            });
        } else if let Some(kind) = e.worktree {
            unstaged.push(ChangeRow {
                sel: ChangeSel {
                    path: e.path.clone(),
                    orig_path: None,
                    side: DiffSide::Unstaged,
                },
                kind,
                group: ChangeGroup::Unstaged,
            });
        }
    }
    unstaged.sort_by(|a, b| a.sel.path.cmp(&b.sel.path));
    rows.extend(unstaged);
    let mut staged: Vec<ChangeRow> = status
        .staged()
        .filter_map(|e| {
            Some(ChangeRow {
                sel: ChangeSel {
                    path: e.path.clone(),
                    orig_path: e.orig_path.clone(),
                    side: DiffSide::Staged,
                },
                kind: e.index?,
                group: ChangeGroup::Staged,
            })
        })
        .collect();
    staged.sort_by(|a, b| a.sel.path.cmp(&b.sel.path));
    rows.extend(staged);
    rows
}

// ---------------------------------------------------------------------------------------
// Barra lateral
// ---------------------------------------------------------------------------------------

/// Pasta ou branch na arvore de nomes com `/`.
#[derive(Default)]
struct Tree<'a> {
    folders: BTreeMap<String, Tree<'a>>,
    leaves: Vec<&'a BranchRef>,
}

fn build_tree<'a>(branches: impl Iterator<Item = (&'a str, &'a BranchRef)>) -> Tree<'a> {
    let mut root = Tree::default();
    for (name, b) in branches {
        let mut node = &mut root;
        let mut parts: Vec<&str> = name.split('/').collect();
        parts.pop();
        for part in parts {
            node = node.folders.entry(part.to_string()).or_default();
        }
        node.leaves.push(b);
    }
    root
}

pub fn sidebar(view: &GitView, tokens: ThemeTokens, mono: Font, width: f32) -> Element<'_, Msg> {
    let repo_name = view
        .root
        .as_ref()
        .and_then(|r| r.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Git".to_string());

    let header = row![
        text(repo_name)
            .size(14)
            .font(tokens.font_semibold())
            .color(tokens.text_primary)
            .wrapping(Wrapping::None),
        horizontal_space(),
        icon_button(Icon::Refresh, tr("Recarregar"), Msg::Refresh, tokens),
    ]
    .align_y(Alignment::Center)
    .padding([0, 4]);

    let nav = |icon: Icon, text_label: &'static str, count: Option<usize>, mode: Mode| {
        let active = view.mode == mode && view.side_item.is_none();
        let mut r = row![
            icons::icon(
                icon,
                15.0,
                if active {
                    tokens.accent
                } else {
                    tokens.text_muted
                }
            ),
            text(tr(text_label))
                .size(13)
                .font(if active {
                    tokens.font_medium()
                } else {
                    tokens.font_regular()
                })
                .color(if active {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                }),
            horizontal_space(),
        ]
        .spacing(9)
        .align_y(Alignment::Center);
        if let Some(n) = count.filter(|n| *n > 0) {
            r = r.push(
                container(text(n.to_string()).size(10).font(tokens.font_semibold()))
                    .padding([1, 6])
                    .style(theme::count_pill(true)),
            );
        }
        button(r)
            .width(Length::Fill)
            .padding([6, 9])
            .style(theme::nav_item_button(active))
            .on_press(Msg::SetMode(mode))
    };

    let filter = text_input(tr("Filtrar branches e tags"), &view.sidebar_filter)
        .on_input(Msg::SidebarFilter)
        .padding([5, 8])
        .size(12)
        .font(tokens.font_regular())
        .style(theme::command_input_style);

    let mut body = Column::new().spacing(2);
    if view.root.is_some() {
        body = body.push(view.view_favorites(tokens, mono));
        body = body.push(view.view_branches(tokens, mono));
        body = body.push(view.view_remotes(tokens, mono));
        body = body.push(view.view_tags(tokens));
        body = body.push(view.view_stashes(tokens));
        body = body.push(view.view_submodules(tokens));
        body = body.push(view.view_worktrees(tokens));
        body = body.push(view.view_pull_requests(tokens));
    }

    let dragging = view
        .drag
        .as_ref()
        .is_some_and(|d| view.drag_over.as_ref().is_some_and(|o| o != d));
    let drag_hint = dragging.then(|| {
        container(
            row![
                icons::icon(Icon::GitMerge, 12.0, tokens.accent),
                text(tr("Solte numa branch local para mesclar ou fazer rebase"))
                    .size(11)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .style(|theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(with_alpha(t.accent, 0.10))),
                border: Border {
                    color: with_alpha(t.accent, 0.4),
                    width: 1.0,
                    radius: theme::radius::CONTROL.into(),
                },
                ..Default::default()
            }
        })
    });

    let panel = container(
        column![
            header,
            column![
                nav(
                    Icon::Edit,
                    "Alterações locais",
                    Some(view.change_count()),
                    Mode::Changes
                ),
                nav(Icon::GitCommit, "Todos os commits", None, Mode::History),
            ]
            .spacing(2),
            filter,
            scrollable(body.padding(Padding {
                right: 8.0,
                ..Padding::ZERO
            }))
            .style(theme::subtle_scrollbar)
            .height(Length::Fill),
        ]
        .push_maybe(drag_hint)
        .push_maybe(
            view.side_item
                .as_ref()
                .filter(|_| view.root.is_some() && !dragging)
                .map(|item| view.side_actions(item, tokens)),
        )
        .spacing(10),
    )
    .width(Length::Fixed(width))
    .height(Length::Fill)
    .padding(Padding {
        top: 12.0,
        right: 6.0,
        bottom: 8.0,
        left: 12.0,
    })
    .style(theme::sidebar_container);
    // Soltar fora de uma branch cancela o arraste.
    mouse_area(panel).on_release(Msg::DragEnd).into()
}

impl GitView {
    fn section_header<'a>(
        &self,
        section: Section,
        text_label: &'a str,
        count: usize,
        tokens: ThemeTokens,
    ) -> Element<'a, Msg> {
        let open = !self.collapsed.contains(&section) || !self.sidebar_filter.is_empty();
        button(
            row![
                icons::icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    11.0,
                    tokens.text_muted
                ),
                text(text_label)
                    .size(12)
                    .font(tokens.font_semibold())
                    .color(tokens.text_secondary),
                horizontal_space(),
                muted(count.to_string(), tokens).size(11),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 8.0,
            bottom: 4.0,
            left: 4.0,
        })
        .style(theme::bare_button)
        .on_press(Msg::ToggleSection(section))
        .into()
    }

    fn matches_filter(&self, name: &str) -> bool {
        self.sidebar_filter.is_empty()
            || name
                .to_lowercase()
                .contains(&self.sidebar_filter.to_lowercase())
    }

    fn view_branches(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let locals: Vec<&BranchRef> = self
            .refs
            .locals
            .iter()
            .filter(|b| self.matches_filter(&b.name))
            .collect();
        let mut col = Column::new().push(self.section_header(
            Section::Branches,
            "Branches",
            locals.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Branches) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        let tree = build_tree(locals.into_iter().map(|b| (b.name.as_str(), b)));
        col = col.push(self.view_tree(&tree, "local", 0, false, tokens, mono));
        col.into()
    }

    /// Branches marcadas como favoritas, locais ou remotas, antes de todas as outras.
    fn view_favorites(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut rows: Vec<(&BranchRef, bool)> = Vec::new();
        for r in &self.favorites {
            if let Some(name) = r.strip_prefix("refs/heads/") {
                if let Some(b) = self.refs.locals.iter().find(|b| b.name == name) {
                    rows.push((b, false));
                }
            } else if let Some(name) = r.strip_prefix("refs/remotes/") {
                if let Some(b) = self.refs.remotes.iter().find(|b| b.name == name) {
                    rows.push((b, true));
                }
            }
        }
        rows.retain(|(b, _)| self.matches_filter(&b.name));
        if rows.is_empty() {
            return Space::new(Length::Fill, Length::Shrink).into();
        }
        let mut col = Column::new().push(self.section_header(
            Section::Favorites,
            tr("Favoritas"),
            rows.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Favorites) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        for (b, remote) in rows {
            col = col.push(self.view_branch_row(b, 0, remote, true, tokens, mono));
        }
        col.into()
    }

    fn view_remotes(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let remotes: Vec<&BranchRef> = self
            .refs
            .remotes
            .iter()
            .filter(|b| self.matches_filter(&b.name))
            .collect();
        let mut col = Column::new().push(self.section_header(
            Section::Remotes,
            tr("Remotos"),
            self.refs.remote_names.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Remotes) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        let tree = build_tree(remotes.into_iter().map(|b| (b.name.as_str(), b)));
        col = col.push(self.view_tree(&tree, "remote", 0, true, tokens, mono));
        col.into()
    }

    fn view_tree<'a>(
        &'a self,
        tree: &Tree<'a>,
        key: &str,
        depth: usize,
        remote: bool,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let indent = 14.0 * depth as f32;
        let mut col = Column::new().spacing(1);
        for (name, sub) in &tree.folders {
            let folder_key = format!("{key}/{name}");
            let open =
                !self.closed_folders.contains(&folder_key) || !self.sidebar_filter.is_empty();
            let is_remote_root = remote && depth == 0;
            col = col.push(
                button(
                    row![
                        Space::with_width(Length::Fixed(indent)),
                        icons::icon(
                            if open {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            10.0,
                            tokens.text_muted
                        ),
                        icons::icon(
                            if is_remote_root {
                                Icon::Globe
                            } else if open {
                                Icon::FolderOpen
                            } else {
                                Icon::Folder
                            },
                            14.0,
                            tokens.text_muted
                        ),
                        text(name.clone())
                            .size(13)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([4, 6])
                .style(side_row_style(false))
                .on_press(Msg::ToggleFolder(folder_key.clone())),
            );
            if open {
                col = col.push(self.view_tree(sub, &folder_key, depth + 1, remote, tokens, mono));
            }
        }
        for b in &tree.leaves {
            col = col.push(self.view_branch_row(b, depth, remote, false, tokens, mono));
        }
        col.into()
    }

    #[allow(clippy::too_many_arguments)]
    fn view_branch_row<'a>(
        &'a self,
        b: &'a BranchRef,
        depth: usize,
        remote: bool,
        full_name: bool,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let item = if remote {
            SideItem::Remote(b.name.clone())
        } else {
            SideItem::Local(b.name.clone())
        };
        let selected = self.side_item.as_ref() == Some(&item);
        let favorite = self.favorites.contains(&full_ref(&item));
        let leaf = if full_name {
            b.name.clone()
        } else {
            b.name.rsplit('/').next().unwrap_or(&b.name).to_string()
        };
        let mut r = row![
            Space::with_width(Length::Fixed(14.0 * depth as f32 + 16.0)),
            icons::icon(
                if b.is_head {
                    Icon::Check
                } else {
                    Icon::GitBranch
                },
                13.0,
                if b.is_head {
                    tokens.accent
                } else {
                    tokens.text_muted
                }
            ),
            text(leaf)
                .size(13)
                .font(if b.is_head {
                    tokens.font_semibold()
                } else {
                    tokens.font_regular()
                })
                .color(if b.is_head {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                })
                .wrapping(Wrapping::None),
            horizontal_space(),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if b.ahead > 0 {
            r = r.push(
                text(format!("↑{}", b.ahead))
                    .font(mono)
                    .size(11)
                    .color(tokens.accent),
            );
        }
        if b.behind > 0 {
            r = r.push(
                text(format!("↓{}", b.behind))
                    .font(mono)
                    .size(11)
                    .color(tokens.warning),
            );
        }
        if b.gone {
            r = r.push(muted(tr("sumiu"), tokens).size(11));
        }
        if favorite && !full_name {
            r = r.push(icons::icon(Icon::Star, 11.0, tokens.warning));
        }
        let dragging = self.drag.is_some();
        let target = dragging
            && self.drag_over.as_ref() == Some(&item)
            && self.drag.as_ref() != Some(&item)
            && !remote;
        let hovered = self.hover_side.as_ref() == Some(&item);
        mouse_area(
            container(r)
                .width(Length::Fill)
                .padding([4, 6])
                .style(move |theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    let bg = if target {
                        with_alpha(t.accent, 0.18)
                    } else if selected {
                        t.sel
                    } else if hovered {
                        t.hover
                    } else {
                        Color::TRANSPARENT
                    };
                    container::Style {
                        background: Some(Background::Color(bg)),
                        border: Border {
                            color: if target { t.accent } else { Color::TRANSPARENT },
                            width: if target { 1.0 } else { 0.0 },
                            radius: theme::radius::TREE.into(),
                        },
                        ..Default::default()
                    }
                }),
        )
        .interaction(if dragging {
            iced::mouse::Interaction::Grabbing
        } else {
            iced::mouse::Interaction::Pointer
        })
        .on_press(Msg::SidePress(item.clone()))
        .on_release(Msg::SideRelease(item.clone()))
        .on_enter(Msg::SideHover(item.clone(), true))
        .on_exit(Msg::SideHover(item, false))
        .into()
    }

    fn view_tags(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let tags: Vec<_> = self
            .refs
            .tags
            .iter()
            .filter(|t| self.matches_filter(&t.name))
            .collect();
        let mut col = Column::new().spacing(1).push(self.section_header(
            Section::Tags,
            "Tags",
            tags.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Tags) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        for t in tags {
            let item = SideItem::Tag(t.name.clone());
            let selected = self.side_item.as_ref() == Some(&item);
            col = col.push(
                button(
                    row![
                        Space::with_width(Length::Fixed(16.0)),
                        icons::icon(Icon::Tag, 13.0, tokens.warning),
                        label(t.name.clone(), tokens)
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([4, 6])
                .style(side_row_style(selected))
                .on_press(Msg::SelectSide(item.clone())),
            );
        }
        col.into()
    }

    /// Linha simples da barra lateral: icone, titulo, linha de baixo e um rotulo a direita.
    fn side_row<'a>(
        &'a self,
        item: SideItem,
        icon: Element<'a, Msg>,
        title: String,
        sub: Option<String>,
        badge: Option<(String, Color)>,
        tokens: ThemeTokens,
    ) -> Element<'a, Msg> {
        let selected = self.side_item.as_ref() == Some(&item);
        // A barra lateral tem largura fixa: corta com reticencias para caber numa linha.
        let title = ellipsize(&title, 25);
        let sub = sub.map(|s| ellipsize(&s, 32));
        let mut text_col = Column::new().spacing(1).push(
            label(title, tokens)
                .color(tokens.text_secondary)
                .wrapping(Wrapping::None),
        );
        if let Some(sub) = sub {
            text_col = text_col.push(muted(sub, tokens).size(11).wrapping(Wrapping::None));
        }
        let mut r = row![
            Space::with_width(Length::Fixed(16.0)),
            icon,
            container(text_col).width(Length::Fill).clip(true),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some((badge, color)) = badge {
            r = r.push(
                container(
                    text(badge)
                        .size(10)
                        .font(tokens.font_semibold())
                        .color(color),
                )
                .padding([1, 5])
                .style(move |_: &Theme| container::Style {
                    background: Some(Background::Color(with_alpha(color, 0.14))),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..Default::default()
                }),
            );
        }
        button(r)
            .width(Length::Fill)
            .padding([4, 6])
            .style(side_row_style(selected))
            .on_press(Msg::SelectSide(item))
            .into()
    }

    fn view_submodules(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        use orbit_core::git_extras::SubmoduleState;
        let subs: Vec<_> = self
            .submodules
            .iter()
            .filter(|s| self.matches_filter(&s.path))
            .collect();
        if subs.is_empty() {
            return Space::new(Length::Fill, Length::Shrink).into();
        }
        let mut col = Column::new().spacing(1).push(self.section_header(
            Section::Submodules,
            tr("Submódulos"),
            subs.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Submodules) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        for s in subs {
            let badge = match s.state {
                SubmoduleState::Ok => None,
                SubmoduleState::NotInitialized => {
                    Some((tr("não baixado").to_string(), tokens.text_muted))
                }
                SubmoduleState::Changed => Some((tr("outro commit").to_string(), tokens.warning)),
                SubmoduleState::Conflict => Some((tr("conflito").to_string(), tokens.danger)),
            };
            let sub = Some(match &s.describe {
                Some(d) => format!("{} · {d}", git_history::short_oid(&s.oid)),
                None => git_history::short_oid(&s.oid).to_string(),
            });
            col = col.push(self.side_row(
                SideItem::Submodule(s.path.clone()),
                icons::icon(Icon::Package, 13.0, tokens.text_muted),
                s.path.clone(),
                sub,
                badge,
                tokens,
            ));
        }
        col.into()
    }

    fn view_worktrees(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        // Uma so e a propria pasta: nada a mostrar.
        if self.worktrees.len() < 2 {
            return Space::new(Length::Fill, Length::Shrink).into();
        }
        let mut col = Column::new().spacing(1).push(self.section_header(
            Section::Worktrees,
            "Worktrees",
            self.worktrees.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Worktrees) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        for w in &self.worktrees {
            let here = self.root.as_deref() == Some(w.path.as_path());
            let title = w
                .branch
                .clone()
                .unwrap_or_else(|| trf("HEAD solto em {oid}", &[("oid", &w.head)]));
            if !self.matches_filter(&title) {
                continue;
            }
            let badge = if here {
                Some((tr("aqui").to_string(), tokens.accent))
            } else if w.prunable {
                Some((tr("sumiu").to_string(), tokens.warning))
            } else if w.locked {
                Some((tr("travada").to_string(), tokens.text_muted))
            } else {
                None
            };
            col = col.push(
                self.side_row(
                    SideItem::Worktree(w.path.clone()),
                    icons::icon(Icon::FolderTree, 13.0, tokens.text_muted),
                    title,
                    // So o nome da pasta: o caminho inteiro fica em "Copiar caminho".
                    Some(
                        w.path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| w.path.display().to_string()),
                    ),
                    badge,
                    tokens,
                ),
            );
        }
        col.into()
    }

    fn view_pull_requests(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let prs = match &self.prs {
            Some(Ok(None)) => return Space::new(Length::Fill, Length::Shrink).into(),
            None if !self.prs_loading => return Space::new(Length::Fill, Length::Shrink).into(),
            Some(Ok(Some(prs))) => Some(prs),
            _ => None,
        };
        let count = prs.map_or(0, |p| p.len());
        let mut col = Column::new().spacing(1).push(self.section_header(
            Section::PullRequests,
            "Pull requests",
            count,
            tokens,
        ));
        if self.collapsed.contains(&Section::PullRequests) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        let note = |t: String| {
            container(muted(t, tokens).size(12)).padding(Padding {
                left: 22.0,
                top: 2.0,
                bottom: 4.0,
                right: 4.0,
            })
        };
        match (&self.prs, prs) {
            (_, Some(prs)) => {
                if prs.is_empty() {
                    col = col.push(note(tr("Nenhum pull request aberto").into()));
                }
                for pr in prs {
                    if !self.matches_filter(&pr.title) && !self.matches_filter(&pr.branch) {
                        continue;
                    }
                    let mut sub = pr.branch.clone();
                    if !pr.author.is_empty() {
                        sub.push_str(" · ");
                        sub.push_str(&pr.author);
                    }
                    col = col.push(
                        self.side_row(
                            SideItem::PullRequest(pr.number),
                            icons::icon(Icon::GitPullRequest, 13.0, tokens.success),
                            format!("#{} {}", pr.number, pr.title),
                            Some(sub),
                            pr.draft
                                .then(|| (tr("rascunho").to_string(), tokens.text_muted)),
                            tokens,
                        ),
                    );
                }
            }
            (Some(Err(err)), _) => col = col.push(note(err.clone())),
            _ => col = col.push(note(tr("Lendo pull requests...").into())),
        }
        col.into()
    }

    fn view_stashes(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let mut col = Column::new().spacing(1).push(self.section_header(
            Section::Stashes,
            "Stashes",
            self.stashes.len(),
            tokens,
        ));
        if self.collapsed.contains(&Section::Stashes) && self.sidebar_filter.is_empty() {
            return col.into();
        }
        if self.stashes.is_empty() {
            col = col.push(
                container(muted(tr("Nenhum stash"), tokens).size(12)).padding(Padding {
                    left: 22.0,
                    top: 2.0,
                    bottom: 4.0,
                    right: 0.0,
                }),
            );
        }
        for s in &self.stashes {
            if !self.matches_filter(&s.message) {
                continue;
            }
            let item = SideItem::Stash(s.selector.clone());
            let selected = self.side_item.as_ref() == Some(&item);
            col = col.push(
                button(
                    row![
                        Space::with_width(Length::Fixed(16.0)),
                        icons::icon(Icon::Stash, 13.0, tokens.text_muted),
                        column![
                            label(s.title().to_string(), tokens)
                                .color(tokens.text_secondary)
                                .wrapping(Wrapping::None),
                            muted(format_time(s.time), tokens).size(11),
                        ]
                        .spacing(1),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([4, 6])
                .style(side_row_style(selected))
                .on_press(Msg::SelectSide(item.clone())),
            );
        }
        col.into()
    }

    /// Acoes do item escolhido na barra lateral, numa faixa logo abaixo dele.
    fn side_actions<'a>(&'a self, item: &SideItem, tokens: ThemeTokens) -> Element<'a, Msg> {
        let busy = self.busy.is_some();
        let on = |msg: Msg| (!busy).then_some(msg);
        let head = self.refs.head_branch.clone();
        let mut buttons: Vec<Element<'a, Msg>> = Vec::new();
        match item {
            SideItem::Local(name) => {
                let is_head = head.as_deref() == Some(name.as_str());
                if !is_head {
                    buttons.push(menu_item(
                        Some(Icon::Check),
                        "Checkout",
                        on(Msg::Run(Op::Checkout(name.clone()))),
                        false,
                        tokens,
                    ));
                    if let Some(head) = &head {
                        buttons.push(menu_item(
                            Some(Icon::GitMerge),
                            trf("Mesclar em {name}", &[("name", head)]),
                            on(Msg::Run(Op::Merge(name.clone()))),
                            false,
                            tokens,
                        ));
                        buttons.push(menu_item(
                            None,
                            tr("Rebase da atual sobre esta"),
                            on(Msg::Run(Op::Rebase(name.clone()))),
                            false,
                            tokens,
                        ));
                    }
                    buttons.push(menu_item(
                        Some(Icon::Trash),
                        tr("Apagar"),
                        on(Msg::Run(Op::DeleteBranch {
                            name: name.clone(),
                            force: false,
                        })),
                        true,
                        tokens,
                    ));
                } else {
                    buttons.push(menu_item(
                        Some(Icon::Plus),
                        tr("Nova branch daqui"),
                        on(Msg::Open(Dialog::NewBranch {
                            name: String::new(),
                            at: None,
                            checkout: true,
                        })),
                        false,
                        tokens,
                    ));
                }
            }
            SideItem::Remote(name) => {
                let local = name.split_once('/').map(|(_, b)| b).unwrap_or(name);
                let local_exists = self.refs.locals.iter().any(|b| b.name == local);
                buttons.push(menu_item(
                    Some(Icon::Check),
                    "Checkout",
                    on(Msg::Run(Op::CheckoutRemote {
                        name: name.clone(),
                        local_exists,
                    })),
                    false,
                    tokens,
                ));
                if let Some(head) = &head {
                    buttons.push(menu_item(
                        Some(Icon::GitMerge),
                        trf("Mesclar em {name}", &[("name", head)]),
                        on(Msg::Run(Op::Merge(name.clone()))),
                        false,
                        tokens,
                    ));
                }
                buttons.push(menu_item(
                    Some(Icon::Trash),
                    tr("Apagar no remoto"),
                    on(Msg::Run(Op::DeleteRemoteBranch(name.clone()))),
                    true,
                    tokens,
                ));
            }
            SideItem::Tag(name) => {
                if let Some(t) = self.refs.tags.iter().find(|t| &t.name == name) {
                    buttons.push(menu_item(
                        Some(Icon::Check),
                        "Checkout",
                        on(Msg::Run(Op::CheckoutDetached(t.oid.clone()))),
                        false,
                        tokens,
                    ));
                }
                buttons.push(menu_item(
                    Some(Icon::Trash),
                    tr("Apagar"),
                    on(Msg::Run(Op::DeleteTag(name.clone()))),
                    true,
                    tokens,
                ));
            }
            SideItem::Stash(sel) => {
                buttons.push(menu_item(
                    None,
                    tr("Aplicar"),
                    on(Msg::Run(Op::StashApply {
                        selector: sel.clone(),
                        pop: false,
                    })),
                    false,
                    tokens,
                ));
                buttons.push(menu_item(
                    None,
                    tr("Aplicar e apagar"),
                    on(Msg::Run(Op::StashApply {
                        selector: sel.clone(),
                        pop: true,
                    })),
                    false,
                    tokens,
                ));
                buttons.push(menu_item(
                    Some(Icon::Trash),
                    tr("Apagar"),
                    on(Msg::Run(Op::StashDrop(sel.clone()))),
                    true,
                    tokens,
                ));
            }
            SideItem::Submodule(path) => {
                buttons.push(menu_item(
                    Some(Icon::Pull),
                    tr("Baixar ou atualizar"),
                    on(Msg::Run(Op::UpdateSubmodule(path.clone()))),
                    false,
                    tokens,
                ));
                if let Some(root) = &self.root {
                    buttons.push(menu_item(
                        Some(Icon::Terminal),
                        tr("Abrir terminal aqui"),
                        Some(Msg::OpenTerminal(root.join(path))),
                        false,
                        tokens,
                    ));
                }
            }
            SideItem::Worktree(path) => {
                let here = self.root.as_deref() == Some(path.as_path());
                let main = self.worktrees.first().map(|w| &w.path) == Some(path);
                buttons.push(menu_item(
                    Some(Icon::Terminal),
                    tr("Abrir terminal aqui"),
                    Some(Msg::OpenTerminal(path.clone())),
                    false,
                    tokens,
                ));
                buttons.push(menu_item(
                    Some(Icon::Copy),
                    tr("Copiar caminho"),
                    Some(Msg::CopyText(path.display().to_string())),
                    false,
                    tokens,
                ));
                if !here && !main {
                    buttons.push(menu_item(
                        Some(Icon::Trash),
                        tr("Remover"),
                        on(Msg::Run(Op::RemoveWorktree(path.clone()))),
                        true,
                        tokens,
                    ));
                }
            }
            SideItem::PullRequest(n) => {
                if let Some(pr) = self.pull_request(*n) {
                    buttons.push(menu_item(
                        Some(Icon::ExternalLink),
                        tr("Abrir no GitHub"),
                        Some(Msg::OpenUrl(pr.url.clone())),
                        false,
                        tokens,
                    ));
                    // A branch do PR, quando ela esta num remoto daqui.
                    if let Some(remote) = self.refs.remotes.iter().find(|b| {
                        b.name.split_once('/').map(|(_, n)| n) == Some(pr.branch.as_str())
                    }) {
                        let local_exists = self.refs.locals.iter().any(|b| b.name == pr.branch);
                        buttons.push(menu_item(
                            Some(Icon::Check),
                            trf("Checkout de {name}", &[("name", &pr.branch)]),
                            on(Msg::Run(Op::CheckoutRemote {
                                name: remote.name.clone(),
                                local_exists,
                            })),
                            false,
                            tokens,
                        ));
                        buttons.push(menu_item(
                            Some(Icon::GitCommit),
                            tr("Mostrar só esta no grafo"),
                            Some(Msg::GraphOnly(vec![format!(
                                "refs/remotes/{}",
                                remote.name
                            )])),
                            false,
                            tokens,
                        ));
                    }
                }
            }
        }
        if matches!(item, SideItem::Local(_) | SideItem::Remote(_)) {
            let refname = full_ref(item);
            let favorite = self.favorites.contains(&refname);
            let only_this = self.graph_only == [refname.clone()];
            // Apagar continua por ultimo.
            let has_delete = match item {
                SideItem::Local(name) => head.as_deref() != Some(name.as_str()),
                _ => true,
            };
            let at = if has_delete {
                buttons.len().saturating_sub(1)
            } else {
                buttons.len()
            };
            let mut extra: Vec<Element<'a, Msg>> = Vec::new();
            extra.push(menu_item(
                Some(Icon::Star),
                if favorite {
                    tr("Tirar das favoritas")
                } else {
                    tr("Marcar como favorita")
                },
                on(Msg::Run(Op::Favorite {
                    refname: refname.clone(),
                    on: !favorite,
                })),
                false,
                tokens,
            ));
            extra.push(menu_item(
                Some(Icon::GitCommit),
                if only_this {
                    tr("Mostrar todas no grafo")
                } else {
                    tr("Mostrar só esta no grafo")
                },
                Some(Msg::GraphOnly(if only_this {
                    Vec::new()
                } else {
                    vec![refname]
                })),
                false,
                tokens,
            ));
            for (i, e) in extra.into_iter().enumerate() {
                buttons.insert(at + i, e);
            }
        }
        let (icon, name) = match item {
            SideItem::Submodule(path) => (Icon::Package, path.clone()),
            SideItem::Worktree(path) => (
                Icon::FolderTree,
                self.worktrees
                    .iter()
                    .find(|w| &w.path == path)
                    .and_then(|w| w.branch.clone())
                    .unwrap_or_else(|| path.display().to_string()),
            ),
            SideItem::PullRequest(n) => (
                Icon::GitPullRequest,
                self.pull_request(*n)
                    .map(|p| format!("#{} {}", p.number, p.title))
                    .unwrap_or_else(|| format!("#{n}")),
            ),
            SideItem::Local(n) => (Icon::GitBranch, n.clone()),
            SideItem::Remote(n) => (Icon::Globe, n.clone()),
            SideItem::Tag(n) => (Icon::Tag, n.clone()),
            SideItem::Stash(sel) => (
                Icon::Stash,
                self.stashes
                    .iter()
                    .find(|s| &s.selector == sel)
                    .map(|s| s.title().to_string())
                    .unwrap_or_else(|| sel.clone()),
            ),
        };
        let mut menu = Column::new().spacing(1).push(
            container(
                row![
                    icons::icon(icon, 12.0, tokens.text_muted),
                    text(name)
                        .size(12)
                        .font(tokens.font_semibold())
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([4, 8])
            .clip(true),
        );
        for b in buttons {
            menu = menu.push(b);
        }
        container(
            container(menu)
                .width(Length::Fill)
                .padding(4)
                .style(|theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: Some(Background::Color(t.raised)),
                        border: Border {
                            color: t.line,
                            width: 1.0,
                            radius: theme::radius::CONTROL.into(),
                        },
                        ..Default::default()
                    }
                }),
        )
        .padding(Padding {
            top: 4.0,
            right: 6.0,
            bottom: 0.0,
            left: 0.0,
        })
        .into()
    }

    // -----------------------------------------------------------------------------------
    // Area principal
    // -----------------------------------------------------------------------------------

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let body: Element<'_, Msg> = match (&self.error, &self.root) {
            (Some(err), _) => empty_state(
                Icon::GitBranch,
                tr("Nada de git por aqui").into(),
                error_text(err),
                tokens,
            ),
            (None, None) => empty_state(
                Icon::GitBranch,
                tr("Lendo o repositório...").into(),
                String::new(),
                tokens,
            ),
            (None, Some(_)) => {
                let content = match self.mode {
                    Mode::History => self.view_history(tokens, mono),
                    Mode::Changes => self.view_changes(tokens, mono),
                    Mode::File => self.view_file(tokens, mono),
                };
                let mut col = column![self.view_toolbar(tokens, mono)]
                    .push(horizontal_rule(1).style(theme::hairline_rule));
                if let Some(op) = self.in_progress {
                    col = col.push(self.view_in_progress(op, tokens));
                }
                col.push(content)
                    .push_maybe(
                        self.comments
                            .view_bar(self.root.as_deref(), tokens, mono)
                            .map(|bar| container(bar.map(Msg::Comment)).padding(8)),
                    )
                    .into()
            }
        };

        let mut layers = stack![container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    background: Some(Background::Color(t.bg_root)),
                    ..Default::default()
                }
            })]
        .width(Length::Fill)
        .height(Length::Fill);

        if let Some((notice, _)) = &self.notice {
            let color = if notice.is_error {
                tokens.danger
            } else {
                tokens.success
            };
            let toast = mouse_area(
                container(
                    row![
                        icons::icon(
                            if notice.is_error {
                                Icon::Alert
                            } else {
                                Icon::Check
                            },
                            14.0,
                            color
                        ),
                        text(notice.text.clone())
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_primary),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .max_width(560)
                .padding([8, 12])
                .style(move |theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: Some(Background::Color(tint(t.raised, color, 0.10))),
                        border: Border {
                            color: with_alpha(color, 0.45),
                            width: 1.0,
                            radius: theme::radius::CONTROL.into(),
                        },
                        shadow: iced::Shadow {
                            color: t.shadow,
                            offset: iced::Vector::new(0.0, 4.0),
                            blur_radius: 16.0,
                        },
                        ..Default::default()
                    }
                }),
            )
            .on_press(Msg::DismissNotice);
            layers = layers.push(
                container(toast)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(alignment::Horizontal::Center)
                    .align_y(alignment::Vertical::Bottom)
                    .padding(18),
            );
        }

        if let Some(dialog) = &self.dialog {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Msg::CloseDialog);
            let card = mouse_area(self.view_dialog(dialog, tokens, mono)).on_press(Msg::Noop);
            layers = layers.push(backdrop).push(
                container(card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(alignment::Horizontal::Center)
                    .padding(Padding {
                        top: 120.0,
                        ..Padding::ZERO
                    }),
            );
        }
        // Soltar o botao fora de um alvo cancela qualquer arraste.
        mouse_area(layers).on_release(Msg::DragEnd).into()
    }

    /// Comentarios deste repositorio num arquivo aberto (`rev` e o commit, se for de um).
    fn comments_on<'a>(
        &'a self,
        path: &'a str,
        rev: Option<&'a str>,
        diff: &FileDiff,
    ) -> OnDiff<'a> {
        self.comments.on_diff(self.root.as_deref(), path, rev, diff)
    }

    fn view_toolbar(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let busy = self.busy.is_some();
        let enabled = |msg: Msg| (!busy).then_some(msg);
        let head = self.refs.head_ref();
        let ahead = head.map_or(0, |h| h.ahead);
        let behind = head.map_or(0, |h| h.behind);
        let has_remote = !self.refs.remote_names.is_empty();
        let has_branch = head.is_some();

        let repo = self
            .root
            .as_ref()
            .and_then(|r| r.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let branch_line: Element<'_, Msg> = match (&self.refs.head_branch, &self.refs.head_oid) {
            (Some(name), _) => row![
                icons::icon(Icon::GitBranch, 12.0, tokens.accent),
                text(name.clone())
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(5)
            .align_y(Alignment::Center)
            .into(),
            (None, Some(oid)) => row![
                icons::icon(Icon::GitCommit, 12.0, tokens.warning),
                text(trf(
                    "HEAD solto em {oid}",
                    &[("oid", &git_history::short_oid(oid))]
                ))
                .size(12)
                .font(mono)
                .color(tokens.warning),
            ]
            .spacing(5)
            .align_y(Alignment::Center)
            .into(),
            (None, None) => muted(tr("sem commits"), tokens).into(),
        };
        let repo_block = container(
            column![
                text(repo)
                    .size(14)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                branch_line,
            ]
            .spacing(2),
        )
        .width(Length::Fixed(220.0))
        .padding([0, 6]);

        let sep = || {
            container(Space::new(Length::Fixed(1.0), Length::Fixed(30.0))).style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    background: Some(Background::Color(t.line)),
                    ..Default::default()
                }
            })
        };

        let remote_group = row![
            tool_button(
                Icon::Fetch,
                "Fetch",
                tr("Baixa as novidades dos remotos sem mexer nas suas branches"),
                None,
                if has_remote {
                    enabled(Msg::Run(Op::Fetch))
                } else {
                    None
                },
                tokens
            ),
            tool_button(
                Icon::Pull,
                tr("Puxar"),
                tr("Traz os commits do remoto para a branch atual"),
                Some(behind),
                if has_branch && head.is_some_and(|h| h.upstream.is_some()) {
                    enabled(Msg::Open(Dialog::Pull { rebase: false }))
                } else {
                    None
                },
                tokens
            ),
            tool_button(
                Icon::Push,
                tr("Enviar"),
                tr("Envia os commits da branch atual para o remoto"),
                Some(ahead),
                if has_branch && has_remote {
                    enabled(Msg::Open(Dialog::Push { force: false }))
                } else {
                    None
                },
                tokens
            ),
        ]
        .spacing(2);

        let dirty = self.change_count() > 0;
        let local_group = row![
            tool_button(
                Icon::Stash,
                "Stash",
                tr("Guarda as alterações locais e deixa a pasta limpa"),
                None,
                if dirty {
                    enabled(Msg::Open(Dialog::Stash {
                        message: String::new(),
                    }))
                } else {
                    None
                },
                tokens
            ),
            tool_button(
                Icon::GitBranch,
                tr("Nova branch"),
                tr("Cria uma branch a partir do commit atual"),
                None,
                enabled(Msg::Open(Dialog::NewBranch {
                    name: String::new(),
                    at: None,
                    checkout: true,
                })),
                tokens
            ),
        ]
        .spacing(2);

        let agent_group = row![
            tool_button(
                Icon::Agent,
                tr("Revisar"),
                tr("Revisar mudanças do escopo atual com agente"),
                None,
                if dirty {
                    enabled(Msg::ReviewChangesWithAgent)
                } else {
                    None
                },
                tokens
            ),
            tool_button(
                Icon::Check,
                tr("Gerar testes"),
                tr("Gerar testes para o diff atual com agente"),
                None,
                if dirty {
                    enabled(Msg::GenerateTestsForDiff)
                } else {
                    None
                },
                tokens
            ),
        ]
        .spacing(2);

        let status: Element<'_, Msg> = match &self.busy {
            Some(busy) => container(
                text(busy.clone())
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.accent),
            )
            .padding([4, 10])
            .style(theme::count_pill(true))
            .into(),
            None => Space::with_width(Length::Shrink).into(),
        };

        let right_group = row![
            status,
            tool_button(
                Icon::Terminal,
                "Terminal",
                tr("Abre um terminal na raiz do repositório"),
                None,
                self.root.clone().map(Msg::OpenTerminal),
                tokens
            ),
            tool_button(
                Icon::Refresh,
                tr("Recarregar"),
                tr("Lê de novo branches, commits e alterações"),
                None,
                Some(Msg::Refresh),
                tokens
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        container(
            row![
                repo_block,
                sep(),
                remote_group,
                sep(),
                local_group,
                sep(),
                agent_group,
                horizontal_space(),
                right_group,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([6, 12])
        .width(Length::Fill)
        .style(|theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(t.bg_chrome)),
                ..Default::default()
            }
        })
        .into()
    }

    fn view_in_progress(&self, op: InProgress, tokens: ThemeTokens) -> Element<'_, Msg> {
        let conflicts = self.status.as_ref().map_or(0, |s| s.conflicted().count());
        let hint = if conflicts > 0 {
            trf(
                "{n} arquivo(s) em conflito. Resolva e prepare cada um, depois continue.",
                &[("n", &conflicts)],
            )
        } else {
            tr("Sem conflitos. Continue para concluir.").into()
        };
        let busy = self.busy.is_some();
        container(
            row![
                icons::icon(Icon::Alert, 15.0, tokens.warning),
                text(tr(op.label()))
                    .size(13)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                muted(hint, tokens),
                horizontal_space(),
                small_button(
                    None,
                    tr("Continuar"),
                    (!busy && conflicts == 0).then_some(Msg::Run(Op::Finish { op, abort: false })),
                    false,
                    tokens
                ),
                small_button(
                    None,
                    tr("Abortar"),
                    (!busy).then_some(Msg::Run(Op::Finish { op, abort: true })),
                    true,
                    tokens
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .width(Length::Fill)
        .style(move |theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(tint(t.bg_root, t.warning, 0.10))),
                border: Border {
                    color: with_alpha(t.warning, 0.35),
                    width: 0.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
    }

    // -----------------------------------------------------------------------------------
    // Historico
    // -----------------------------------------------------------------------------------

    fn view_history(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let filter = self.commit_filter.trim().to_lowercase();
        let filtering = !filter.is_empty();
        let lanes = if filtering {
            1
        } else {
            self.graph.iter().map(|r| r.width).max().unwrap_or(1)
        };
        let graph_w = graph::column_width(lanes).max(48.0);
        let palette = graph::lane_palette(&tokens);
        let head_oid = self.refs.head_oid.as_deref();

        let graph_filter: Element<'_, Msg> = if !self.graph_only.is_empty() {
            let names: Vec<&str> = self
                .graph_only
                .iter()
                .map(|r| {
                    r.strip_prefix("refs/heads/")
                        .or_else(|| r.strip_prefix("refs/remotes/"))
                        .unwrap_or(r)
                })
                .collect();
            let label = if self.graph_only == self.favorites && self.favorites.len() > 1 {
                tr("Só favoritas").to_string()
            } else {
                trf("Só {names}", &[("names", &names.join(", "))])
            };
            tooltip(
                button(
                    row![
                        icons::icon(Icon::GitBranch, 11.0, tokens.on_accent),
                        text(label)
                            .size(11)
                            .font(tokens.font_semibold())
                            .color(tokens.on_accent)
                            .wrapping(Wrapping::None),
                        icons::icon(Icon::Close, 10.0, tokens.on_accent),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([2, 8])
                .style(theme::primary_button)
                .on_press(Msg::GraphOnly(Vec::new())),
                container(text(tr("Mostrar todas as branches de novo")).size(11))
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            )
            .into()
        } else if !self.favorites.is_empty() {
            small_button(
                Some(Icon::Star),
                tr("Só favoritas"),
                Some(Msg::GraphOnly(self.favorites.clone())),
                false,
                tokens,
            )
        } else {
            Space::with_width(Length::Shrink).into()
        };
        let header = container(
            row![
                Space::with_width(Length::Fixed(graph_w)),
                caption(tr("Descrição"), tokens)
                    .wrapping(Wrapping::None)
                    .width(Length::Fill),
                graph_filter,
                container(
                    container(
                        text_input(
                            tr("Filtrar por mensagem, autor ou hash"),
                            &self.commit_filter
                        )
                        .on_input(Msg::CommitFilter)
                        .padding([3, 8])
                        .size(12)
                        .font(tokens.font_regular())
                        .style(theme::command_input_style)
                    )
                    .max_width(240.0)
                )
                .width(Length::Fill)
                .align_x(Alignment::End),
                Space::with_width(Length::Fixed(12.0)),
                caption(tr("Autor"), tokens).width(Length::Fixed(170.0)),
                caption("Commit", tokens).width(Length::Fixed(72.0)),
                caption(tr("Data"), tokens).width(Length::Fixed(132.0)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .width(Length::Fill);

        let mut list = Column::new();
        let mut shown = 0usize;
        for (i, c) in self.commits.iter().enumerate() {
            if filtering {
                let hit = c.subject.to_lowercase().contains(&filter)
                    || c.author.to_lowercase().contains(&filter)
                    || c.oid.starts_with(&filter);
                if !hit {
                    continue;
                }
            }
            shown += 1;
            let selected = self.selected_commit.as_deref() == Some(c.oid.as_str());
            let is_head = head_oid == Some(c.oid.as_str());
            let graph_el: Element<'_, Msg> = match (filtering, self.graph.get(i)) {
                (false, Some(row)) => graph::cell(
                    GraphCell {
                        row: row.clone(),
                        palette,
                        background: tokens.bg_root,
                        is_head,
                        is_merge: c.is_merge(),
                        selected,
                        accent: tokens.accent,
                    },
                    graph_w,
                    ROW_HEIGHT,
                ),
                _ => container(icons::icon(Icon::GitCommit, 14.0, tokens.text_muted))
                    .width(Length::Fixed(graph_w))
                    .center_x(Length::Fixed(graph_w))
                    .into(),
            };
            let mut subject = Row::new().spacing(5).align_y(Alignment::Center);
            if let Some(labels) = self.labels.get(&c.oid) {
                for l in labels.iter().take(4) {
                    subject = subject.push(ref_pill(l, tokens));
                }
                if labels.len() > 4 {
                    subject = subject.push(muted(format!("+{}", labels.len() - 4), tokens));
                }
            }
            subject = subject.push(
                text(c.subject.clone())
                    .size(13)
                    .font(if is_head {
                        tokens.font_semibold()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if c.is_merge() {
                        tokens.text_secondary
                    } else {
                        tokens.text_primary
                    })
                    .wrapping(Wrapping::None),
            );
            let row_el = row![
                graph_el,
                container(subject)
                    .width(Length::Fill)
                    .height(Length::Fixed(ROW_HEIGHT))
                    .center_y(Length::Fixed(ROW_HEIGHT))
                    .clip(true),
                row![
                    avatar(&c.author, &c.email, 18.0, tokens),
                    text(c.author.clone())
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary)
                        .wrapping(Wrapping::None),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .width(Length::Fixed(170.0))
                .clip(true),
                text(c.short().to_string())
                    .font(mono)
                    .size(12)
                    .color(tokens.text_muted)
                    .width(Length::Fixed(72.0)),
                text(format_time(c.time))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .width(Length::Fixed(132.0))
                    .wrapping(Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .height(Length::Fixed(ROW_HEIGHT));
            list = list.push(
                button(row_el)
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 0.0,
                        right: 10.0,
                        bottom: 0.0,
                        left: 10.0,
                    })
                    .style(row_button_style(selected))
                    .on_press(Msg::SelectCommit(c.oid.clone())),
            );
        }
        if self.commits.is_empty() && !self.log_loading {
            list = list.push(
                container(muted(tr("Nenhum commit ainda"), tokens))
                    .padding(20)
                    .width(Length::Fill)
                    .center_x(Length::Fill),
            );
        } else if filtering && shown == 0 {
            list = list.push(
                container(muted(
                    tr("Nenhum commit carregado combina com a busca"),
                    tokens,
                ))
                .padding(20)
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        }
        if !self.log_complete && !self.commits.is_empty() {
            list = list.push(
                container(small_button(
                    None,
                    if self.log_loading {
                        tr("Carregando...")
                    } else {
                        tr("Carregar mais")
                    },
                    (!self.log_loading).then_some(Msg::LoadMore),
                    false,
                    tokens,
                ))
                .padding(10)
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        }

        let list = scrollable(list)
            .id(commit_list_id())
            .style(theme::subtle_scrollbar)
            .height(Length::Fill);

        column![
            header,
            horizontal_rule(1).style(theme::hairline_rule),
            container(list).height(Length::FillPortion(11)),
            horizontal_rule(1).style(theme::hairline_rule),
            container(self.view_detail(tokens, mono)).height(Length::FillPortion(9)),
        ]
        .into()
    }

    fn view_detail(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(detail) = &self.detail else {
            return empty_state(
                Icon::GitCommit,
                tr("Escolha um commit").into(),
                tr("O detalhe e as alterações aparecem aqui.").into(),
                tokens,
            );
        };
        let files = self.detail_files.as_ref().map_or(0, |f| f.files.len());
        let tab = |t: DetailTab, text_label: String| {
            let active = self.detail_tab == t;
            let underline = container(Space::new(Length::Fill, Length::Fixed(2.0))).style(
                move |theme: &Theme| {
                    let tk = theme::tokens_from_theme(theme);
                    container::Style {
                        background: active.then_some(Background::Color(tk.accent)),
                        ..Default::default()
                    }
                },
            );
            button(
                column![
                    text(text_label)
                        .size(13)
                        .font(if active {
                            tokens.font_semibold()
                        } else {
                            tokens.font_medium()
                        })
                        .color(if active {
                            tokens.text_primary
                        } else {
                            tokens.text_muted
                        }),
                    underline,
                ]
                .spacing(6)
                .width(Length::Shrink)
                .align_x(Alignment::Center),
            )
            .padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: 0.0,
                left: 12.0,
            })
            .style(theme::bare_button)
            .on_press(Msg::SetDetailTab(t))
        };

        let busy = self.busy.is_some();
        let on = |msg: Msg| (!busy).then_some(msg);
        let oid = detail.oid.clone();
        let is_stash = self.stashes.iter().any(|s| s.oid == oid);
        let mut actions = Row::new().spacing(4).align_y(Alignment::Center);
        if !is_stash {
            actions = actions
                .push(small_button(
                    Some(Icon::GitBranch),
                    tr("Nova branch"),
                    on(Msg::Open(Dialog::NewBranch {
                        name: String::new(),
                        at: Some(oid.clone()),
                        checkout: true,
                    })),
                    false,
                    tokens,
                ))
                .push(small_button(
                    Some(Icon::Tag),
                    "Tag",
                    on(Msg::Open(Dialog::NewTag {
                        name: String::new(),
                        at: oid.clone(),
                    })),
                    false,
                    tokens,
                ))
                .push(small_button(
                    None,
                    tr("Rebase interativo"),
                    on(Msg::StartRebase(oid.clone())),
                    false,
                    tokens,
                ))
                .push(small_button(
                    None,
                    "Cherry-pick",
                    on(Msg::Run(Op::CherryPick(oid.clone()))),
                    false,
                    tokens,
                ))
                .push(small_button(
                    None,
                    tr("Reverter"),
                    on(Msg::Run(Op::Revert(oid.clone()))),
                    false,
                    tokens,
                ))
                .push(small_button(
                    None,
                    tr("Resetar aqui"),
                    if self.refs.head_branch.is_some() {
                        on(Msg::Open(Dialog::Reset(oid.clone())))
                    } else {
                        None
                    },
                    false,
                    tokens,
                ))
                .push(small_button(
                    None,
                    "Checkout",
                    on(Msg::Run(Op::CheckoutDetached(oid.clone()))),
                    false,
                    tokens,
                ));
        }

        let tabs = row![
            tab(DetailTab::Commit, "Commit".to_string()),
            tab(
                DetailTab::Changes,
                trf("Alterações ({n})", &[("n", &files)])
            ),
            tab(DetailTab::Tree, tr("Árvore de arquivos").to_string()),
            // Numa janela estreita os botões passam para a linha de baixo.
            container(actions.wrap())
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding([4, 0]),
        ]
        .spacing(2)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 8.0,
        });

        let body = match self.detail_tab {
            DetailTab::Commit => self.view_commit_info(tokens, mono),
            DetailTab::Changes => self.view_commit_changes(tokens, mono),
            DetailTab::Tree => self.view_tree_tab(tokens, mono),
        };
        column![
            container(tabs).style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    background: Some(Background::Color(t.bg_chrome)),
                    ..Default::default()
                }
            }),
            horizontal_rule(1).style(theme::hairline_rule),
            body
        ]
        .into()
    }

    fn view_commit_info(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(d) = &self.detail else {
            return Space::new(Length::Fill, Length::Fill).into();
        };
        let person = |title: &'static str, name: &str, email: &str, time: i64| {
            row![
                avatar(name, email, 32.0, tokens),
                column![
                    caption(tr(title), tokens),
                    row![
                        text(name.to_string())
                            .size(14)
                            .font(tokens.font_semibold())
                            .color(tokens.text_primary),
                        muted(email.to_string(), tokens),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    muted(format_time(time), tokens),
                ]
                .spacing(2),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        };
        let mut people =
            Row::new()
                .spacing(48)
                .push(person("Autor", &d.author, &d.author_email, d.author_time));
        if d.committer != d.author || d.committer_email != d.author_email {
            people = people.push(person(
                "Commit por",
                &d.committer,
                &d.committer_email,
                d.committer_time,
            ));
        }

        let field = |name: &'static str, value: Element<'static, Msg>| {
            row![
                caption(tr(name), tokens)
                    .width(Length::Fixed(64.0))
                    .align_x(alignment::Horizontal::Right),
                value
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        };
        let sha = row![
            text(d.oid.clone())
                .font(mono)
                .size(12)
                .color(tokens.text_secondary),
            button(icons::icon(Icon::Copy, 12.0, tokens.text_muted))
                .padding([2, 4])
                .style(theme::icon_ghost_button)
                .on_press(Msg::CopyText(d.oid.clone())),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut parents = Row::new().spacing(8);
        for p in &d.parents {
            parents = parents.push(
                button(
                    text(git_history::short_oid(p).to_string())
                        .font(mono)
                        .size(12)
                        .color(tokens.accent),
                )
                .padding(0)
                .style(theme::bare_button)
                .on_press(Msg::SelectCommit(p.clone())),
            );
        }
        if d.parents.is_empty() {
            parents = parents.push(muted(tr("nenhum (commit inicial)"), tokens));
        }

        let mut labels = Row::new().spacing(5);
        if let Some(ls) = self.labels.get(&d.oid) {
            for l in ls {
                labels = labels.push(ref_pill(l, tokens));
            }
        }

        let mut message = column![text(d.subject.clone())
            .size(15)
            .font(tokens.font_semibold())
            .color(tokens.text_primary)]
        .spacing(8);
        if !d.body.is_empty() {
            message = message.push(
                text(d.body.clone())
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary),
            );
        }

        let files_col = self.view_commit_diffs(tokens, mono);

        scrollable(
            column![
                column![
                    people,
                    row![field("SHA", sha.into()), field("Pais", parents.into())]
                        .spacing(28)
                        .align_y(Alignment::Center),
                    labels,
                    horizontal_rule(1).style(theme::hairline_rule),
                    message,
                ]
                .spacing(14)
                .padding(Padding {
                    top: 16.0,
                    right: 24.0,
                    bottom: 14.0,
                    left: 24.0,
                }),
                files_col,
            ]
            .spacing(0),
        )
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
    }

    /// Diffs de todos os arquivos do commit, um embaixo do outro, como no Fork.
    fn view_commit_diffs(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(files) = &self.detail_files else {
            return Space::new(Length::Fill, Length::Shrink).into();
        };
        let header = container(
            row![
                caption(
                    trf("{n} arquivo(s) alterado(s)", &[("n", &files.files.len())]),
                    tokens,
                )
                .size(12),
                horizontal_space(),
                layout_toggle(self.diff_layout, tokens),
            ]
            .align_y(Alignment::Center),
        )
        .padding([6, 0]);
        let mut col = Column::new().push(header);
        let Some((diffs, cut)) = &self.detail_diffs else {
            return col
                .push(container(muted(tr("Carregando..."), tokens)).padding([6, 24]))
                .into();
        };
        for item in diffs {
            let f = &item.file;
            let open = !self.collapsed_files.contains(&f.path);
            let (added, removed) = item
                .diff
                .as_ref()
                .map_or((0, 0), |d| (d.added(), d.removed()));
            let mut title = row![
                icons::icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    11.0,
                    tokens.text_muted
                ),
                kind_badge(f.kind, tokens, mono),
                path_label(&f.path, tokens),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(orig) = &f.orig_path {
                title = title.push(muted(trf("antes: {path}", &[("path", orig)]), tokens));
            }
            let rev = self.detail.as_ref().map(|d| d.oid.as_str());
            title = title
                .push(horizontal_space())
                .push(file_buttons(&f.path, rev, tokens))
                .push(
                    text(format!("+{added}"))
                        .font(mono)
                        .size(12)
                        .color(tokens.success),
                )
                .push(
                    text(format!("-{removed}"))
                        .font(mono)
                        .size(12)
                        .color(tokens.danger),
                );
            let file_header = button(title)
                .width(Length::Fill)
                .padding([6, 12])
                .style(|theme: &Theme, status: button::Status| {
                    let t = theme::tokens_from_theme(theme);
                    button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                t.hover
                            } else {
                                t.bg_chrome
                            },
                        )),
                        text_color: t.text_primary,
                        border: Border::default(),
                        ..Default::default()
                    }
                })
                .on_press(Msg::ToggleCommitFile(f.path.clone()));
            let mut card = Column::new().push(file_header);
            if open {
                card = card.push(horizontal_rule(1).style(theme::hairline_rule));
                card = card.push(match &item.diff {
                    Ok(diff) => diff_body(
                        diff,
                        None,
                        &self.comments_on(&f.path, rev, diff),
                        &self.selected_lines,
                        self.diff_layout,
                        MAX_DIFF_ROWS,
                        self.syntax
                            .diff(&f.path, syntax_theme(&tokens), diff)
                            .as_deref()
                            .map(Vec::as_slice),
                        tokens,
                        mono,
                    ),
                    Err(err) => container(muted(err.to_string(), tokens))
                        .padding([8, 12])
                        .into(),
                });
            }
            col = col.push(container(card).width(Length::Fill).clip(true).style(
                |theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        border: Border {
                            color: t.line,
                            width: 1.0,
                            radius: theme::radius::CONTROL.into(),
                        },
                        ..Default::default()
                    }
                },
            ));
        }
        if *cut || files.truncated {
            col = col.push(muted(
                tr("Commit grande: só os primeiros arquivos aparecem aqui. Veja o resto em Alterações."),
                tokens,
            ));
        }
        col.spacing(10)
            .padding(Padding {
                top: 0.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            })
            .into()
    }

    /// Arvore de todos os arquivos do commit, com o conteudo do arquivo escolhido.
    fn view_tree_tab(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(tree) = &self.tree else {
            return Space::new(Length::Fill, Length::Fill).into();
        };
        if let Some(err) = &tree.error {
            return empty_state(Icon::Alert, err.to_string(), String::new(), tokens);
        }
        if tree.loading {
            return empty_state(
                Icon::FolderTree,
                tr("Lendo os arquivos...").into(),
                String::new(),
                tokens,
            );
        }
        let changed: std::collections::HashMap<&str, ChangeKind> = self
            .detail_files
            .as_ref()
            .map(|f| f.files.iter().map(|f| (f.path.as_str(), f.kind)).collect())
            .unwrap_or_default();
        let nodes = tree_nodes(&tree.paths, &tree.open_dirs);
        let mut list = Column::new().spacing(1);
        for node in nodes {
            let indent = Space::with_width(Length::Fixed(14.0 * node.depth as f32));
            if node.is_dir {
                let open = tree.open_dirs.contains(&node.path);
                list = list.push(
                    button(
                        row![
                            indent,
                            icons::icon(
                                if open {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                10.0,
                                tokens.text_muted
                            ),
                            icons::icon(
                                if open { Icon::FolderOpen } else { Icon::Folder },
                                14.0,
                                tokens.text_muted
                            ),
                            text(node.name.to_string())
                                .size(13)
                                .font(tokens.font_regular())
                                .color(tokens.text_secondary)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([3, 6])
                    .style(side_row_style(false))
                    .on_press(Msg::ToggleTreeDir(node.path.clone())),
                );
            } else {
                let selected = tree.selected.as_deref() == Some(node.path.as_str());
                let mut r = row![
                    indent,
                    Space::with_width(Length::Fixed(10.0)),
                    icons::icon(Icon::File, 13.0, tokens.text_muted),
                    text(node.name.to_string())
                        .size(13)
                        .font(tokens.font_regular())
                        .color(if changed.contains_key(node.path.as_str()) {
                            tokens.text_primary
                        } else {
                            tokens.text_secondary
                        })
                        .wrapping(Wrapping::None),
                    horizontal_space(),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                if let Some(kind) = changed.get(node.path.as_str()) {
                    r = r.push(kind_badge(*kind, tokens, mono));
                }
                list = list.push(
                    button(r)
                        .width(Length::Fill)
                        .padding([3, 6])
                        .style(side_row_style(selected))
                        .on_press(Msg::SelectTreeFile(node.path.clone())),
                );
            }
        }
        if tree.truncated {
            list = list.push(
                container(muted(
                    tr("Lista cortada: repositório muito grande."),
                    tokens,
                ))
                .padding([6, 8]),
            );
        }
        let content: Element<'_, Msg> = match (&tree.selected, &tree.content) {
            (Some(path), Some(Ok(blob))) => {
                let body: Element<'_, Msg> = if blob.binary {
                    empty_state(
                        Icon::File,
                        tr("Arquivo binário").into(),
                        String::new(),
                        tokens,
                    )
                } else {
                    let mut col = Column::new();
                    let hl = self.syntax.lines(
                        path,
                        syntax_theme(&tokens),
                        blob.lines.iter().map(String::as_str),
                    );
                    for (i, line) in blob.lines.iter().enumerate().take(MAX_DIFF_ROWS) {
                        col = col.push(
                            row![
                                text((i + 1).to_string())
                                    .font(mono)
                                    .size(12)
                                    .color(tokens.fg4)
                                    .width(Length::Fixed(44.0))
                                    .align_x(alignment::Horizontal::Right),
                                code_text(
                                    line,
                                    hl.as_ref().and_then(|h| h.get(i)),
                                    tokens.text_secondary,
                                    mono
                                ),
                            ]
                            .spacing(12)
                            .padding([0, 12]),
                        );
                    }
                    if blob.truncated || blob.lines.len() > MAX_DIFF_ROWS {
                        col = col.push(
                            container(muted(
                                tr("Arquivo grande: só o início aparece aqui."),
                                tokens,
                            ))
                            .padding([8, 12]),
                        );
                    }
                    scrollable(col.padding([6, 0]))
                        .style(theme::subtle_scrollbar)
                        .height(Length::Fill)
                        .into()
                };
                let header = container(
                    row![
                        icons::icon(Icon::FileCode, 14.0, tokens.text_muted),
                        path_label(path, tokens),
                        horizontal_space(),
                        muted(trf("{n} linha(s)", &[("n", &blob.lines.len())]), tokens),
                        file_buttons(path, Some(&tree.oid), tokens),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .width(Length::Fill)
                .style(|theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: Some(Background::Color(t.bg_chrome)),
                        ..Default::default()
                    }
                });
                column![header, horizontal_rule(1).style(theme::hairline_rule), body].into()
            }
            (Some(_), Some(Err(err))) => {
                empty_state(Icon::Alert, err.to_string(), String::new(), tokens)
            }
            _ => Space::new(Length::Fill, Length::Fill).into(),
        };
        row![
            container(
                scrollable(list.padding(6))
                    .style(theme::subtle_scrollbar)
                    .height(Length::Fill)
            )
            .width(Length::Fixed(300.0)),
            vertical_rule(1).style(theme::hairline_rule),
            container(content).width(Length::Fill).height(Length::Fill),
        ]
        .into()
    }

    /// Historico ou blame de um arquivo, em tela cheia, com Voltar.
    fn view_file(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(file) = &self.file else {
            return Space::new(Length::Fill, Length::Fill).into();
        };
        let tab = |t: FileTab, label: &'static str| {
            let active = file.tab == t;
            button(
                text(tr(label))
                    .size(12)
                    .font(if active {
                        tokens.font_semibold()
                    } else {
                        tokens.font_medium()
                    })
                    .color(if active {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
            )
            .padding([4, 10])
            .style(side_row_style(active))
            .on_press(Msg::SetFileTab(t))
        };
        let mut head = row![
            small_button(
                Some(Icon::ChevronLeft),
                tr("Voltar"),
                Some(Msg::CloseFile),
                false,
                tokens
            ),
            icons::icon(Icon::FileCode, 14.0, tokens.text_muted),
            path_label(&file.path, tokens),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(rev) = &file.rev {
            head = head.push(muted(
                trf(
                    "a partir de {oid}",
                    &[("oid", &git_history::short_oid(rev))],
                ),
                tokens,
            ));
        }
        head = head.push(horizontal_space()).push(
            container(
                row![
                    tab(FileTab::History, "Histórico"),
                    tab(FileTab::Blame, "Blame")
                ]
                .spacing(2),
            )
            .padding(2)
            .style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    border: Border {
                        color: t.line,
                        width: 1.0,
                        radius: theme::radius::CONTROL.into(),
                    },
                    ..Default::default()
                }
            }),
        );
        let header = container(head)
            .padding([8, 12])
            .width(Length::Fill)
            .style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    background: Some(Background::Color(t.bg_chrome)),
                    ..Default::default()
                }
            });
        let body = match file.tab {
            FileTab::History => self.view_file_history(file, tokens, mono),
            FileTab::Blame => self.view_blame(file, tokens, mono),
        };
        column![header, horizontal_rule(1).style(theme::hairline_rule), body].into()
    }

    fn view_file_history<'a>(
        &'a self,
        file: &'a super::FileState,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let commits = match &file.commits {
            None => {
                return empty_state(
                    Icon::History,
                    tr("Lendo o histórico...").into(),
                    String::new(),
                    tokens,
                )
            }
            Some(Err(err)) => {
                return empty_state(Icon::Alert, error_text(err), String::new(), tokens)
            }
            Some(Ok(c)) if c.is_empty() => {
                return empty_state(
                    Icon::History,
                    tr("Nenhum commit mexeu neste arquivo").into(),
                    tr("Arquivos novos ainda não têm histórico.").into(),
                    tokens,
                )
            }
            Some(Ok(c)) => c,
        };
        let mut list = Column::new().spacing(1);
        for (i, item) in commits.iter().enumerate() {
            let c = &item.commit;
            let selected = file.selected == Some(i);
            let mut sub = row![
                avatar(&c.author, &c.email, 16.0, tokens),
                muted(c.author.clone(), tokens)
                    .size(11)
                    .wrapping(Wrapping::None),
                muted(format_time(c.time), tokens)
                    .size(11)
                    .wrapping(Wrapping::None),
                horizontal_space(),
                text(c.short().to_string())
                    .font(mono)
                    .size(11)
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if item.orig_path.is_some() {
                sub = sub.push(kind_badge(item.kind, tokens, mono));
            }
            list = list.push(
                button(
                    column![
                        text(c.subject.clone())
                            .size(13)
                            .font(tokens.font_medium())
                            .color(tokens.text_primary)
                            .wrapping(Wrapping::None),
                        sub,
                    ]
                    .spacing(3),
                )
                .width(Length::Fill)
                .padding([6, 10])
                .style(side_row_style(selected))
                .on_press(Msg::SelectFileCommit(i)),
            );
        }
        if commits.len() >= git_files::MAX_FILE_HISTORY {
            list = list.push(
                container(muted(
                    tr("Só os commits mais recentes aparecem aqui."),
                    tokens,
                ))
                .padding([6, 10]),
            );
        }
        let selected = file.selected.and_then(|i| commits.get(i));
        let right: Element<'_, Msg> = match (selected, &file.diff) {
            (Some(item), Some(Ok(diff))) => {
                let hl = self.syntax.diff(&item.path, syntax_theme(&tokens), diff);
                let header = container(
                    row![
                        kind_badge(item.kind, tokens, mono),
                        path_label(&item.path, tokens),
                        text(format!("+{}", diff.added()))
                            .font(mono)
                            .size(12)
                            .color(tokens.success),
                        text(format!("-{}", diff.removed()))
                            .font(mono)
                            .size(12)
                            .color(tokens.danger),
                        horizontal_space(),
                        small_button(
                            Some(Icon::GitCommit),
                            tr("Ver commit"),
                            Some(Msg::GotoCommit(item.commit.oid.clone())),
                            false,
                            tokens
                        ),
                        layout_toggle(self.diff_layout, tokens),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .width(Length::Fill)
                .style(|theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: Some(Background::Color(t.bg_chrome)),
                        ..Default::default()
                    }
                });
                column![
                    header,
                    horizontal_rule(1).style(theme::hairline_rule),
                    view_diff(
                        diff,
                        None,
                        self.comments_on(&item.path, Some(&item.commit.oid), diff),
                        &self.selected_lines,
                        self.diff_layout,
                        hl.as_deref().map(Vec::as_slice),
                        tokens,
                        mono
                    ),
                ]
                .into()
            }
            (_, Some(Err(err))) => empty_state(Icon::Alert, err.to_string(), String::new(), tokens),
            _ => Space::new(Length::Fill, Length::Fill).into(),
        };
        row![
            container(
                scrollable(list.padding(6))
                    .style(theme::subtle_scrollbar)
                    .height(Length::Fill)
            )
            .width(Length::Fixed(360.0)),
            vertical_rule(1).style(theme::hairline_rule),
            container(right).width(Length::Fill).height(Length::Fill),
        ]
        .into()
    }

    fn view_blame<'a>(
        &'a self,
        file: &'a super::FileState,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let rows = match &file.blame {
            None => {
                return empty_state(
                    Icon::FileText,
                    tr("Lendo quem mudou cada linha...").into(),
                    String::new(),
                    tokens,
                )
            }
            Some(Err(err)) => {
                return empty_state(Icon::Alert, error_text(err), String::new(), tokens)
            }
            Some(Ok(rows)) if rows.is_empty() => {
                return empty_state(
                    Icon::File,
                    tr("Nada para mostrar").into(),
                    tr("O arquivo está vazio ou é binário.").into(),
                    tokens,
                )
            }
            Some(Ok(rows)) => rows,
        };
        let palette = graph::lane_palette(&tokens);
        let hl = self.syntax.lines(
            &file.path,
            syntax_theme(&tokens),
            rows.iter().map(|r| r.text.as_str()),
        );
        let mut col = Column::new();
        let mut group = 0usize;
        let mut prev: Option<&str> = None;
        for (i, row_data) in rows.iter().enumerate().take(MAX_DIFF_ROWS) {
            let b = &row_data.blame;
            let first = prev != Some(b.hash.as_str());
            if first && prev.is_some() {
                group += 1;
            }
            prev = Some(b.hash.as_str());
            let gutter: Element<'_, Msg> = if first {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                b.hash.hash(&mut hasher);
                let color = palette[(hasher.finish() % palette.len() as u64) as usize];
                let hash: Element<'_, Msg> = if b.is_uncommitted() {
                    muted(tr("sem commit"), tokens).size(11).into()
                } else {
                    button(
                        text(b.short_hash().to_string())
                            .font(mono)
                            .size(11)
                            .color(color),
                    )
                    .padding(0)
                    .style(theme::bare_button)
                    .on_press(Msg::GotoCommit(b.hash.clone()))
                    .into()
                };
                tooltip(
                    row![
                        hash,
                        text(b.author.clone())
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                        horizontal_space(),
                        muted(format_time(b.author_time), tokens)
                            .size(11)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    container(text(b.summary.clone()).size(11))
                        .max_width(420)
                        .padding([4, 8])
                        .style(theme::tooltip_box),
                    tooltip::Position::Right,
                )
                .into()
            } else {
                Space::with_width(Length::Fill).into()
            };
            let shade = group % 2 == 1;
            col = col.push(
                container(
                    row![
                        container(gutter).width(Length::Fixed(300.0)).clip(true),
                        text((i + 1).to_string())
                            .font(mono)
                            .size(12)
                            .color(tokens.fg4)
                            .width(Length::Fixed(44.0))
                            .align_x(alignment::Horizontal::Right),
                        code_text(
                            &row_data.text,
                            hl.as_ref().and_then(|h| h.get(i)),
                            tokens.text_secondary,
                            mono
                        ),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(Padding {
                    top: if first { 3.0 } else { 0.0 },
                    right: 12.0,
                    bottom: 0.0,
                    left: 12.0,
                })
                .width(Length::Fill)
                .style(move |theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: shade
                            .then(|| Background::Color(with_alpha(t.text_muted, 0.05))),
                        border: Border {
                            color: if first { t.line } else { Color::TRANSPARENT },
                            width: 0.0,
                            radius: 0.0.into(),
                        },
                        ..Default::default()
                    }
                }),
            );
        }
        if rows.len() > MAX_DIFF_ROWS {
            col = col.push(
                container(muted(
                    tr("Arquivo grande: só o início aparece aqui."),
                    tokens,
                ))
                .padding([8, 12]),
            );
        }
        scrollable(col.padding([6, 0]))
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    fn view_commit_changes(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut list = Column::new().spacing(1);
        if let Some(files) = &self.detail_files {
            for f in &files.files {
                let selected = self.detail_file.as_ref().is_some_and(|(p, _)| *p == f.path);
                list = list.push(
                    button(
                        row![
                            kind_badge(f.kind, tokens, mono),
                            path_label(&f.path, tokens)
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([4, 8])
                    .style(side_row_style(selected))
                    .on_press(Msg::SelectDetailFile(f.path.clone(), f.orig_path.clone())),
                );
            }
        }
        let diff: Element<'_, Msg> = match &self.detail_diff {
            Some(Ok(diff)) => {
                let path = self.detail_file.as_ref().map_or("", |(p, _)| p.as_str());
                column![
                    diff_header(
                        path,
                        diff,
                        None,
                        self.diff_layout,
                        self.detail.as_ref().map(|d| d.oid.as_str()),
                        tokens,
                        mono
                    ),
                    horizontal_rule(1).style(theme::hairline_rule),
                    view_diff(
                        diff,
                        None,
                        self.comments_on(path, self.detail.as_ref().map(|d| d.oid.as_str()), diff),
                        &self.selected_lines,
                        self.diff_layout,
                        self.syntax
                            .diff(path, syntax_theme(&tokens), diff)
                            .as_deref()
                            .map(Vec::as_slice),
                        tokens,
                        mono
                    ),
                ]
                .into()
            }
            Some(Err(err)) => empty_state(Icon::Alert, err.to_string(), String::new(), tokens),
            None => Space::new(Length::Fill, Length::Fill).into(),
        };
        row![
            container(
                scrollable(list.padding(6))
                    .style(theme::subtle_scrollbar)
                    .height(Length::Fill)
            )
            .width(Length::Fixed(300.0)),
            vertical_rule(1).style(theme::hairline_rule),
            container(diff).width(Length::Fill).height(Length::Fill),
        ]
        .into()
    }

    // -----------------------------------------------------------------------------------
    // Alteracoes locais
    // -----------------------------------------------------------------------------------

    fn view_changes(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(status) = &self.status else {
            return empty_state(
                Icon::GitBranch,
                tr("Lendo o repositório...").into(),
                String::new(),
                tokens,
            );
        };
        let rows = change_rows(status);
        let busy = self.busy.is_some();
        let on = |msg: Msg| (!busy).then_some(msg);

        let file_row = |r: &ChangeRow| -> Element<'_, Msg> {
            let selected = self.selected_change.as_ref() == Some(&r.sel);
            let action: Element<'_, Msg> = match r.group {
                ChangeGroup::Staged => {
                    let mut paths = vec![r.sel.path.clone()];
                    if let Some(orig) = &r.sel.orig_path {
                        paths.push(orig.clone());
                    }
                    tooltip(
                        button(icons::icon(Icon::Minus, 12.0, tokens.text_muted))
                            .padding([3, 4])
                            .style(theme::icon_ghost_button)
                            .on_press_maybe(on(Msg::Run(Op::Unstage(paths)))),
                        container(text(tr("Tirar do preparo")).size(11))
                            .padding([4, 8])
                            .style(theme::tooltip_box),
                        tooltip::Position::Left,
                    )
                    .into()
                }
                ChangeGroup::Unstaged | ChangeGroup::Conflict => tooltip(
                    button(icons::icon(Icon::Plus, 12.0, tokens.text_muted))
                        .padding([3, 4])
                        .style(theme::icon_ghost_button)
                        .on_press_maybe(on(Msg::Run(Op::Stage(vec![r.sel.path.clone()])))),
                    container(
                        text(if r.group == ChangeGroup::Conflict {
                            tr("Marcar como resolvido")
                        } else {
                            tr("Preparar")
                        })
                        .size(11),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Left,
                )
                .into(),
            };
            button(
                row![
                    kind_badge(r.kind, tokens, mono),
                    container(path_label(&r.sel.path, tokens))
                        .width(Length::Fill)
                        .clip(true),
                    action,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([3, 8])
            .style(side_row_style(selected))
            .on_press(Msg::SelectChange(r.sel.clone()))
            .into()
        };

        let unstaged: Vec<&ChangeRow> = rows
            .iter()
            .filter(|r| r.group != ChangeGroup::Staged)
            .collect();
        let staged: Vec<&ChangeRow> = rows
            .iter()
            .filter(|r| r.group == ChangeGroup::Staged)
            .collect();

        let group_header = |title: String, count: usize, actions: Vec<Element<'static, Msg>>| {
            let mut r = row![
                text(title)
                    .size(12)
                    .font(tokens.font_semibold())
                    .color(tokens.text_secondary),
                container(
                    text(count.to_string())
                        .size(10)
                        .font(tokens.font_semibold())
                )
                .padding([1, 6])
                .style(theme::count_pill(count > 0)),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            for a in actions {
                r = r.push(a);
            }
            container(r).padding([8, 10])
        };

        let mut unstaged_list = Column::new().spacing(1);
        for r in &unstaged {
            unstaged_list = unstaged_list.push(file_row(r));
        }
        if unstaged.is_empty() {
            unstaged_list = unstaged_list
                .push(container(muted(tr("Nada para preparar"), tokens)).padding([6, 10]));
        }
        let mut staged_list = Column::new().spacing(1);
        for r in &staged {
            staged_list = staged_list.push(file_row(r));
        }
        if staged.is_empty() {
            staged_list = staged_list.push(
                container(muted(
                    tr("Prepare arquivos, trechos ou linhas para o próximo commit"),
                    tokens,
                ))
                .padding([6, 10]),
            );
        }

        let discard_all = {
            let tracked: Vec<String> = unstaged
                .iter()
                .filter(|r| r.sel.side == DiffSide::Unstaged && r.group == ChangeGroup::Unstaged)
                .map(|r| r.sel.path.clone())
                .collect();
            let untracked: Vec<String> = unstaged
                .iter()
                .filter(|r| r.sel.side == DiffSide::Untracked)
                .map(|r| r.sel.path.clone())
                .collect();
            (!tracked.is_empty() || !untracked.is_empty())
                .then_some(Msg::Run(Op::Discard { tracked, untracked }))
        };

        let left = column![
            group_header(
                tr("Não preparadas").into(),
                unstaged.len(),
                vec![
                    tooltip(
                        button(icons::icon(Icon::Trash, 13.0, tokens.text_muted))
                            .padding([4, 6])
                            .style(theme::danger_ghost_button)
                            .on_press_maybe(discard_all.filter(|_| !busy)),
                        container(text(tr("Descartar tudo")).size(11))
                            .padding([4, 8])
                            .style(theme::tooltip_box),
                        tooltip::Position::Bottom,
                    )
                    .into(),
                    small_button(
                        Some(Icon::Plus),
                        tr("Preparar tudo"),
                        (!unstaged.is_empty() && !busy).then_some(Msg::Run(Op::StageAll)),
                        false,
                        tokens
                    ),
                ]
            ),
            scrollable(unstaged_list.padding([0, 6]))
                .style(theme::subtle_scrollbar)
                .height(Length::FillPortion(1)),
            horizontal_rule(1).style(theme::hairline_rule),
            group_header(
                tr("Preparadas").into(),
                staged.len(),
                vec![small_button(
                    Some(Icon::Minus),
                    tr("Tirar tudo"),
                    (!staged.is_empty() && !busy).then_some(Msg::Run(Op::UnstageAll)),
                    false,
                    tokens
                )]
            ),
            scrollable(staged_list.padding([0, 6]))
                .style(theme::subtle_scrollbar)
                .height(Length::FillPortion(1)),
            horizontal_rule(1).style(theme::hairline_rule),
            self.view_commit_box(staged.len(), tokens),
        ];

        let merge_open = self.merge.as_ref().is_some_and(|m| {
            m.file.conflict_count() > 0
                && self
                    .selected_change
                    .as_ref()
                    .is_some_and(|sel| sel.path == m.path)
        });
        let diff: Element<'_, Msg> = match (&self.selected_change, &self.change_diff) {
            _ if merge_open => self.view_merge(tokens, mono),
            (Some(sel), Some(Ok(diff))) => {
                let group = rows
                    .iter()
                    .find(|r| r.sel == *sel)
                    .map(|r| r.group)
                    .unwrap_or(ChangeGroup::Unstaged);
                column![
                    diff_header(
                        &sel.path,
                        diff,
                        Some((self, sel, group)),
                        self.diff_layout,
                        None,
                        tokens,
                        mono
                    ),
                    horizontal_rule(1).style(theme::hairline_rule),
                    view_diff(
                        diff,
                        Some((sel, group, busy)),
                        self.comments_on(&sel.path, None, diff),
                        &self.selected_lines,
                        self.diff_layout,
                        self.syntax
                            .diff(&sel.path, syntax_theme(&tokens), diff)
                            .as_deref()
                            .map(Vec::as_slice),
                        tokens,
                        mono
                    ),
                ]
                .into()
            }
            (Some(_), Some(Err(err))) => {
                empty_state(Icon::Alert, err.to_string(), String::new(), tokens)
            }
            (None, _) if rows.is_empty() => empty_state(
                Icon::Check,
                tr("Tudo limpo").into(),
                tr("Nenhuma alteração local. Edite arquivos e elas aparecem aqui.").into(),
                tokens,
            ),
            _ => Space::new(Length::Fill, Length::Fill).into(),
        };

        row![
            container(left)
                .width(Length::Fixed(FILES_WIDTH))
                .height(Length::Fill),
            vertical_rule(1).style(theme::hairline_rule),
            container(diff).width(Length::Fill).height(Length::Fill),
        ]
        .into()
    }

    /// Editor de conflitos em tres colunas: a minha versao, o resultado e a versao deles.
    fn view_merge(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(merge) = &self.merge else {
            return Space::new(Length::Fill, Length::Fill).into();
        };
        let busy = self.busy.is_some();
        let total = merge.file.conflict_count();
        let (ours_label, theirs_label) = merge
            .file
            .conflicts()
            .next()
            .map(|c| (c.ours_label.clone(), c.theirs_label.clone()))
            .unwrap_or_default();
        let (ours, theirs) = side_words(self.in_progress);
        let ours_color = tokens.accent;
        let theirs_color = graph::lane_palette(&tokens)[1];

        let header = container(
            row![
                icons::icon(Icon::GitMerge, 14.0, tokens.warning),
                path_label(&merge.path, tokens),
                container(
                    text(trf(
                        "{chosen} de {total} conflitos resolvidos",
                        &[("chosen", &merge.chosen()), ("total", &total)]
                    ))
                    .size(11)
                    .font(tokens.font_semibold())
                )
                .padding([1, 8])
                .style(theme::count_pill(merge.complete())),
                horizontal_space(),
                small_button(
                    None,
                    tr(ours.all),
                    (!busy).then_some(Msg::ChooseAll(Choice::Ours)),
                    false,
                    tokens
                ),
                small_button(
                    None,
                    tr(theirs.all),
                    (!busy).then_some(Msg::ChooseAll(Choice::Theirs)),
                    false,
                    tokens
                ),
                button(
                    row![
                        icons::icon(Icon::Check, 12.0, tokens.on_accent),
                        text(tr("Salvar e marcar resolvido"))
                            .size(12)
                            .font(tokens.font_semibold())
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .style(primary_style)
                .on_press_maybe((!busy && merge.complete()).then_some(Msg::SaveResolution)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([7, 12])
        .width(Length::Fill)
        .style(|theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(t.bg_chrome)),
                ..Default::default()
            }
        });

        let column_title = |icon: Icon, title: String, color: Color| {
            container(
                row![
                    icons::icon(icon, 12.0, color),
                    text(title)
                        .size(11)
                        .font(tokens.font_semibold())
                        .color(color)
                        .wrapping(Wrapping::None),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::FillPortion(1))
            .padding([5, 12])
            .clip(true)
        };
        let titles = row![
            column_title(
                Icon::GitBranch,
                if ours_label.is_empty() {
                    tr(ours.title).to_string()
                } else {
                    trf(ours.named, &[("name", &ours_label)])
                },
                ours_color
            ),
            column_title(Icon::Check, tr("Resultado").into(), tokens.text_secondary),
            column_title(
                Icon::GitMerge,
                if theirs_label.is_empty() {
                    tr(theirs.title).to_string()
                } else {
                    trf(theirs.named, &[("name", &theirs_label)])
                },
                theirs_color
            ),
        ];

        let code_lines = |lines: &[String], color: Color, bg: Color| -> Element<'_, Msg> {
            let mut col = Column::new();
            if lines.is_empty() {
                col = col.push(container(muted(tr("(vazio)"), tokens).size(11)).padding([2, 10]));
            }
            let hl = self.syntax.lines(
                &merge.path,
                syntax_theme(&tokens),
                lines.iter().map(String::as_str),
            );
            for (i, l) in lines.iter().enumerate() {
                col = col.push(
                    container(code_text(
                        l,
                        hl.as_ref().and_then(|h| h.get(i)),
                        color,
                        mono,
                    ))
                    .width(Length::Fill)
                    .padding([1, 10])
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(bg)),
                        ..Default::default()
                    }),
                );
            }
            col.width(Length::Fill).into()
        };

        let mut body = Column::new().spacing(0);
        let mut index = 0usize;
        let segments = &merge.file.segments;
        for (si, seg) in segments.iter().enumerate() {
            match seg {
                Segment::Text(lines) => {
                    // So o contexto perto dos conflitos; o meio vira uma linha resumida.
                    let has_prev = si > 0;
                    let has_next = si + 1 < segments.len();
                    let keep = 3usize;
                    let mut shown: Vec<&String> = Vec::new();
                    let mut hidden = 0usize;
                    if lines.len() <= keep * 2 + 1 || (!has_prev && !has_next) {
                        shown.extend(lines.iter());
                    } else {
                        let head = if has_prev { keep } else { 0 };
                        let tail = if has_next { keep } else { 0 };
                        hidden = lines.len().saturating_sub(head + tail);
                        shown.extend(lines.iter().take(head));
                        if hidden == 0 {
                            shown.extend(lines.iter().skip(head));
                        }
                    }
                    let mut col = Column::new();
                    for l in &shown {
                        col = col.push(
                            text((*l).clone())
                                .font(mono)
                                .size(12)
                                .color(tokens.text_muted)
                                .wrapping(Wrapping::WordOrGlyph),
                        );
                    }
                    if hidden > 0 {
                        col = col.push(
                            container(
                                muted(
                                    trf("{n} linhas iguais nos dois lados", &[("n", &hidden)]),
                                    tokens,
                                )
                                .size(11),
                            )
                            .padding([3, 0]),
                        );
                        let tail = if has_next { keep } else { 0 };
                        for l in lines.iter().skip(lines.len() - tail) {
                            col = col.push(
                                text(l.clone())
                                    .font(mono)
                                    .size(12)
                                    .color(tokens.text_muted)
                                    .wrapping(Wrapping::WordOrGlyph),
                            );
                        }
                    }
                    body = body.push(container(col).padding([4, 22]).width(Length::Fill));
                }
                Segment::Conflict(c) => {
                    let choice = merge.choices.get(index).copied().flatten();
                    let i = index;
                    index += 1;
                    let typed = merge.custom.get(i).is_some_and(Option::is_some);
                    let pill = |label: String, active: bool, icon: Icon, color: Color, msg: Msg| {
                        button(
                            row![
                                icons::icon(
                                    if active { Icon::Check } else { icon },
                                    11.0,
                                    if active { tokens.on_accent } else { color }
                                ),
                                text(label)
                                    .size(11)
                                    .font(tokens.font_semibold())
                                    .color(if active { tokens.on_accent } else { color })
                                    .wrapping(Wrapping::None),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([3, 8])
                        .style(move |_: &Theme, status: button::Status| {
                            let hovered =
                                matches!(status, button::Status::Hovered | button::Status::Pressed);
                            button::Style {
                                background: Some(Background::Color(if active {
                                    color
                                } else if hovered {
                                    with_alpha(color, 0.22)
                                } else {
                                    with_alpha(color, 0.12)
                                })),
                                text_color: color,
                                border: Border {
                                    color: with_alpha(color, 0.5),
                                    width: 1.0,
                                    radius: 6.0.into(),
                                },
                                ..Default::default()
                            }
                        })
                        .on_press_maybe((!busy).then_some(msg))
                    };
                    let side_button = |label: String, this: Choice, color: Color| {
                        pill(
                            label,
                            choice == Some(this) && !typed,
                            Icon::Plus,
                            color,
                            Msg::ChooseConflict(i, this),
                        )
                    };
                    let ours_bg = tint(tokens.bg_root, ours_color, 0.12);
                    let theirs_bg = tint(tokens.bg_root, theirs_color, 0.12);
                    let ours_col = column![
                        container(side_button(tr(ours.pick).into(), Choice::Ours, ours_color))
                            .padding([6, 10]),
                        code_lines(&c.ours, tokens.text_primary, ours_bg),
                    ];
                    let theirs_col = column![
                        container(side_button(
                            tr(theirs.pick).into(),
                            Choice::Theirs,
                            theirs_color
                        ))
                        .padding([6, 10]),
                        code_lines(&c.theirs, tokens.text_primary, theirs_bg),
                    ];
                    let result_body: Element<'_, Msg> =
                        if let Some(editor) = self.merge_editors.get(&i) {
                            container(
                                text_editor(editor)
                                    .on_action(move |action| Msg::ConflictEdit(i, action))
                                    .highlight_with::<crate::code_highlight::Highlighter>(
                                        crate::code_highlight::Settings::new(
                                            super::syntax::token_for(&merge.path).unwrap_or("txt"),
                                            &tokens,
                                        ),
                                        crate::code_highlight::Highlight::editor_format,
                                    )
                                    .font(mono)
                                    .size(12)
                                    .padding([4, 10])
                                    .style(move |theme: &Theme, status| {
                                        let t = theme::tokens_from_theme(theme);
                                        let border = match status {
                                            text_editor::Status::Focused => t.accent,
                                            _ => with_alpha(t.accent, 0.45),
                                        };
                                        text_editor::Style {
                                            background: Background::Color(tint(
                                                t.bg_root, t.success, 0.08,
                                            )),
                                            border: Border {
                                                color: border,
                                                width: 1.0,
                                                radius: 4.0.into(),
                                            },
                                            icon: t.text_muted,
                                            placeholder: t.text_muted,
                                            value: t.text_primary,
                                            selection: with_alpha(t.accent, 0.34),
                                        }
                                    }),
                            )
                            .padding(Padding {
                                top: 0.0,
                                right: 6.0,
                                bottom: 0.0,
                                left: 6.0,
                            })
                            .into()
                        } else {
                            match choice {
                                Some(ch) => {
                                    let bg = match ch {
                                        Choice::Ours => ours_bg,
                                        Choice::Theirs => theirs_bg,
                                        _ => tint(tokens.bg_root, tokens.success, 0.10),
                                    };
                                    code_lines(&c.lines_for(ch), tokens.text_primary, bg)
                                }
                                None => container(
                                    muted(
                                        tr("Escolha um lado, junte os dois ou edite o resultado"),
                                        tokens,
                                    )
                                    .size(12)
                                    .align_x(alignment::Horizontal::Center),
                                )
                                .padding([10, 10])
                                .width(Length::Fill)
                                .center_x(Length::Fill)
                                .into(),
                            }
                        };
                    // "As duas" e sempre a minha e depois a deles.
                    let (both_order, swapped_order) = if ours.mine {
                        (Choice::OursThenTheirs, Choice::TheirsThenOurs)
                    } else {
                        (Choice::TheirsThenOurs, Choice::OursThenTheirs)
                    };
                    let both = row![
                        side_button(tr("As duas").into(), both_order, tokens.success),
                        side_button(tr("Deles e minha").into(), swapped_order, tokens.success),
                        pill(
                            tr("Editar").into(),
                            typed,
                            Icon::Edit,
                            tokens.accent,
                            Msg::EditConflict(i),
                        ),
                    ]
                    .spacing(6)
                    .wrap();
                    let result_col = column![container(both).padding([6, 10]), result_body];
                    let card = container(
                        row![
                            container(ours_col).width(Length::FillPortion(1)),
                            vertical_rule(1).style(theme::hairline_rule),
                            container(result_col).width(Length::FillPortion(1)),
                            vertical_rule(1).style(theme::hairline_rule),
                            container(theirs_col).width(Length::FillPortion(1)),
                        ]
                        .height(Length::Shrink),
                    )
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 6.0,
                        left: 0.0,
                    })
                    .style(move |theme: &Theme| {
                        let t = theme::tokens_from_theme(theme);
                        let edge = if choice.is_some() || typed {
                            with_alpha(t.success, 0.5)
                        } else {
                            with_alpha(t.warning, 0.55)
                        };
                        container::Style {
                            background: Some(Background::Color(t.raised)),
                            border: Border {
                                color: edge,
                                width: 1.0,
                                radius: theme::radius::CONTROL.into(),
                            },
                            ..Default::default()
                        }
                    });
                    body = body.push(container(card).padding([6, 12]));
                }
            }
        }

        column![
            header,
            horizontal_rule(1).style(theme::hairline_rule),
            container(titles).style(|theme: &Theme| {
                let t = theme::tokens_from_theme(theme);
                container::Style {
                    background: Some(Background::Color(t.bg_chrome)),
                    ..Default::default()
                }
            }),
            horizontal_rule(1).style(theme::hairline_rule),
            scrollable(body.padding(Padding {
                top: 6.0,
                right: 0.0,
                bottom: 16.0,
                left: 0.0
            }))
            .style(theme::subtle_scrollbar)
            .height(Length::Fill),
        ]
        .into()
    }

    fn view_commit_box(&self, staged: usize, tokens: ThemeTokens) -> Element<'_, Msg> {
        let count = self.summary.chars().count();
        let summary = text_input(tr("Resumo do commit"), &self.summary)
            .id(summary_input_id())
            .on_input(Msg::Summary)
            .on_submit(Msg::Commit)
            .padding(Padding {
                top: 7.0,
                right: 44.0,
                bottom: 7.0,
                left: 10.0,
            })
            .size(13)
            .font(tokens.font_medium())
            .style(theme::command_input_style);
        let counter = tooltip(
            text(count.to_string())
                .size(11)
                .font(tokens.font_medium())
                .color(summary_count_color(count, tokens)),
            container(
                text(tr("Até 50 caracteres no resumo lê melhor; acima de 72 ele é cortado em vários lugares"))
                    .size(11),
            )
            .max_width(260)
            .padding([4, 8])
            .style(theme::tooltip_box),
            tooltip::Position::Top,
        );
        let summary = stack![
            summary,
            container(counter)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(alignment::Horizontal::Right)
                .center_y(Length::Fill)
                .padding(Padding {
                    right: 10.0,
                    ..Padding::ZERO
                }),
        ];
        let description = text_editor(&self.description)
            .placeholder(tr("Descrição (opcional)"))
            .on_action(Msg::Description)
            .height(Length::Fixed(76.0))
            .padding([6, 10])
            .size(13)
            .font(tokens.font_regular())
            .style(|theme: &Theme, status| {
                let t = theme::tokens_from_theme(theme);
                let border = match status {
                    text_editor::Status::Focused => t.border_active,
                    text_editor::Status::Hovered => t.border_strong,
                    _ => t.border_subtle,
                };
                text_editor::Style {
                    background: Background::Color(t.bg_input),
                    border: Border {
                        color: border,
                        width: 1.0,
                        radius: t.radius_sm().into(),
                    },
                    icon: t.text_muted,
                    placeholder: t.text_muted,
                    value: t.text_primary,
                    selection: with_alpha(t.accent, 0.34),
                }
            });
        let amend = checkbox(tr("Corrigir o último commit"), self.amend)
            .on_toggle(|_| Msg::ToggleAmend)
            .size(14)
            .text_size(12)
            .font(tokens.font_regular());
        let label_text = if self.amend {
            tr("Corrigir commit").to_string()
        } else if staged > 0 {
            trf("Commit de {n} arquivo(s)", &[("n", &staged)])
        } else {
            "Commit".to_string()
        };
        let enabled = self.can_commit();
        let commit = button(
            container(text(label_text).size(13).font(tokens.font_semibold()))
                .center_x(Length::Fill),
        )
        .width(Length::Fill)
        .padding([8, 12])
        .style(primary_style)
        .on_press_maybe(enabled.then_some(Msg::Commit));
        let mut col = column![summary, description, amend, commit].spacing(8);
        if let Some(reason) = self.commit_blocked_reason().filter(|_| !enabled) {
            col = col.push(
                muted(reason, tokens)
                    .size(11)
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Center),
            );
        }
        container(col).padding(10).into()
    }

    // -----------------------------------------------------------------------------------
    // Janelas
    // -----------------------------------------------------------------------------------

    fn view_dialog<'a>(
        &'a self,
        dialog: &'a Dialog,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let title = |t: String| {
            text(t)
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary)
        };
        let input = |placeholder: &'static str, value: &'a str| {
            text_input(tr(placeholder), value)
                .id(dialog_input_id())
                .on_input(Msg::DialogText)
                .on_submit(Msg::DialogSubmit)
                .padding([8, 10])
                .size(13)
                .font(tokens.font_regular())
                .style(theme::command_input_style)
        };
        let actions = |primary: String, danger: bool, enabled: bool| {
            row![
                horizontal_space(),
                button(text(tr("Cancelar")).size(13).font(tokens.font_medium()))
                    .padding([7, 14])
                    .style(theme::secondary_button)
                    .on_press(Msg::CloseDialog),
                button(text(primary).size(13).font(tokens.font_semibold()))
                    .padding([7, 14])
                    .style(if danger {
                        theme::danger_button
                    } else {
                        theme::primary_button
                    })
                    .on_press_maybe(enabled.then_some(Msg::DialogSubmit)),
            ]
            .spacing(8)
        };
        let head = self.refs.head_ref();
        let content: Column<'a, Msg> = match dialog {
            Dialog::NewBranch { name, at, checkout } => column![
                title(tr("Nova branch").into()),
                muted(
                    match at {
                        Some(oid) => trf(
                            "A partir do commit {oid}",
                            &[("oid", &git_history::short_oid(oid))]
                        ),
                        None => tr("A partir do commit atual").into(),
                    },
                    tokens
                ),
                input("nome-da-branch", name),
                checkbox(tr("Fazer checkout dela"), *checkout)
                    .on_toggle(|_| Msg::DialogToggle)
                    .size(14)
                    .text_size(12),
                actions(tr("Criar").into(), false, !name.trim().is_empty()),
            ],
            Dialog::NewTag { name, at } => column![
                title(tr("Nova tag").into()),
                muted(
                    trf("No commit {oid}", &[("oid", &git_history::short_oid(at))]),
                    tokens
                ),
                input("v1.0.0", name),
                actions(tr("Criar").into(), false, !name.trim().is_empty()),
            ],
            Dialog::Stash { message } => column![
                title(tr("Guardar alterações no stash").into()),
                muted(
                    tr("Arquivos novos vão junto. A pasta fica limpa até você aplicar o stash."),
                    tokens
                ),
                input("Mensagem (opcional)", message),
                actions(tr("Guardar").into(), false, true),
            ],
            Dialog::Pull { rebase } => {
                let from = head.and_then(|h| h.upstream.clone()).unwrap_or_default();
                column![
                    title(trf("Puxar de {name}", &[("name", &from)])),
                    muted(
                        tr("Traz os commits novos do remoto para a branch atual."),
                        tokens
                    ),
                    checkbox(tr("Rebase em vez de merge"), *rebase)
                        .on_toggle(|_| Msg::DialogToggle)
                        .size(14)
                        .text_size(12),
                    actions(tr("Puxar").into(), false, true),
                ]
            }
            Dialog::Push { force } => {
                let target = match head {
                    Some(h) if h.upstream.is_some() && !h.gone => {
                        h.upstream.clone().unwrap_or_default()
                    }
                    Some(h) => format!(
                        "{}/{}",
                        self.refs.default_remote().unwrap_or("origin"),
                        h.name
                    ),
                    None => String::new(),
                };
                let branch = head.map(|h| h.name.clone()).unwrap_or_default();
                column![
                    title(trf(
                        "Enviar {branch} para {target}",
                        &[("branch", &branch), ("target", &target)]
                    )),
                    muted(
                        if head.is_some_and(|h| h.upstream.is_none() || h.gone) {
                            tr("A branch ainda não existe no remoto; ela passa a ser acompanhada.")
                        } else {
                            tr("Envia os commits locais que o remoto ainda não tem.")
                        },
                        tokens
                    ),
                    checkbox(tr("Forçar (com lease)"), *force)
                        .on_toggle(|_| Msg::DialogToggle)
                        .size(14)
                        .text_size(12),
                    actions(
                        if *force {
                            tr("Forçar envio").into()
                        } else {
                            tr("Enviar").into()
                        },
                        *force,
                        true
                    ),
                ]
            }
            Dialog::Confirm(Confirm {
                title: t,
                body,
                action,
                danger,
                ..
            }) => column![
                title(t.clone()),
                muted(body.clone(), tokens).size(13),
                actions(action.clone(), *danger, true),
            ],
            Dialog::Drop { source, target } => {
                let head = self.refs.head_branch.as_deref();
                let busy = self.busy.is_some();
                let choice = |name: String, hint: String, op: Op| {
                    button(
                        column![
                            text(name)
                                .size(13)
                                .font(tokens.font_semibold())
                                .color(tokens.text_primary),
                            muted(hint, tokens),
                        ]
                        .spacing(2),
                    )
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::secondary_button)
                    .on_press_maybe((!busy).then_some(Msg::Run(op)))
                };
                let checkout_note = if head == Some(target.as_str()) {
                    None
                } else {
                    Some(trf(
                        "Antes, o Orbit faz checkout de {target}.",
                        &[("target", target)],
                    ))
                };
                let mut col = column![
                    title(trf(
                        "Soltar {source} em {target}",
                        &[("source", source), ("target", target)]
                    )),
                    choice(
                        trf(
                            "Mesclar {source} em {target}",
                            &[("source", source), ("target", target)]
                        ),
                        tr("Cria um commit de merge, ou só avança a branch se der.").into(),
                        Op::MergeInto {
                            source: source.clone(),
                            target: target.clone(),
                        },
                    ),
                    choice(
                        trf(
                            "Rebase de {target} sobre {source}",
                            &[("source", source), ("target", target)]
                        ),
                        tr("Reescreve os commits de cima. Evite em branches que outras pessoas já usam.").into(),
                        Op::RebaseOnto {
                            branch: target.clone(),
                            onto: source.clone(),
                        },
                    ),
                ];
                if let Some(note) = checkout_note {
                    col = col.push(muted(note, tokens));
                }
                col.push(row![
                    horizontal_space(),
                    button(text(tr("Cancelar")).size(13).font(tokens.font_medium()))
                        .padding([7, 14])
                        .style(theme::secondary_button)
                        .on_press(Msg::CloseDialog),
                ])
            }
            Dialog::Reset(oid) => {
                let branch = self.refs.head_branch.clone().unwrap_or_default();
                let choice = |mode: ResetMode, name: &'static str, hint: &'static str| {
                    button(
                        column![
                            text(tr(name)).size(13).font(tokens.font_semibold()).color(
                                if mode == ResetMode::Hard {
                                    tokens.danger
                                } else {
                                    tokens.text_primary
                                }
                            ),
                            muted(tr(hint), tokens),
                        ]
                        .spacing(2),
                    )
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::secondary_button)
                    .on_press(Msg::Run(Op::Reset {
                        oid: oid.clone(),
                        mode,
                    }))
                };
                column![
                    title(trf(
                        "Mover {branch} para {oid}",
                        &[("branch", &branch), ("oid", &git_history::short_oid(oid))]
                    )),
                    choice(ResetMode::Soft, "Suave", "Mantém as mudanças preparadas."),
                    choice(
                        ResetMode::Mixed,
                        "Misto",
                        "Mantém as mudanças nos arquivos, sem preparar."
                    ),
                    choice(
                        ResetMode::Hard,
                        "Total",
                        "Descarta todas as mudanças locais."
                    ),
                    row![
                        horizontal_space(),
                        button(text(tr("Cancelar")).size(13).font(tokens.font_medium()))
                            .padding([7, 14])
                            .style(theme::secondary_button)
                            .on_press(Msg::CloseDialog),
                    ],
                ]
            }
            Dialog::Rebase { base, steps } => {
                let branch = self.refs.head_branch.clone().unwrap_or_default();
                let mut list = Column::new().spacing(4);
                let last = steps.len().saturating_sub(1);
                for (i, step) in steps.iter().enumerate() {
                    let dropped = step.action == RebaseAction::Drop;
                    let melds = step.action.melds();
                    let arrow = |icon: Icon, enabled: bool, up: bool| {
                        button(icons::icon(
                            icon,
                            12.0,
                            if enabled {
                                tokens.text_secondary
                            } else {
                                with_alpha(tokens.text_muted, 0.4)
                            },
                        ))
                        .padding([3, 4])
                        .style(theme::icon_ghost_button)
                        .on_press_maybe(enabled.then_some(Msg::RebaseMove(i, up)))
                    };
                    let action_color = match step.action {
                        RebaseAction::Pick => tokens.text_secondary,
                        RebaseAction::Reword => tokens.accent,
                        RebaseAction::Squash | RebaseAction::Fixup => tokens.warning,
                        RebaseAction::Drop => tokens.danger,
                    };
                    let picker = iced::widget::pick_list(
                        &RebaseAction::ALL[..],
                        Some(step.action),
                        move |a| Msg::RebaseSetAction(i, a),
                    )
                    .text_size(12)
                    .padding([3, 8])
                    .width(Length::Fixed(196.0))
                    .style(theme::settings_pick_list)
                    .menu_style(theme::settings_pick_menu);
                    let grip = tooltip(
                        mouse_area(
                            container(icons::icon(Icon::Rows, 13.0, tokens.text_muted))
                                .padding([6, 3]),
                        )
                        .interaction(iced::mouse::Interaction::Grab)
                        .on_press(Msg::RebaseDragStart(i)),
                        container(text(tr("Arraste para mudar a ordem")).size(11))
                            .padding([4, 8])
                            .style(theme::tooltip_box),
                        tooltip::Position::Left,
                    );
                    let mut row_el = row![
                        grip,
                        column![
                            arrow(Icon::ChevronUp, i > 0, true),
                            arrow(Icon::ChevronDown, i < last, false)
                        ]
                        .spacing(0),
                        container(Space::new(Length::Fixed(3.0), Length::Fixed(26.0))).style(
                            move |_: &Theme| container::Style {
                                background: Some(Background::Color(action_color)),
                                border: Border {
                                    radius: 2.0.into(),
                                    ..Border::default()
                                },
                                ..Default::default()
                            }
                        ),
                        text(git_history::short_oid(&step.oid).to_string())
                            .font(mono)
                            .size(12)
                            .color(tokens.text_muted),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    if melds {
                        row_el = row_el.push(icons::icon(Icon::GitMerge, 12.0, tokens.warning));
                    }
                    row_el = row_el
                        .push(
                            container(
                                text(step.subject.clone())
                                    .size(13)
                                    .font(tokens.font_regular())
                                    .color(if dropped {
                                        with_alpha(tokens.text_muted, 0.6)
                                    } else {
                                        tokens.text_primary
                                    })
                                    .wrapping(Wrapping::None),
                            )
                            .width(Length::Fill)
                            .clip(true),
                        )
                        .push(picker);
                    let mut item = Column::new().spacing(4).push(row_el);
                    if step.action == RebaseAction::Reword {
                        item = item.push(
                            container(
                                text_input(tr("Nova mensagem"), &step.message)
                                    .id(text_input::Id::new(format!("orbit-git-rebase-{i}")))
                                    .on_input(move |v| Msg::RebaseMessage(i, v))
                                    .padding([5, 8])
                                    .size(12)
                                    .font(tokens.font_regular())
                                    .style(theme::command_input_style),
                            )
                            .padding(Padding {
                                left: 50.0,
                                ..Padding::ZERO
                            }),
                        );
                    }
                    let moving = self.rebase_drag == Some(i);
                    let card = container(item).padding([4, 6]).width(Length::Fill).style(
                        move |theme: &Theme| {
                            let t = theme::tokens_from_theme(theme);
                            container::Style {
                                background: Some(Background::Color(if moving {
                                    with_alpha(t.accent, 0.14)
                                } else if dropped {
                                    with_alpha(t.danger, 0.06)
                                } else {
                                    t.bg_surface
                                })),
                                border: Border {
                                    color: if moving { t.accent } else { t.line },
                                    width: 1.0,
                                    radius: theme::radius::CONTROL.into(),
                                },
                                ..Default::default()
                            }
                        },
                    );
                    list = list.push(
                        mouse_area(card)
                            .on_enter(Msg::RebaseDragOver(i))
                            .on_release(Msg::DragEnd),
                    );
                }
                let problem = git_rebase::validate_steps(steps);
                let mut col = column![
                    title(trf(
                        "Rebase interativo de {branch} desde {oid}",
                        &[("branch", &branch), ("oid", &git_history::short_oid(base))]
                    )),
                    muted(
                        tr("O primeiro da lista é aplicado primeiro. Arraste pela alça ou use as setas para mudar a ordem. Os commits são reescritos; se a branch já foi enviada, o próximo envio precisa ser forçado."),
                        tokens
                    ),
                    scrollable(list)
                        .style(theme::subtle_scrollbar)
                        .height(Length::Shrink),
                ];
                if let Some(problem) = problem {
                    col = col.push(
                        row![
                            icons::icon(Icon::Alert, 13.0, tokens.warning),
                            text(orbit_core::i18n::tr(problem))
                                .size(12)
                                .font(tokens.font_regular())
                                .color(tokens.warning),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    );
                }
                col.push(actions(
                    tr("Iniciar rebase").into(),
                    false,
                    problem.is_none() && self.busy.is_none(),
                ))
            }
            Dialog::Secrets(secrets) => {
                let mut list = Column::new().spacing(2);
                for s in secrets.iter().take(5) {
                    list = list.push(
                        text(format!("{}:{}", s.path, s.line))
                            .font(mono)
                            .size(12)
                            .color(tokens.text_secondary),
                    );
                }
                if secrets.len() > 5 {
                    list = list.push(muted(
                        trf("e mais {rest}", &[("rest", &(secrets.len() - 5))]),
                        tokens,
                    ));
                }
                column![
                    title(tr("Possível segredo nas linhas preparadas").into()),
                    muted(
                        tr("Parece haver um token ou senha no que vai para o commit. Revise antes de seguir."),
                        tokens
                    ),
                    list,
                    actions(tr("Commitar mesmo assim").into(), true, true),
                ]
            }
        };
        let width = if matches!(dialog, Dialog::Rebase { .. }) {
            720.0
        } else {
            440.0
        };
        container(content.spacing(12))
            .width(Length::Fixed(width))
            .max_height(640)
            .padding(20)
            .style(theme::palette_card)
            .into()
    }
}

/// Pastas que contem `path`, da mais de fora para a mais de dentro (`a`, `a/b`).
pub(super) fn parent_dirs(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut acc = String::new();
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in parts {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        out.push(acc.clone());
    }
    out
}

/// Linha da arvore de arquivos: pasta ou arquivo, com a profundidade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TreeNode<'a> {
    pub path: String,
    pub name: &'a str,
    pub depth: usize,
    pub is_dir: bool,
}

/// Arvore visivel a partir dos caminhos (em ordem): pastas antes dos arquivos em cada nivel
/// e so o conteudo das pastas abertas.
pub(super) fn tree_nodes<'a>(
    paths: &'a [String],
    open: &std::collections::HashSet<String>,
) -> Vec<TreeNode<'a>> {
    #[derive(Default)]
    struct Dir<'a> {
        dirs: BTreeMap<&'a str, Dir<'a>>,
        files: Vec<(&'a str, &'a str)>,
    }
    let mut root = Dir::default();
    for path in paths {
        let mut node = &mut root;
        let mut parts: Vec<&str> = path.split('/').collect();
        let name = parts.pop().unwrap_or(path);
        for part in parts {
            node = node.dirs.entry(part).or_default();
        }
        node.files.push((path.as_str(), name));
    }
    fn walk<'a>(
        dir: &Dir<'a>,
        prefix: &str,
        depth: usize,
        open: &std::collections::HashSet<String>,
        out: &mut Vec<TreeNode<'a>>,
    ) {
        for (name, sub) in &dir.dirs {
            let path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            let is_open = open.contains(&path);
            out.push(TreeNode {
                path: path.clone(),
                name,
                depth,
                is_dir: true,
            });
            if is_open {
                walk(sub, &path, depth + 1, open, out);
            }
        }
        for (path, name) in &dir.files {
            out.push(TreeNode {
                path: path.to_string(),
                name,
                depth,
                is_dir: false,
            });
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, open, &mut out);
    out
}

/// Cor do contador do resumo: normal ate 50 caracteres, aviso ate 72, perigo depois.
fn summary_count_color(count: usize, tokens: ThemeTokens) -> Color {
    match count {
        0..=50 => tokens.text_muted,
        51..=72 => tokens.warning,
        _ => tokens.danger,
    }
}

/// Botao principal da area (commit, salvar resolucao): ligado na cor de destaque; desligado
/// fica cinza de verdade, com borda, para nao parecer um botao que so esta mais claro.
fn primary_style(theme: &Theme, status: button::Status) -> button::Style {
    let t = theme::tokens_from_theme(theme);
    if status == button::Status::Disabled {
        return button::Style {
            background: Some(Background::Color(with_alpha(t.text_muted, 0.08))),
            text_color: with_alpha(t.text_muted, 0.8),
            border: Border {
                color: t.line,
                width: 1.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        };
    }
    theme::primary_button(theme, status)
}

// ---------------------------------------------------------------------------------------
// Diff
// ---------------------------------------------------------------------------------------

type LocalCtx<'a> = (&'a ChangeSel, ChangeGroup, bool);

fn diff_header<'a>(
    path: &str,
    diff: &FileDiff,
    local: Option<(&'a GitView, &'a ChangeSel, ChangeGroup)>,
    layout: DiffLayout,
    rev: Option<&str>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let mut r = row![
        icons::icon(Icon::FileCode, 14.0, tokens.text_muted),
        path_label(path, tokens),
        text(format!("+{}", diff.added()))
            .font(mono)
            .size(12)
            .color(tokens.success),
        text(format!("-{}", diff.removed()))
            .font(mono)
            .size(12)
            .color(tokens.danger),
        horizontal_space(),
        file_buttons(path, rev, tokens),
        layout_toggle(layout, tokens),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some((view, sel, group)) = local {
        let busy = view.busy.is_some();
        let on = |msg: Msg| (!busy).then_some(msg);
        match group {
            ChangeGroup::Conflict => {
                let mine_is_ours = side_words(view.in_progress).0.mine;
                r = r
                    .push(small_button(
                        None,
                        tr("Usar a minha versão"),
                        on(Msg::Run(Op::Resolve {
                            path: sel.path.clone(),
                            ours: mine_is_ours,
                        })),
                        false,
                        tokens,
                    ))
                    .push(small_button(
                        None,
                        tr("Usar a versão deles"),
                        on(Msg::Run(Op::Resolve {
                            path: sel.path.clone(),
                            ours: !mine_is_ours,
                        })),
                        false,
                        tokens,
                    ))
                    .push(small_button(
                        Some(Icon::Check),
                        tr("Marcar como resolvido"),
                        on(Msg::Run(Op::Stage(vec![sel.path.clone()]))),
                        false,
                        tokens,
                    ));
            }
            ChangeGroup::Unstaged => {
                let (tracked, untracked) = if sel.side == DiffSide::Untracked {
                    (vec![], vec![sel.path.clone()])
                } else {
                    (vec![sel.path.clone()], vec![])
                };
                r = r
                    .push(small_button(
                        Some(Icon::Trash),
                        tr("Descartar arquivo"),
                        on(Msg::Run(Op::Discard { tracked, untracked })),
                        true,
                        tokens,
                    ))
                    .push(small_button(
                        Some(Icon::Plus),
                        tr("Preparar arquivo"),
                        on(Msg::Run(Op::Stage(vec![sel.path.clone()]))),
                        false,
                        tokens,
                    ));
            }
            ChangeGroup::Staged => {
                let mut paths = vec![sel.path.clone()];
                if let Some(orig) = &sel.orig_path {
                    paths.push(orig.clone());
                }
                r = r.push(small_button(
                    Some(Icon::Minus),
                    tr("Tirar arquivo do preparo"),
                    on(Msg::Run(Op::Unstage(paths))),
                    false,
                    tokens,
                ));
            }
        }
    }
    container(r)
        .padding([7, 12])
        .width(Length::Fill)
        .style(|theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(t.bg_chrome)),
                ..Default::default()
            }
        })
        .into()
}

/// Escolha entre diff unificado e lado a lado.
fn layout_toggle<'a>(current: DiffLayout, tokens: ThemeTokens) -> Element<'a, Msg> {
    let option = |layout: DiffLayout, icon: Icon, tip: &'a str| {
        let active = current == layout;
        tooltip(
            button(icons::icon(
                icon,
                13.0,
                if active {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                },
            ))
            .padding([3, 6])
            .style(side_row_style(active))
            .on_press(Msg::SetDiffLayout(layout)),
            container(text(tip).size(11))
                .padding([4, 8])
                .style(theme::tooltip_box),
            tooltip::Position::Bottom,
        )
    };
    container(
        row![
            option(DiffLayout::Unified, Icon::Rows, tr("Diff unificado")),
            option(DiffLayout::Split, Icon::Columns, tr("Diff lado a lado")),
        ]
        .spacing(2),
    )
    .padding(2)
    .style(|theme: &Theme| {
        let t = theme::tokens_from_theme(theme);
        container::Style {
            border: Border {
                color: t.line,
                width: 1.0,
                radius: theme::radius::CONTROL.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

/// Diff com numeros de linha, numa area com rolagem. Com `local`, cada trecho ganha botoes
/// para preparar, tirar ou descartar, e clicar numa linha alterada escolhe so ela. Clicar no
/// numero de uma linha comenta nela.
#[allow(clippy::too_many_arguments)]
fn view_diff<'a>(
    diff: &'a FileDiff,
    local: Option<LocalCtx<'a>>,
    comments: OnDiff<'a>,
    selected: &std::collections::BTreeSet<(usize, usize)>,
    layout: DiffLayout,
    hl: Option<&[LineSpans]>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    if diff.binary {
        return empty_state(
            Icon::File,
            tr("Arquivo binário").into(),
            tr("Não há texto para comparar.").into(),
            tokens,
        );
    }
    if diff.is_empty() {
        return empty_state(
            Icon::File,
            tr("Sem diferenças de texto").into(),
            tr("Só o modo ou o nome do arquivo mudou.").into(),
            tokens,
        );
    }
    let mut col = Column::new().push(diff_body(
        diff,
        local,
        &comments,
        selected,
        layout,
        MAX_DIFF_ROWS,
        hl,
        tokens,
        mono,
    ));
    let rendered = diff
        .lines
        .iter()
        .filter(|l| l.kind != DiffLineKind::Meta)
        .count();
    if diff.truncated || rendered > MAX_DIFF_ROWS {
        col = col.push(
            container(muted(
                tr("Diff grande: só o início aparece aqui. Use git diff no terminal para ver tudo."),
                tokens,
            ))
            .padding([8, 12]),
        );
    }
    let hunk_actions = local.filter(|(sel, group, _)| {
        sel.side != DiffSide::Untracked && *group != ChangeGroup::Conflict
    });
    let mut tips = Column::new().spacing(2);
    if hunk_actions.is_some() {
        tips = tips.push(muted(
            tr("Dica: clique nas linhas + e - para escolher só algumas."),
            tokens,
        ));
    }
    tips = tips.push(muted(
        tr("Clique no número de uma linha para comentar e mandar ao agente."),
        tokens,
    ));
    col = col.push(container(tips).padding([10, 12]));
    scrollable(col)
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
}

/// Linha do diff ja numerada: o trecho em que esta e a posicao no corpo dele.
#[derive(Clone, Copy)]
enum DiffItem<'a> {
    Hunk(usize, &'a DiffLine),
    /// Trecho, posicao no corpo do trecho, posicao em `diff.lines` e a linha.
    Line(Option<usize>, usize, usize, &'a DiffLine),
}

/// Linhas do diff sem os cabecalhos de arquivo, ate `max`.
fn diff_items(diff: &FileDiff, max: usize) -> Vec<DiffItem<'_>> {
    let mut items = Vec::new();
    let mut hunk: Option<usize> = None;
    let mut body_index = 0usize;
    for (pos, line) in diff.lines.iter().enumerate() {
        if line.kind == DiffLineKind::Meta {
            continue;
        }
        if items.len() >= max {
            break;
        }
        if line.kind == DiffLineKind::Hunk {
            let h = hunk.map_or(0, |h| h + 1);
            hunk = Some(h);
            body_index = 0;
            items.push(DiffItem::Hunk(h, line));
        } else {
            items.push(DiffItem::Line(hunk, body_index, pos, line));
            body_index += 1;
        }
    }
    items
}

/// Uma linha do diff lado a lado: a versao antiga a esquerda e a nova a direita.
#[derive(Clone, Copy)]
pub(super) struct SplitRow<'a> {
    pub left: Option<(usize, &'a DiffLine)>,
    pub right: Option<(usize, &'a DiffLine)>,
}

/// Junta as linhas de um trecho em pares: contexto dos dois lados, removidas a esquerda e
/// adicionadas a direita, alinhadas na ordem em que aparecem.
pub(super) fn split_rows<'a>(lines: &[(usize, &'a DiffLine)]) -> Vec<SplitRow<'a>> {
    let mut rows = Vec::new();
    let mut removed: Vec<(usize, &'a DiffLine)> = Vec::new();
    let mut added: Vec<(usize, &'a DiffLine)> = Vec::new();
    let flush = |rows: &mut Vec<SplitRow<'a>>, removed: &mut Vec<_>, added: &mut Vec<_>| {
        let n = removed.len().max(added.len());
        for i in 0..n {
            rows.push(SplitRow {
                left: removed.get(i).copied(),
                right: added.get(i).copied(),
            });
        }
        removed.clear();
        added.clear();
    };
    for &(index, line) in lines {
        match line.kind {
            DiffLineKind::Removed => {
                if !added.is_empty() {
                    flush(&mut rows, &mut removed, &mut added);
                }
                removed.push((index, line));
            }
            DiffLineKind::Added => added.push((index, line)),
            _ => {
                flush(&mut rows, &mut removed, &mut added);
                rows.push(SplitRow {
                    left: Some((index, line)),
                    right: Some((index, line)),
                });
            }
        }
    }
    flush(&mut rows, &mut removed, &mut added);
    rows
}

/// Corpo do diff, sem rolagem propria, ate `max` linhas.
#[allow(clippy::too_many_arguments)]
fn diff_body<'a>(
    diff: &'a FileDiff,
    local: Option<LocalCtx<'a>>,
    comments: &OnDiff<'a>,
    selected: &std::collections::BTreeSet<(usize, usize)>,
    layout: DiffLayout,
    max: usize,
    hl: Option<&[LineSpans]>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    if diff.binary {
        return container(muted(tr("Arquivo binário"), tokens))
            .padding([8, 12])
            .into();
    }
    if diff.is_empty() {
        return container(muted(tr("Só o modo ou o nome do arquivo mudou."), tokens))
            .padding([8, 12])
            .into();
    }
    let hunk_actions = local.filter(|(sel, group, _)| {
        sel.side != DiffSide::Untracked && *group != ChangeGroup::Conflict
    });
    let items = diff_items(diff, max);
    let mut col = Column::new();
    let mut pending: Vec<(usize, &'a DiffLine)> = Vec::new();
    // Posicao em `diff.lines` de cada linha pendente, para achar as cores dela.
    let mut pending_pos: Vec<usize> = Vec::new();
    let spans_at = |pos: usize| hl.and_then(|h| h.get(pos));
    let mut pending_hunk: Option<usize> = None;
    let flush_split = |col: Column<'a, Msg>,
                       pending: &mut Vec<(usize, &'a DiffLine)>,
                       pending_pos: &mut Vec<usize>,
                       hunk: Option<usize>|
     -> Column<'a, Msg> {
        let mut col = col;
        let first = pending.first().map_or(0, |(i, _)| *i);
        let pos_of = |index: usize| pending_pos.get(index.wrapping_sub(first)).copied();
        for r in split_rows(pending) {
            let side = |cell: Option<(usize, &'a DiffLine)>,
                        left: bool,
                        paint: CellPaint|
             -> Element<'a, Msg> {
                match cell {
                    Some((index, line)) => line_cell(
                        line,
                        hunk,
                        index,
                        DiffNumbers::Side(if left { line.old_no } else { line.new_no }),
                        comments,
                        hunk_actions.is_some(),
                        selected,
                        paint,
                        pos_of(index).and_then(spans_at),
                        tokens,
                        mono,
                    ),
                    None => container(Space::new(Length::Fill, Length::Fixed(18.0)))
                        .width(Length::Fill)
                        .height(if paint == CellPaint::Ghost {
                            Length::Shrink
                        } else {
                            Length::Fill
                        })
                        .style(move |theme: &Theme| {
                            let t = theme::tokens_from_theme(theme);
                            container::Style {
                                background: (paint != CellPaint::Ghost)
                                    .then(|| Background::Color(with_alpha(t.text_muted, 0.05))),
                                ..Default::default()
                            }
                        })
                        .into(),
                }
            };
            let pair = |paint: CellPaint| {
                let height = if paint == CellPaint::Ghost {
                    Length::Shrink
                } else {
                    Length::Fill
                };
                row![
                    container(side(r.left, true, paint))
                        .width(Length::FillPortion(1))
                        .height(height),
                    vertical_rule(1).style(theme::hairline_rule),
                    container(side(r.right, false, paint))
                        .width(Length::FillPortion(1))
                        .height(height),
                ]
                .height(height)
            };
            // A primeira camada, invisivel, mede a linha mais alta dos dois lados; a de cima
            // ocupa essa altura inteira, entao as duas colunas ficam sempre alinhadas.
            col = col.push(stack![pair(CellPaint::Ghost), pair(CellPaint::Fill)]);
            let at = |cell: Option<(usize, &DiffLine)>| cell.and_then(|(i, _)| pos_of(i));
            let (left, right) = (at(r.left), at(r.right));
            for pos in left.into_iter().chain(right.filter(|_| right != left)) {
                col = col.push_maybe(comments.below(pos, tokens).map(|e| e.map(Msg::Comment)));
            }
        }
        pending.clear();
        pending_pos.clear();
        col
    };
    for item in items {
        match item {
            DiffItem::Hunk(h, line) => {
                if layout == DiffLayout::Split {
                    col = flush_split(col, &mut pending, &mut pending_pos, pending_hunk);
                    pending_hunk = Some(h);
                }
                col = col.push(hunk_header(line, h, hunk_actions, selected, tokens, mono));
            }
            DiffItem::Line(hunk, index, pos, line) => {
                if layout == DiffLayout::Split {
                    pending_hunk = hunk;
                    pending.push((index, line));
                    pending_pos.push(pos);
                } else {
                    col = col
                        .push(line_cell(
                            line,
                            hunk,
                            index,
                            DiffNumbers::Both(line.old_no, line.new_no),
                            comments,
                            hunk_actions.is_some(),
                            selected,
                            CellPaint::Normal,
                            spans_at(pos),
                            tokens,
                            mono,
                        ))
                        .push_maybe(comments.below(pos, tokens).map(|e| e.map(Msg::Comment)));
                }
            }
        }
    }
    if layout == DiffLayout::Split {
        col = flush_split(col, &mut pending, &mut pending_pos, pending_hunk);
    }
    col.into()
}

/// Cabecalho `@@` do trecho, com os botoes de preparo nas alteracoes locais.
fn hunk_header<'a>(
    line: &'a DiffLine,
    h: usize,
    hunk_actions: Option<LocalCtx<'a>>,
    selected: &std::collections::BTreeSet<(usize, usize)>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let mut r = row![text(line.text.clone())
        .font(mono)
        .size(12)
        .color(tokens.accent)
        .wrapping(Wrapping::None)
        .width(Length::Fill)]
    .spacing(6)
    .align_y(Alignment::Center);
    if let Some((sel, group, busy)) = hunk_actions {
        let picked = selected.iter().filter(|(sh, _)| *sh == h).count();
        let lines = (picked > 0).then(|| {
            selected
                .iter()
                .filter(|(sh, _)| *sh == h)
                .map(|(_, l)| *l)
                .collect::<Vec<_>>()
        });
        let op = |action: HunkAction| {
            (!busy).then(|| {
                Msg::Run(Op::Hunk {
                    path: sel.path.clone(),
                    header: line.text.clone(),
                    lines: lines.clone(),
                    action,
                })
            })
        };
        let (what, n) = if picked > 0 {
            ("linhas", picked)
        } else {
            ("trecho", 0)
        };
        let name = |verb: &str| -> String {
            match (verb, what) {
                ("prep", "linhas") => trf("Preparar {n} linha(s)", &[("n", &n)]),
                ("prep", _) => tr("Preparar trecho").into(),
                ("tirar", "linhas") => trf("Tirar {n} linha(s)", &[("n", &n)]),
                ("tirar", _) => tr("Tirar trecho").into(),
                (_, "linhas") => trf("Descartar {n} linha(s)", &[("n", &n)]),
                _ => tr("Descartar trecho").into(),
            }
        };
        if picked > 0 {
            r = r.push(
                button(muted(tr("Limpar escolha"), tokens).size(11))
                    .padding([2, 6])
                    .style(theme::bare_button)
                    .on_press(Msg::ClearLines),
            );
        }
        match group {
            ChangeGroup::Staged => {
                r = r.push(small_button(
                    Some(Icon::Minus),
                    name("tirar"),
                    op(HunkAction::Unstage),
                    false,
                    tokens,
                ));
            }
            _ => {
                r = r
                    .push(small_button(
                        None,
                        name("desc"),
                        op(HunkAction::Discard),
                        true,
                        tokens,
                    ))
                    .push(small_button(
                        Some(Icon::Plus),
                        name("prep"),
                        op(HunkAction::Stage),
                        false,
                        tokens,
                    ));
            }
        }
    }
    container(r)
        .width(Length::Fill)
        .padding([4, 12])
        .style(|theme: &Theme| {
            let t = theme::tokens_from_theme(theme);
            container::Style {
                background: Some(Background::Color(with_alpha(t.accent, 0.07))),
                ..Default::default()
            }
        })
        .into()
}

/// Numeros de linha de uma celula: os dois (unificado) ou so o do lado (lado a lado).
#[derive(Clone, Copy)]
enum DiffNumbers {
    Both(Option<u32>, Option<u32>),
    /// Lado a lado: so o numero do lado.
    Side(Option<u32>),
}

/// Como uma celula do diff e desenhada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellPaint {
    /// Altura do proprio texto (diff unificado).
    Normal,
    /// Invisivel, so para medir a altura da linha no lado a lado.
    Ghost,
    /// Ocupa a altura toda que recebe (lado a lado, por cima da medida).
    Fill,
}

/// Cores de sintaxe que combinam com o tema do Orbit (as mesmas do editor).
fn syntax_theme(tokens: &ThemeTokens) -> crate::code_highlight::Palette {
    crate::code_highlight::Palette::from_tokens(tokens)
}

/// Uma linha de codigo com as cores de sintaxe, quando ha. `base` pinta o que fica sem cor;
/// se `base` e transparente (a camada que so mede a altura), tudo fica transparente, mas o
/// texto continua o mesmo para quebrar a linha no mesmo ponto.
fn code_text<'a>(
    line: &str,
    spans: Option<&LineSpans>,
    base: Color,
    mono: Font,
) -> Element<'a, Msg> {
    let plain = || {
        text(line.to_string())
            .font(mono)
            .size(12)
            .color(base)
            .width(Length::Fill)
            .wrapping(Wrapping::WordOrGlyph)
            .into()
    };
    let Some(spans) = spans.filter(|s| !s.is_empty()) else {
        return plain();
    };
    let hidden = base.a == 0.0;
    let paint = |c: Color| if hidden { Color::TRANSPARENT } else { c };
    let mut parts: Vec<iced::widget::text::Span<'a, Msg, Font>> = Vec::new();
    let mut at = 0usize;
    for (range, color) in spans {
        let ok = range.start >= at
            && range.start <= range.end
            && range.end <= line.len()
            && line.is_char_boundary(range.start)
            && line.is_char_boundary(range.end);
        if !ok {
            return plain();
        }
        if range.start > at {
            parts.push(span(line[at..range.start].to_string()).color(paint(base)));
        }
        if range.end > range.start {
            parts.push(span(line[range.clone()].to_string()).color(paint(*color)));
        }
        at = range.end;
    }
    if at < line.len() {
        parts.push(span(line[at..].to_string()).color(paint(base)));
    }
    rich_text(parts)
        .font(mono)
        .size(12)
        .width(Length::Fill)
        .wrapping(Wrapping::WordOrGlyph)
        .into()
}

/// Uma linha do diff com numeros, marcador e cor; nas alteracoes locais, clicar numa linha
/// alterada a escolhe.
#[allow(clippy::too_many_arguments)]
fn line_cell<'a>(
    line: &'a DiffLine,
    hunk: Option<usize>,
    index: usize,
    numbers: DiffNumbers,
    comments: &OnDiff<'a>,
    pickable: bool,
    selected: &std::collections::BTreeSet<(usize, usize)>,
    paint: CellPaint,
    spans: Option<&LineSpans>,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let ghost = paint == CellPaint::Ghost;
    let (marker, fg, bg) = match line.kind {
        DiffLineKind::Added => (
            "+",
            tokens.text_primary,
            tint(tokens.bg_root, tokens.success, 0.13),
        ),
        DiffLineKind::Removed => (
            "-",
            tokens.text_primary,
            tint(tokens.bg_root, tokens.danger, 0.13),
        ),
        DiffLineKind::NoNewline => ("", tokens.text_muted, Color::TRANSPARENT),
        _ => (" ", tokens.text_secondary, Color::TRANSPARENT),
    };
    let (fg, bg) = if ghost {
        (Color::TRANSPARENT, Color::TRANSPARENT)
    } else {
        (fg, bg)
    };
    let changed = matches!(line.kind, DiffLineKind::Added | DiffLineKind::Removed);
    let picked = !ghost && hunk.is_some_and(|h| selected.contains(&(h, index)));
    let number = |n: Option<u32>| {
        text(n.map(|n| n.to_string()).unwrap_or_default())
            .font(mono)
            .size(12)
            .color_maybe(ghost.then_some(Color::TRANSPARENT))
            .width(Length::Fixed(40.0))
            .align_x(alignment::Horizontal::Right)
    };
    let numbers = match numbers {
        DiffNumbers::Both(old, new) => row![number(old), number(new)].spacing(6),
        DiffNumbers::Side(n) => row![number(n)],
    };
    // A camada que so mede a altura nao recebe cliques.
    let numbers: Element<'a, Msg> = if ghost {
        numbers.into()
    } else {
        comments.numbers(numbers, tokens.fg4, line, Msg::Comment)
    };
    let content = row![numbers]
        .spacing(6)
        .push(
            text(marker)
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fixed(12.0))
                .align_x(alignment::Horizontal::Center),
        )
        .push(code_text(&line.text, spans, fg, mono));
    let accent = tokens.accent;
    let cell = container(content)
        .width(Length::Fill)
        .height(if paint == CellPaint::Fill {
            Length::Fill
        } else {
            Length::Shrink
        })
        .padding([1, 12])
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(if picked {
                tint(bg, accent, 0.22)
            } else {
                bg
            })),
            border: Border {
                color: if picked { accent } else { Color::TRANSPARENT },
                width: if picked { 1.0 } else { 0.0 },
                radius: 0.0.into(),
            },
            ..Default::default()
        });
    match hunk {
        Some(h) if pickable && changed && !ghost => mouse_area(cell)
            .interaction(iced::mouse::Interaction::Pointer)
            .on_press(Msg::ToggleLine(h, index))
            .into(),
        _ => cell.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::git::parse_status_v2;

    #[test]
    fn toolbar_labels_use_git_terms_in_english() {
        use crate::i18n::translate;
        assert_eq!(translate(Language::English, "Puxar"), "Pull");
        assert_eq!(translate(Language::English, "Enviar"), "Push");
        assert_eq!(translate(Language::English, "Recarregar"), "Reload");
    }

    fn z(records: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for r in records {
            out.extend_from_slice(r.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn my_side_of_a_conflict_is_mine_during_a_rebase_too() {
        assert_eq!(side_words(None), (MY_SIDE, THEIR_SIDE));
        assert_eq!(side_words(Some(InProgress::Merge)), (MY_SIDE, THEIR_SIDE));
        assert_eq!(side_words(Some(InProgress::Rebase)), (THEIR_SIDE, MY_SIDE));
    }

    #[test]
    fn change_rows_split_conflicts_unstaged_and_staged() {
        let status = parse_status_v2(&z(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 aaa bbb both.rs",
            "1 A. N... 000000 100644 100644 000 ccc new.rs",
            "u UU N... 100644 100644 100644 100644 a b c conflict.txt",
            "? notes.txt",
        ]));
        let rows = change_rows(&status);
        let groups: Vec<(ChangeGroup, &str)> = rows
            .iter()
            .map(|r| (r.group, r.sel.path.as_str()))
            .collect();
        assert_eq!(
            groups,
            vec![
                (ChangeGroup::Conflict, "conflict.txt"),
                (ChangeGroup::Unstaged, "both.rs"),
                (ChangeGroup::Unstaged, "notes.txt"),
                (ChangeGroup::Staged, "both.rs"),
                (ChangeGroup::Staged, "new.rs"),
            ]
        );
        assert_eq!(rows[2].sel.side, DiffSide::Untracked);
    }

    #[test]
    fn branch_tree_groups_by_folder() {
        let b = |name: &str| BranchRef {
            name: name.into(),
            oid: "a".into(),
            upstream: None,
            ahead: 0,
            behind: 0,
            gone: false,
            is_head: false,
        };
        let refs = [b("main"), b("feature/a"), b("feature/b"), b("duet/x/y")];
        let tree = build_tree(refs.iter().map(|b| (b.name.as_str(), b)));
        assert_eq!(tree.leaves.len(), 1);
        assert_eq!(tree.folders["feature"].leaves.len(), 2);
        assert_eq!(tree.folders["duet"].folders["x"].leaves.len(), 1);
    }

    fn dl(kind: DiffLineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
        }
    }

    #[test]
    fn split_rows_pair_removed_with_added_and_keep_context_on_both_sides() {
        let lines = [
            dl(DiffLineKind::Context, "a"),
            dl(DiffLineKind::Removed, "b"),
            dl(DiffLineKind::Removed, "c"),
            dl(DiffLineKind::Added, "B"),
            dl(DiffLineKind::Context, "d"),
            dl(DiffLineKind::Added, "e"),
        ];
        let indexed: Vec<(usize, &DiffLine)> = lines.iter().enumerate().collect();
        let rows = split_rows(&indexed);
        let text = |c: Option<(usize, &DiffLine)>| c.map(|(i, l)| (i, l.text.clone()));
        let got: Vec<_> = rows.iter().map(|r| (text(r.left), text(r.right))).collect();
        assert_eq!(
            got,
            vec![
                (Some((0, "a".into())), Some((0, "a".into()))),
                (Some((1, "b".into())), Some((3, "B".into()))),
                (Some((2, "c".into())), None),
                (Some((4, "d".into())), Some((4, "d".into()))),
                (None, Some((5, "e".into()))),
            ]
        );
    }

    #[test]
    fn tree_nodes_list_folders_first_and_only_open_ones() {
        let paths: Vec<String> = ["README.md", "src/app.js", "src/lib/x.js", "styles/a.css"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut open = std::collections::HashSet::new();
        open.insert("src".to_string());
        let nodes = tree_nodes(&paths, &open);
        let got: Vec<(&str, usize, bool)> = nodes
            .iter()
            .map(|n| (n.path.as_str(), n.depth, n.is_dir))
            .collect();
        assert_eq!(
            got,
            vec![
                ("src", 0, true),
                ("src/lib", 1, true),
                ("src/app.js", 1, false),
                ("styles", 0, true),
                ("README.md", 0, false),
            ]
        );
        assert_eq!(parent_dirs("a/b/c.rs"), vec!["a", "a/b"]);
        assert!(parent_dirs("c.rs").is_empty());
    }

    #[test]
    fn ellipsize_keeps_short_text_and_cuts_long_text() {
        assert_eq!(ellipsize("curto", 10), "curto");
        assert_eq!(ellipsize("um texto bem comprido", 8), "um text…");
        assert_eq!(ellipsize("ação longa demais", 5).chars().count(), 5);
    }

    #[test]
    fn formats_times_in_both_languages() {
        assert!(!format_time(1_700_000_000).is_empty());
    }
}
