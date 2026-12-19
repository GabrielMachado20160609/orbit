//! Telas da area de Git: barra lateral, barra de ferramentas, historico com grafo, detalhe
//! do commit, alteracoes locais com diff e caixa de commit, janelas de confirmacao.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use iced::widget::text::Wrapping;
use iced::widget::{
    button, checkbox, column, container, horizontal_rule, horizontal_space, mouse_area, row,
    scrollable, stack, text, text_editor, text_input, tooltip, vertical_rule, Column, Row, Space,
};
use iced::{
    alignment, Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme,
};
use orbit_core::git::{ChangeKind, DiffLineKind, DiffSide, FileDiff, GitError, RepoStatus};
use orbit_core::git_history::{
    self, BranchRef, HunkAction, InProgress, RefKind, RefLabel, ResetMode,
};

use orbit_core::git_conflict::{Choice, Segment};
use orbit_core::git_rebase::{self, RebaseAction};

use super::graph::{self, GraphCell};

use super::{
    commit_list_id, dialog_input_id, summary_input_id, ChangeSel, Confirm, DetailTab, Dialog,
    GitView, Mode, Msg, Op, Section, SideItem, ROW_HEIGHT,
};
use crate::i18n::{language, tr, trf, Language};
use crate::icons::{self, Icon};
use crate::theme::{self, with_alpha, ThemeTokens};

/// Largura da barra lateral do Git.
pub const SIDEBAR_WIDTH: f32 = 264.0;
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

pub fn sidebar(view: &GitView, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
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
        body = body.push(view.view_branches(tokens, mono));
        body = body.push(view.view_remotes(tokens, mono));
        body = body.push(view.view_tags(tokens));
        body = body.push(view.view_stashes(tokens));
    }

    container(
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
        .push_maybe(
            view.side_item
                .as_ref()
                .filter(|_| view.root.is_some())
                .map(|item| view.side_actions(item, tokens)),
        )
        .spacing(10),
    )
    .width(Length::Fixed(SIDEBAR_WIDTH))
    .height(Length::Fill)
    .padding(Padding {
        top: 12.0,
        right: 6.0,
        bottom: 8.0,
        left: 12.0,
    })
    .style(theme::sidebar_container)
    .into()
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
            col = col.push(self.view_branch_row(b, depth, remote, tokens, mono));
        }
        col.into()
    }

    fn view_branch_row<'a>(
        &'a self,
        b: &'a BranchRef,
        depth: usize,
        remote: bool,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let item = if remote {
            SideItem::Remote(b.name.clone())
        } else {
            SideItem::Local(b.name.clone())
        };
        let selected = self.side_item.as_ref() == Some(&item);
        let leaf = b.name.rsplit('/').next().unwrap_or(&b.name).to_string();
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
        let col = Column::new().push(
            button(r)
                .width(Length::Fill)
                .padding([4, 6])
                .style(side_row_style(selected))
                .on_press(Msg::SelectSide(item.clone())),
        );
        col.into()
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
        }
        let (icon, name) = match item {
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
                };
                let mut col = column![self.view_toolbar(tokens, mono)]
                    .push(horizontal_rule(1).style(theme::hairline_rule));
                if let Some(op) = self.in_progress {
                    col = col.push(self.view_in_progress(op, tokens));
                }
                col.push(content).into()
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
        layers.into()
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

        let header = container(
            row![
                Space::with_width(Length::Fixed(graph_w)),
                caption(tr("Descrição"), tokens).width(Length::Fill),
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
                .width(Length::Fixed(240.0)),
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
            horizontal_space(),
            actions,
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
                avatar(name, email, 38.0, tokens),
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

        let mut files_col = Column::new().spacing(1);
        if let Some(files) = &self.detail_files {
            files_col = files_col.push(
                caption(
                    trf("{n} arquivo(s) alterado(s)", &[("n", &files.files.len())]),
                    tokens,
                )
                .size(12),
            );
            for f in &files.files {
                files_col = files_col.push(
                    button(
                        row![
                            kind_badge(f.kind, tokens, mono),
                            path_label(&f.path, tokens)
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([4, 6])
                    .style(side_row_style(false))
                    .on_press(Msg::SelectDetailFile(f.path.clone(), f.orig_path.clone())),
                );
            }
            if files.truncated {
                files_col =
                    files_col.push(muted(tr("Lista cortada: commit muito grande."), tokens));
            }
        }

        scrollable(
            column![
                people,
                column![field("SHA", sha.into()), field("Pais", parents.into()),].spacing(6),
                labels,
                horizontal_rule(1).style(theme::hairline_rule),
                message,
                horizontal_rule(1).style(theme::hairline_rule),
                files_col,
            ]
            .spacing(14)
            .padding([16, 24]),
        )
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
                let path = self
                    .detail_file
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .unwrap_or_default();
                column![
                    diff_header(&path, diff, None, tokens, mono),
                    horizontal_rule(1).style(theme::hairline_rule),
                    view_diff(diff, None, &self.selected_lines, tokens, mono),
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
                    diff_header(&sel.path, diff, Some((self, sel, group)), tokens, mono),
                    horizontal_rule(1).style(theme::hairline_rule),
                    view_diff(
                        diff,
                        Some((sel, group, busy)),
                        &self.selected_lines,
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
                    tr("Minha em todos"),
                    (!busy).then_some(Msg::ChooseAll(Choice::Ours)),
                    false,
                    tokens
                ),
                small_button(
                    None,
                    tr("Deles em todos"),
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
                    tr("Minha versão").to_string()
                } else {
                    trf("Minha versão ({name})", &[("name", &ours_label)])
                },
                ours_color
            ),
            column_title(Icon::Check, tr("Resultado").into(), tokens.text_secondary),
            column_title(
                Icon::GitMerge,
                if theirs_label.is_empty() {
                    tr("Versão deles").to_string()
                } else {
                    trf("Versão deles ({name})", &[("name", &theirs_label)])
                },
                theirs_color
            ),
        ];

        let code_lines = |lines: &[String], color: Color, bg: Color| -> Element<'_, Msg> {
            let mut col = Column::new();
            if lines.is_empty() {
                col = col.push(container(muted(tr("(vazio)"), tokens).size(11)).padding([2, 10]));
            }
            for l in lines {
                col = col.push(
                    container(
                        text(l.clone())
                            .font(mono)
                            .size(12)
                            .color(color)
                            .wrapping(Wrapping::WordOrGlyph),
                    )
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
                        container(side_button(
                            tr("Usar a minha").into(),
                            Choice::Ours,
                            ours_color
                        ))
                        .padding([6, 10]),
                        code_lines(&c.ours, tokens.text_primary, ours_bg),
                    ];
                    let theirs_col = column![
                        container(side_button(
                            tr("Usar a deles").into(),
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
                    let both = row![
                        side_button(tr("As duas").into(), Choice::OursThenTheirs, tokens.success),
                        side_button(
                            tr("Deles e minha").into(),
                            Choice::TheirsThenOurs,
                            tokens.success
                        ),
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
                    let mut row_el = row![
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
                    list = list.push(container(item).padding([4, 6]).width(Length::Fill).style(
                        move |theme: &Theme| {
                            let t = theme::tokens_from_theme(theme);
                            container::Style {
                                background: Some(Background::Color(if dropped {
                                    with_alpha(t.danger, 0.06)
                                } else {
                                    t.bg_surface
                                })),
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
                let problem = git_rebase::validate_steps(steps);
                let mut col = column![
                    title(trf(
                        "Rebase interativo de {branch} desde {oid}",
                        &[("branch", &branch), ("oid", &git_history::short_oid(base))]
                    )),
                    muted(
                        tr("O primeiro da lista é aplicado primeiro. Use as setas para mudar a ordem. Os commits são reescritos; se a branch já foi enviada, o próximo envio precisa ser forçado."),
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
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some((view, sel, group)) = local {
        let busy = view.busy.is_some();
        let on = |msg: Msg| (!busy).then_some(msg);
        match group {
            ChangeGroup::Conflict => {
                r = r
                    .push(small_button(
                        None,
                        tr("Usar a minha versão"),
                        on(Msg::Run(Op::Resolve {
                            path: sel.path.clone(),
                            ours: true,
                        })),
                        false,
                        tokens,
                    ))
                    .push(small_button(
                        None,
                        tr("Usar a versão deles"),
                        on(Msg::Run(Op::Resolve {
                            path: sel.path.clone(),
                            ours: false,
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

/// Diff com numeros de linha. Com `local`, cada trecho ganha botoes para preparar, tirar ou
/// descartar, e clicar numa linha alterada escolhe so ela.
fn view_diff<'a>(
    diff: &'a FileDiff,
    local: Option<LocalCtx<'a>>,
    selected: &std::collections::BTreeSet<(usize, usize)>,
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
    let hunk_actions = local.filter(|(sel, group, _)| {
        sel.side != DiffSide::Untracked && *group != ChangeGroup::Conflict
    });
    let mut col = Column::new();
    let mut hunk: Option<usize> = None;
    let mut body_index = 0usize;
    let mut shown = 0usize;
    for line in &diff.lines {
        if line.kind == DiffLineKind::Meta {
            continue;
        }
        if shown >= MAX_DIFF_ROWS {
            break;
        }
        shown += 1;
        if line.kind == DiffLineKind::Hunk {
            let h = hunk.map_or(0, |h| h + 1);
            hunk = Some(h);
            body_index = 0;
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
            col = col.push(container(r).width(Length::Fill).padding([4, 12]).style(
                |theme: &Theme| {
                    let t = theme::tokens_from_theme(theme);
                    container::Style {
                        background: Some(Background::Color(with_alpha(t.accent, 0.07))),
                        ..Default::default()
                    }
                },
            ));
            continue;
        }
        let index = body_index;
        body_index += 1;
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
        let changed = matches!(line.kind, DiffLineKind::Added | DiffLineKind::Removed);
        let picked = hunk.is_some_and(|h| selected.contains(&(h, index)));
        let number = |n: Option<u32>| {
            text(n.map(|n| n.to_string()).unwrap_or_default())
                .font(mono)
                .size(12)
                .color(tokens.fg4)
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
                .width(Length::Fixed(12.0))
                .align_x(alignment::Horizontal::Center),
            text(line.text.clone())
                .font(mono)
                .size(12)
                .color(fg)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        ]
        .spacing(6);
        let accent = tokens.accent;
        let cell = container(content)
            .width(Length::Fill)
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
        match (hunk_actions, hunk) {
            (Some(_), Some(h)) if changed => {
                col = col.push(
                    mouse_area(cell)
                        .interaction(iced::mouse::Interaction::Pointer)
                        .on_press(Msg::ToggleLine(h, index)),
                );
            }
            _ => col = col.push(cell),
        }
    }
    let rendered = diff
        .lines
        .iter()
        .filter(|l| l.kind != DiffLineKind::Meta)
        .count();
    if diff.truncated || rendered > shown {
        col = col.push(
            container(muted(
                tr("Diff grande: só o início aparece aqui. Use git diff no terminal para ver tudo."),
                tokens,
            ))
            .padding([8, 12]),
        );
    }
    if hunk_actions.is_some() {
        col = col.push(
            container(muted(
                tr("Dica: clique nas linhas + e - para escolher só algumas."),
                tokens,
            ))
            .padding([10, 12]),
        );
    }
    scrollable(col)
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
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

    #[test]
    fn formats_times_in_both_languages() {
        assert!(!format_time(1_700_000_000).is_empty());
    }
}
