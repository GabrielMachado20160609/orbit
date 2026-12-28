//! Tela "Custos e uso" e o item da barra de status com o custo ou os limites do Claude e do
//! Antigravity.
//!
//! Quem usa assinatura vê quanto da janela de 5 horas e da semana já foi usado; quem usa a API
//! (Anthropic, Microsoft Foundry, Bedrock, Vertex) vê o custo da sessão, do dia, da semana e do
//! mês. No Antigravity as janelas são as da cota do grupo de modelos em uso. O dado vem de
//! [`orbit_core::agent_costs`].

use std::path::PathBuf;

use chrono::{DateTime, Duration, Local, Utc};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
};
use iced::{Alignment, Border, Color, Element, Font, Length};
use orbit_core::agent_costs::{
    self, Billing, BillingPreference, CostSource, CostTotals, DisplayMode, LimitWindow,
    LimitsSnapshot, UsageHistory, UsageRecord, UsageSettings,
};
use orbit_core::spend_alert::{self, SpendStage};
use orbit_core::AgentKind;

use crate::i18n::{self, tr, trf, Language};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Percentual a partir do qual a janela aparece em amarelo.
pub const WARN_PERCENT: f64 = 80.0;

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    Noop,
    ExportCsv,
    Exported(Option<PathBuf>),
    AskClear,
    ConfirmClear,
    CancelClear,
}

/// Estado da tela.
#[derive(Debug, Clone, Default)]
pub struct CostsPanel {
    pub open: bool,
    confirm_clear: bool,
    notice: Option<String>,
    /// Texto do campo do aviso de gasto enquanto é editado; sem ele, o campo mostra o valor
    /// salvo.
    amount_input: Option<String>,
}

/// O que o app deve fazer depois de uma mensagem da tela.
pub enum Outcome {
    None,
    Closed,
    Export,
    Clear,
}

impl CostsPanel {
    /// As Configurações abriram: o campo do aviso de gasto volta a mostrar o valor salvo.
    pub fn reset_amount_input(&mut self) {
        self.amount_input = None;
    }

    /// Texto do campo do aviso de gasto e se ele é um valor válido.
    fn amount_field(&self, settings: &UsageSettings) -> (String, bool) {
        match &self.amount_input {
            Some(typed) => (typed.clone(), spend_alert::parse_amount(typed).is_ok()),
            None => (
                settings.spend_alert().map(plain_amount).unwrap_or_default(),
                true,
            ),
        }
    }

    pub fn open(&mut self) {
        self.open = true;
        self.confirm_clear = false;
        self.notice = None;
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Close => {
                self.open = false;
                self.confirm_clear = false;
                Outcome::Closed
            }
            Msg::Noop => Outcome::None,
            Msg::ExportCsv => Outcome::Export,
            Msg::Exported(path) => {
                self.notice = path.map(|p| {
                    trf(
                        "Histórico salvo em {path}",
                        &[("path", &p.display().to_string())],
                    )
                });
                Outcome::None
            }
            Msg::AskClear => {
                self.confirm_clear = true;
                Outcome::None
            }
            Msg::CancelClear => {
                self.confirm_clear = false;
                Outcome::None
            }
            Msg::ConfirmClear => {
                self.confirm_clear = false;
                self.notice = Some(tr("Histórico de custos apagado").to_string());
                Outcome::Clear
            }
        }
    }
}

fn portuguese() -> bool {
    i18n::language() == Language::Portuguese
}

/// Dólares no formato do idioma da interface.
pub fn usd(value: f64) -> String {
    agent_costs::format_usd(value, portuguese())
}

/// Valor sem a moeda, para o campo de edição: "5" ou "5,50".
fn plain_amount(value: f64) -> String {
    let text = if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    };
    if portuguese() {
        text.replace('.', ",")
    } else {
        text
    }
}

/// Percentual sem casas, ou com uma abaixo de 10%.
pub fn percent(value: f64) -> String {
    let text = if value > 0.0 && value < 10.0 && value.fract() != 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    if portuguese() {
        format!("{}%", text.replace('.', ","))
    } else {
        format!("{text}%")
    }
}

/// Tempo até `at`, curto: "2 h 10 min", "3 d 4 h", "8 min".
pub fn until(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let left = (at - now).max(Duration::zero());
    let minutes = left.num_minutes();
    if minutes >= 24 * 60 {
        format!("{} d {} h", minutes / (24 * 60), (minutes % (24 * 60)) / 60)
    } else if minutes >= 60 {
        format!("{} h {} min", minutes / 60, minutes % 60)
    } else {
        format!("{} min", minutes.max(1))
    }
}

/// Horário local de `at`; com dia e mês quando não é hoje.
pub fn clock(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    if local.date_naive() == now.with_timezone(&Local).date_naive() {
        local.format("%H:%M").to_string()
    } else if portuguese() {
        local.format("%d/%m %H:%M").to_string()
    } else {
        local.format("%b %d %H:%M").to_string()
    }
}

/// Há quanto tempo, curto.
fn ago(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - at).num_minutes().max(0);
    if minutes < 1 {
        tr("agora").to_string()
    } else if minutes < 60 {
        trf("há {n} min", &[("n", &minutes)])
    } else if minutes < 48 * 60 {
        trf("há {n} h", &[("n", &(minutes / 60))])
    } else {
        trf("há {n} dias", &[("n", &(minutes / (24 * 60)))])
    }
}

/// Janelas da conta do agente que ainda valem.
pub fn live_windows(
    history: &UsageHistory,
    agent: AgentKind,
    now: DateTime<Utc>,
) -> (Option<LimitWindow>, Option<LimitWindow>) {
    let Some(snapshot) = history.limits_for(agent) else {
        return (None, None);
    };
    (
        LimitsSnapshot::current(snapshot.limits.five_hour.as_ref(), now),
        LimitsSnapshot::current(snapshot.limits.seven_day.as_ref(), now),
    )
}

/// A conta do agente já mostrou limites de assinatura alguma vez.
pub fn account_has_limits(history: &UsageHistory, agent: AgentKind) -> bool {
    history
        .limits_for(agent)
        .is_some_and(|l| l.limits.is_subscription())
}

/// Se o registro entra como custo de API.
fn counts_as_api(record: &UsageRecord, settings: &UsageSettings, history: &UsageHistory) -> bool {
    let has_limits = account_has_limits(history, record.agent);
    agent_costs::display_mode(settings.billing, record.billing, has_limits) == DisplayMode::Cost
}

/// Há algo do Antigravity no histórico.
fn has_agy(history: &UsageHistory) -> bool {
    history.agy_limits.is_some() || history.records.iter().any(|r| r.agent == AgentKind::Agy)
}

fn bar<'a, M: 'a>(used: f64, tokens: ThemeTokens, width: f32) -> Element<'a, M> {
    let used = used.clamp(0.0, 100.0);
    let fill = if used >= WARN_PERCENT {
        tokens.warning
    } else {
        tokens.accent
    };
    let filled = (used * 10.0).round() as u16;
    let rest = 1000u16.saturating_sub(filled);
    let segment = move |color: Color| {
        move |_: &iced::Theme| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: 3.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        }
    };
    let mut track = row![].height(Length::Fixed(6.0));
    if filled > 0 {
        track = track.push(
            container(horizontal_space())
                .width(Length::FillPortion(filled))
                .height(Length::Fill)
                .style(segment(fill)),
        );
    }
    if rest > 0 {
        track = track.push(horizontal_space().width(Length::FillPortion(rest)));
    }
    container(track)
        .width(Length::Fixed(width))
        .height(Length::Fixed(6.0))
        .style(segment(tokens.bg_surface_pressed))
        .into()
}

fn label<'a>(value: impl Into<String>, tokens: ThemeTokens) -> text::Text<'a> {
    text(value.into())
        .size(13)
        .font(tokens.font_regular())
        .color(tokens.text_primary)
}

fn muted<'a>(value: impl Into<String>, tokens: ThemeTokens) -> text::Text<'a> {
    text(value.into())
        .size(12)
        .font(tokens.font_regular())
        .color(tokens.text_muted)
}

fn window_row<'a>(
    name: &'a str,
    window: Option<LimitWindow>,
    seen: bool,
    tokens: ThemeTokens,
    now: DateTime<Utc>,
) -> Element<'a, Msg> {
    let name_text = label(name, tokens).width(Length::Fixed(140.0));
    match window {
        Some(w) => {
            let color = if w.used_percent >= WARN_PERCENT {
                tokens.warning
            } else {
                tokens.text_primary
            };
            let reset = w.resets_at.map_or_else(String::new, |at| {
                trf(
                    "reinicia em {time} ({clock})",
                    &[("time", &until(at, now)), ("clock", &clock(at, now))],
                )
            });
            row![
                name_text,
                bar(w.used_percent, tokens, 220.0),
                text(percent(w.used_percent))
                    .size(13)
                    .font(tokens.font_medium())
                    .color(color)
                    .width(Length::Fixed(52.0)),
                muted(reset, tokens),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        }
        None => row![
            name_text,
            muted(
                if seen {
                    tr("A janela reiniciou; o percentual volta na próxima resposta")
                } else {
                    tr("Sem dado ainda")
                },
                tokens
            ),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .into(),
    }
}

fn section<'a>(title: &'a str, body: Element<'a, Msg>, tokens: ThemeTokens) -> Element<'a, Msg> {
    container(
        column![
            text(title)
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted),
            body
        ]
        .spacing(10),
    )
    .padding(12)
    .width(Length::Fill)
    .style(theme::settings_section_card)
    .into()
}

fn total_column<'a>(name: &'a str, totals: CostTotals, tokens: ThemeTokens) -> Element<'a, Msg> {
    column![
        muted(name, tokens),
        text(usd(totals.usd))
            .size(18)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        muted(
            if totals.sessions == 1 {
                tr("1 sessão").to_string()
            } else {
                trf("{n} sessões", &[("n", &totals.sessions)])
            },
            tokens
        )
        .size(11),
    ]
    .spacing(2)
    .width(Length::FillPortion(1))
    .into()
}

/// Tela "Custos e uso".
pub fn view<'a>(
    panel: &'a CostsPanel,
    history: &'a UsageHistory,
    settings: &UsageSettings,
    tokens: ThemeTokens,
    mono: Font,
    now: DateTime<Utc>,
) -> Element<'a, Msg> {
    let header = row![
        icons::icon(Icon::AgentClaude, 16.0, tokens.text_primary),
        text(tr("Custos e uso"))
            .size(15)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        muted(
            if has_agy(history) {
                "Claude Code · Antigravity"
            } else {
                "Claude Code"
            },
            tokens
        ),
        horizontal_space(),
        button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
            .padding([6, 6])
            .style(theme::icon_ghost_button)
            .on_press(Msg::Close),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let has_limits = account_has_limits(history, AgentKind::Claude);
    let mut body = column![header].spacing(14);

    // Assinatura: janelas de 5 horas e da semana.
    let show_limits = match settings.billing {
        BillingPreference::Subscription => true,
        BillingPreference::Api => false,
        BillingPreference::Auto => has_limits,
    };
    if show_limits {
        let (five, week) = live_windows(history, AgentKind::Claude, now);
        let seen = has_limits;
        let mut limits = column![
            window_row(tr("Janela de 5 horas"), five, seen, tokens, now),
            window_row(tr("Semana"), week, seen, tokens, now),
        ]
        .spacing(10);
        let footer = match history.limits.as_ref() {
            Some(s) if s.limits.is_subscription() => trf(
                "Atualizado {ago}, na última resposta do Claude. É o mesmo dado do /usage.",
                &[("ago", &ago(s.observed_at, now))],
            ),
            _ => tr(
                "Os percentuais aparecem depois da primeira resposta numa aba do Claude com assinatura (Pro, Max ou Ultra).",
            )
            .to_string(),
        };
        limits = limits.push(muted(footer, tokens).size(11));
        body = body.push(section(tr("Assinatura"), limits.into(), tokens));
    }

    // Antigravity: cota do grupo de modelos em uso (5 horas e semana).
    let agy_limits = history
        .agy_limits
        .as_ref()
        .filter(|l| l.limits.is_subscription());
    if let Some(snapshot) = agy_limits.filter(|_| settings.billing != BillingPreference::Api) {
        let (five, week) = live_windows(history, AgentKind::Agy, now);
        let limits = column![
            window_row(tr("Janela de 5 horas"), five, true, tokens, now),
            window_row(tr("Semana"), week, true, tokens, now),
            muted(
                trf(
                    "Atualizado {ago}, na última resposta do Antigravity. É a cota do grupo de modelos em uso, a mesma do /usage dele.",
                    &[("ago", &ago(snapshot.observed_at, now))],
                ),
                tokens
            )
            .size(11),
        ]
        .spacing(10);
        body = body.push(section(tr("Antigravity: cota"), limits.into(), tokens));
    }

    // Gateway com limite de gastos.
    if let Some(spend) = history
        .limits
        .as_ref()
        .and_then(|l| l.limits.spend.clone())
        .filter(|_| settings.billing != BillingPreference::Subscription)
    {
        let amount = match (spend.used_usd, spend.limit_usd) {
            (Some(used), Some(limit)) => trf(
                "{used} de {limit}",
                &[("used", &usd(used)), ("limit", &usd(limit))],
            ),
            _ => String::new(),
        };
        body = body.push(section(
            tr("Limite de gastos"),
            row![
                bar(spend.used_percent.min(100.0), tokens, 220.0),
                text(percent(spend.used_percent))
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                muted(amount, tokens),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            tokens,
        ));
    }

    // Custo.
    let today = agent_costs::start_of_local_day(now);
    let api = |r: &UsageRecord| counts_as_api(r, settings, history);
    let subscription = |r: &UsageRecord| !counts_as_api(r, settings, history);
    // No automático, o cartão de custo aparece quando há sessão pela API (ou nada ainda, para
    // quem não tem assinatura); só assinatura mostra o equivalente na API.
    let any_api = history.records.iter().any(&api);
    let show_cost = match settings.billing {
        BillingPreference::Api => true,
        BillingPreference::Subscription => false,
        BillingPreference::Auto => any_api || (history.records.is_empty() && !has_limits),
    };
    if show_cost {
        let totals = row![
            total_column(tr("Hoje"), history.totals(Some(today), api), tokens),
            total_column(
                tr("7 dias"),
                history.totals(Some(now - Duration::days(7)), api),
                tokens
            ),
            total_column(
                tr("30 dias"),
                history.totals(Some(now - Duration::days(30)), api),
                tokens
            ),
            total_column("Total", history.totals(None, api), tokens),
        ]
        .spacing(12);
        let all = history.totals(None, api);
        let mut cost = column![totals].spacing(10);
        let mut note = tr(
            "Estimado pelo Claude Code a preço de tabela, como no /usage. Pode diferir da fatura.",
        )
        .to_string();
        if history
            .records
            .iter()
            .any(|r| r.agent == AgentKind::Agy && api(r))
        {
            note.push(' ');
            note.push_str(tr("No Antigravity, é a estimativa da própria CLI."));
        }
        if all.estimated {
            note.push(' ');
            note.push_str(tr(
                "Sessões sem esse dado usam a estimativa do Orbit pelos tokens.",
            ));
        }
        if history
            .records
            .iter()
            .any(|r| r.billing.partner_pricing() && api(r))
        {
            note.push(' ');
            note.push_str(tr(
                "No Bedrock e no Vertex o preço é do parceiro; o valor é só referência.",
            ));
        }
        cost = cost.push(muted(note, tokens).size(11));
        // Assinatura no modo automático: mostra o equivalente, sem misturar com a API.
        let sub_month = history.totals(Some(now - Duration::days(30)), subscription);
        if settings.billing == BillingPreference::Auto && sub_month.sessions > 0 {
            cost = cost.push(
                muted(
                    trf(
                        "Pela assinatura, os últimos 30 dias equivalem a {usd} na API (não é cobrado).",
                        &[("usd", &usd(sub_month.usd))],
                    ),
                    tokens,
                )
                .size(11),
            );
        }
        body = body.push(section(tr("Custo pela API"), cost.into(), tokens));
    } else {
        let month = history.totals(Some(now - Duration::days(30)), |_| true);
        body = body.push(section(
            tr("Equivalente na API"),
            column![
                row![
                    total_column(tr("30 dias"), month, tokens),
                    total_column("Total", history.totals(None, |_| true), tokens),
                ]
                .spacing(12),
                muted(
                    tr("Quanto o mesmo uso custaria pela API. Na assinatura não há cobrança por token."),
                    tokens
                )
                .size(11),
            ]
            .spacing(10)
            .into(),
            tokens,
        ));
    }

    // Sessões recentes.
    let recent = history.recent(40);
    let mut rows = column![].spacing(0);
    if recent.is_empty() {
        rows = rows.push(muted(
            tr("Nenhuma sessão do Claude ou do Antigravity registrada ainda. Abra uma aba de um deles e o custo aparece aqui depois da primeira resposta."),
            tokens,
        ));
    } else {
        let head = |t: &'a str, w: Length| muted(t, tokens).size(11).width(w);
        rows = rows.push(
            row![
                head(tr("Quando"), Length::Fixed(90.0)),
                head(tr("Projeto"), Length::FillPortion(2)),
                head(tr("Modelo"), Length::FillPortion(3)),
                head(tr("Cobrança"), Length::FillPortion(3)),
                head("Tokens", Length::Fixed(70.0)),
                head(tr("Custo"), Length::Fixed(90.0)),
            ]
            .spacing(8)
            .padding([4, 0]),
        );
        let any_estimate = recent
            .iter()
            .any(|r| r.cost().is_some_and(|(_, src)| src == CostSource::Orbit));
        for record in recent {
            let (cost, source) = record.cost().unwrap_or((0.0, CostSource::ClaudeCode));
            let mut cost_text = usd(cost);
            if source == CostSource::Orbit {
                cost_text.push('*');
            }
            let billing = if settings.billing == BillingPreference::Auto
                || record.billing != Billing::Unknown
            {
                tr(record.billing.label())
            } else {
                tr(settings.billing.label())
            };
            let cell = |t: String, w: Length| {
                text(t)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary)
                    .width(w)
                    .wrapping(text::Wrapping::None)
            };
            rows = rows.push(horizontal_rule(1).style(theme::hairline_rule));
            rows = rows.push(
                row![
                    cell(clock(record.updated_at, now), Length::Fixed(90.0)),
                    cell(record.project.clone(), Length::FillPortion(2)),
                    cell(
                        {
                            let model = record.model.clone().unwrap_or_else(|| "—".into());
                            if record.agent == AgentKind::Agy {
                                format!("Antigravity · {model}")
                            } else {
                                model
                            }
                        },
                        Length::FillPortion(3)
                    ),
                    cell(billing.to_string(), Length::FillPortion(3)),
                    cell(
                        orbit_core::agent_usage::compact_count(record.tokens.total()),
                        Length::Fixed(70.0)
                    ),
                    text(cost_text)
                        .size(12)
                        .font(mono)
                        .color(tokens.text_primary)
                        .width(Length::Fixed(90.0)),
                ]
                .spacing(8)
                .padding([5, 0])
                .align_y(Alignment::Center),
            );
        }
        if any_estimate {
            rows = rows.push(
                muted(
                    tr("* estimado pelo Orbit com a tabela de preços, sem o dado do Claude Code"),
                    tokens,
                )
                .size(11),
            );
        }
    }
    body = body.push(section(
        tr("Sessões recentes"),
        scrollable(rows).height(Length::Shrink).into(),
        tokens,
    ));

    // Ações.
    let mut actions = row![button(
        row![
            icons::icon(Icon::Export, 13.0, tokens.text_primary),
            label(tr("Exportar CSV"), tokens).size(12)
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    )
    .padding([6, 10])
    .style(theme::secondary_button)
    .on_press_maybe((!history.records.is_empty()).then_some(Msg::ExportCsv)),]
    .spacing(8)
    .align_y(Alignment::Center);
    if panel.confirm_clear {
        actions = actions.push(muted(tr("Apagar todo o histórico de custos?"), tokens));
        actions = actions.push(
            button(label(tr("Apagar"), tokens).size(12))
                .padding([6, 10])
                .style(theme::danger_button)
                .on_press(Msg::ConfirmClear),
        );
        actions = actions.push(
            button(label(tr("Cancelar"), tokens).size(12))
                .padding([6, 10])
                .style(theme::secondary_button)
                .on_press(Msg::CancelClear),
        );
    } else {
        actions = actions.push(
            button(
                row![
                    icons::icon(Icon::Trash, 13.0, tokens.text_muted),
                    muted(tr("Limpar histórico"), tokens)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::icon_ghost_button)
            .on_press_maybe((!history.records.is_empty()).then_some(Msg::AskClear)),
        );
    }
    if let Some(notice) = &panel.notice {
        actions = actions.push(horizontal_space());
        actions = actions.push(muted(notice.clone(), tokens).size(11));
    }
    body = body.push(actions);

    container(scrollable(body).height(Length::Shrink))
        .padding(16)
        .width(Length::Fixed(760.0))
        .max_height(680.0)
        .style(theme::palette_card)
        .into()
}

/// Texto curto da barra de status e as linhas da dica, para a aba do Claude em foco.
pub struct StatusItem {
    pub label: String,
    pub warn: bool,
    pub detail: Vec<String>,
}

/// Linha da dica com o quanto do valor do aviso de gasto a aba já usou.
fn alert_line(settings: &UsageSettings, cost: f64) -> Option<String> {
    let amount = settings.spend_alert()?;
    Some(trf(
        "Aviso de gasto: {percent} de {usd}",
        &[
            ("percent", &percent(cost / amount * 100.0)),
            ("usd", &usd(amount)),
        ],
    ))
}

/// Item da barra de status: percentuais para assinatura, custo para API.
pub fn status_item(
    history: &UsageHistory,
    settings: &UsageSettings,
    agent: AgentKind,
    billing: Billing,
    tab: uuid::Uuid,
    now: DateTime<Utc>,
) -> Option<StatusItem> {
    let has_limits = account_has_limits(history, agent);
    let cost = history.tab_cost(tab);
    match agent_costs::display_mode(settings.billing, billing, has_limits) {
        DisplayMode::Limits => {
            let (five, week) = live_windows(history, agent, now);
            if five.is_none() && week.is_none() {
                return None;
            }
            let short =
                |w: Option<LimitWindow>| w.map_or("—".to_string(), |w| percent(w.used_percent));
            let label = trf(
                "5h {five} · sem {week}",
                &[("five", &short(five)), ("week", &short(week))],
            );
            let warn = [five, week]
                .iter()
                .flatten()
                .any(|w| w.used_percent >= WARN_PERCENT);
            let mut detail = Vec::new();
            for (name, w) in [(tr("Janela de 5 horas"), five), (tr("Semana"), week)] {
                if let Some(w) = w {
                    let mut line = format!("{name}: {}", percent(w.used_percent));
                    if let Some(at) = w.resets_at {
                        line.push_str(&format!(
                            " · {}",
                            trf("reinicia em {time}", &[("time", &until(at, now))])
                        ));
                    }
                    detail.push(line);
                }
            }
            if let Some((usd_value, _)) = cost {
                detail.push(trf(
                    "Esta aba equivale a {usd} na API",
                    &[("usd", &usd(usd_value))],
                ));
                detail.extend(alert_line(settings, usd_value));
            }
            detail.push(tr("Clique para ver custos e uso").to_string());
            Some(StatusItem {
                label,
                warn,
                detail,
            })
        }
        DisplayMode::Cost => {
            let (value, source) = cost?;
            let today = agent_costs::start_of_local_day(now);
            let day = history.totals(Some(today), |r| {
                r.agent == agent
                    && agent_costs::display_mode(settings.billing, r.billing, has_limits)
                        == DisplayMode::Cost
            });
            let mut detail = vec![
                trf("Esta aba: {usd}", &[("usd", &usd(value))]),
                trf("Hoje: {usd}", &[("usd", &usd(day.usd))]),
            ];
            if let Some(line) = alert_line(settings, value) {
                detail.push(line);
            }
            if billing != Billing::Unknown {
                detail.push(tr(billing.label()).to_string());
            }
            detail.push(match (source, agent) {
                (CostSource::ClaudeCode, AgentKind::Agy) => {
                    tr("Estimado pelo Antigravity a preço de tabela").to_string()
                }
                (CostSource::ClaudeCode, _) => {
                    tr("Estimado pelo Claude Code, como no /usage").to_string()
                }
                (CostSource::Orbit, _) => tr("Estimado pelo Orbit pelos tokens").to_string(),
            });
            detail.push(tr("Clique para ver custos e uso").to_string());
            Some(StatusItem {
                label: usd(value),
                warn: settings
                    .spend_alert()
                    .is_some_and(|a| spend_alert::stage(value, a) != SpendStage::Below),
                detail,
            })
        }
    }
}

/// Cartão "Custos e uso" em Configurações > Agentes.
#[derive(Debug, Clone)]
pub enum SettingsMsg {
    SpendAmount(String),
    Billing(BillingPick),
    ReadStatusLine(bool),
    FollowAgent(bool),
    ContextWarn(ContextPick),
    Open,
}

/// Aplica a mudança; `true` quando precisa salvar.
pub fn update_settings(
    panel: &mut CostsPanel,
    settings: &mut UsageSettings,
    msg: SettingsMsg,
) -> bool {
    match msg {
        SettingsMsg::SpendAmount(typed) => {
            // Texto incompleto ou inválido fica no campo e não muda o valor salvo.
            let parsed = spend_alert::parse_amount(&typed);
            panel.amount_input = Some(typed);
            match parsed {
                Ok(amount) if amount != settings.spend_alert_usd => {
                    settings.spend_alert_usd = amount;
                    true
                }
                _ => false,
            }
        }
        SettingsMsg::Billing(pick) => {
            let changed = settings.billing != pick.0;
            settings.billing = pick.0;
            changed
        }
        SettingsMsg::ReadStatusLine(on) => {
            let changed = settings.read_status_line != on;
            settings.read_status_line = on;
            changed
        }
        SettingsMsg::FollowAgent(on) => {
            let changed = settings.follow_agent != on;
            settings.follow_agent = on;
            changed
        }
        SettingsMsg::ContextWarn(pick) => {
            let changed = settings.context_warn_pct != pick.0;
            settings.context_warn_pct = pick.0;
            changed
        }
        SettingsMsg::Open => false,
    }
}

pub fn view_settings<'a>(
    panel: &CostsPanel,
    settings: &UsageSettings,
    tokens: ThemeTokens,
) -> Element<'a, SettingsMsg> {
    let name = |t: &'a str| {
        container(
            text(t)
                .size(13)
                .font(tokens.font_regular())
                .color(tokens.text_primary),
        )
        .id(crate::settings_ui::anchor_id(t))
        .width(Length::Fixed(150.0))
    };
    let note = |t: &'a str| {
        text(t)
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted)
    };
    let billing = iced::widget::pick_list(
        billing_picks(),
        Some(BillingPick(settings.billing)),
        SettingsMsg::Billing,
    )
    .text_size(12)
    .padding([5, 8])
    .width(Length::Fixed(170.0))
    .style(theme::settings_pick_list);
    let context = iced::widget::pick_list(
        context_picks(settings.context_warn_pct),
        Some(ContextPick(settings.context_warn_pct)),
        SettingsMsg::ContextWarn,
    )
    .text_size(12)
    .padding([5, 8])
    .width(Length::Fixed(110.0))
    .style(theme::settings_pick_list);
    let (typed, valid) = panel.amount_field(settings);
    let amount = iced::widget::text_input(tr("Desligado"), &typed)
        .on_input(SettingsMsg::SpendAmount)
        .font(tokens.font_regular())
        .size(12)
        .padding([5, 8])
        .width(Length::Fixed(110.0))
        .style(theme::command_input_style);
    let amount_note = if valid {
        tr(
            "O Orbit avisa quando uma aba chega a 80% deste valor, quando passa dele e de novo a cada vez que o valor se repete. Vazio, não avisa. O agente não para sozinho. Na assinatura, o valor é o equivalente na API, que não é cobrado. O Codex não informa o custo e fica de fora.",
        )
    } else {
        tr("Digite um valor maior que zero, como 5 ou 2,50.")
    };
    container(
        column![
            row![
                text(tr("Custos e uso"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                horizontal_space(),
                button(
                    text(tr("Ver custos"))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_primary)
                )
                .padding([5, 10])
                .style(theme::secondary_button)
                .on_press(SettingsMsg::Open),
            ]
            .align_y(Alignment::Center),
            row![name(tr("Cobrança")), billing]
                .spacing(10)
                .align_y(Alignment::Center),
            note(tr(
                "Automático mostra o percentual das janelas de 5 horas e da semana para quem usa assinatura (Pro, Max, Ultra) e o custo para quem usa a API da Anthropic, o Microsoft Foundry, o Bedrock ou o Vertex."
            )),
            row![name(tr("Avisar gasto de")), muted("US$", tokens), amount]
                .spacing(10)
                .align_y(Alignment::Center),
            note(amount_note),
            row![name("Context notice at"), context]
                .spacing(10)
                .align_y(Alignment::Center),
            note(
                "Orbit suggests continuing in a clean session or compacting from this share of the context window, or from 250k tokens on larger windows. It warns again at 80%."
            ),
            row![
                name(tr("Ler pelo Claude Code")),
                iced::widget::toggler(settings.read_status_line)
                    .size(18)
                    .on_toggle(SettingsMsg::ReadStatusLine),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            note(tr(
                "Abas novas do Claude e do Antigravity abrem com uma linha de status do Orbit que lê o custo e os limites, os mesmos do /usage. Se você já tem uma linha de status, ela continua aparecendo. Desligado, o custo do Claude é estimado pelos tokens e o Antigravity fica sem uso."
            )),
            row![
                name(tr("Pedidos dos agentes")),
                iced::widget::toggler(settings.follow_agent)
                    .size(18)
                    .on_toggle(SettingsMsg::FollowAgent),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            note(tr(
                "Abas novas do Claude avisam o Orbit quando pedem permissão, fazem uma pergunta ou terminam. O pedido aparece num cartão e no celular, com botões para responder. Funciona com o Claude Code 2.1.80 ou mais novo. O GitHub Copilot e o OpenCode só avisam: a resposta é na aba."
            )),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fill)
    .style(theme::settings_section_card)
    .into()
}

/// A percentage in the context notice picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPick(pub u64);

impl std::fmt::Display for ContextPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}%", self.0)
    }
}

/// The offered percentages, plus the current one when `config.toml` has another.
fn context_picks(current: u64) -> Vec<ContextPick> {
    let mut picks = vec![40, 50, 60, 70];
    if !picks.contains(&current) {
        picks.push(current);
        picks.sort_unstable();
    }
    picks.into_iter().map(ContextPick).collect()
}

/// Opção do seletor de cobrança em Configurações.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillingPick(pub BillingPreference);

impl std::fmt::Display for BillingPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(self.0.label()))
    }
}

pub fn billing_picks() -> Vec<BillingPick> {
    BillingPreference::ALL
        .iter()
        .copied()
        .map(BillingPick)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::agent_costs::{RateLimits, SessionUpdate, StatusSnapshot};

    #[test]
    fn context_notice_keeps_a_percentage_typed_in_the_config() {
        let shown = |current| -> Vec<String> {
            let picks = context_picks(current);
            picks.iter().map(ToString::to_string).collect()
        };
        assert_eq!(shown(60), ["40%", "50%", "60%", "70%"]);
        assert_eq!(shown(45), ["40%", "45%", "50%", "60%", "70%"]);
        let mut settings = UsageSettings::default();
        let mut panel = CostsPanel::default();
        let mut pick = |p| {
            let msg = SettingsMsg::ContextWarn(ContextPick(p));
            update_settings(&mut panel, &mut settings, msg)
        };
        assert!(pick(50));
        assert!(!pick(50));
        assert_eq!(settings.context_warn_pct, 50);
    }

    #[test]
    fn formats_time_left_and_percent() {
        let now = Utc::now();
        assert_eq!(until(now + Duration::minutes(130), now), "2 h 10 min");
        assert_eq!(until(now + Duration::hours(52), now), "2 d 4 h");
        assert_eq!(until(now - Duration::minutes(5), now), "1 min");
        // Idioma padrão dos testes (português); não troca o global, outros testes rodam juntos.
        assert_eq!(percent(4.5), "4,5%");
        assert_eq!(percent(41.2), "41%");
        assert_eq!(usd(1.5), "US$ 1,50");
    }

    #[test]
    fn labels_shown_at_display_time_have_english() {
        // Nomes de produto (Microsoft Foundry, Amazon Bedrock, Google Vertex AI, API) ficam iguais.
        for pt in [
            Billing::Subscription.label(),
            Billing::AnthropicApi.label(),
            Billing::Gateway.label(),
            Billing::Unknown.label(),
            BillingPreference::Auto.label(),
            BillingPreference::Subscription.label(),
        ] {
            assert_ne!(i18n::translate(Language::English, pt), pt, "{pt}");
        }
    }

    #[test]
    fn status_item_shows_limits_for_subscription_and_cost_for_api() {
        let now = Utc::now();
        let tab = uuid::Uuid::new_v4();
        let mut history = UsageHistory::default();
        let settings = UsageSettings::default();
        let api = SessionUpdate {
            tab,
            project: "p".into(),
            billing: Billing::Foundry,
            status: Some(StatusSnapshot {
                session_id: Some("s".into()),
                cost_usd: Some(1.25),
                ..StatusSnapshot::default()
            }),
            ..SessionUpdate::default()
        };
        history.apply(&api, now);
        let item = status_item(
            &history,
            &settings,
            AgentKind::Claude,
            Billing::Foundry,
            tab,
            now,
        )
        .unwrap();
        assert!(item.label.contains("1"));
        assert!(!item.warn);

        let limits = RateLimits {
            five_hour: Some(LimitWindow {
                used_percent: 85.0,
                resets_at: Some(now + Duration::hours(1)),
            }),
            seven_day: Some(LimitWindow {
                used_percent: 30.0,
                resets_at: None,
            }),
            spend: None,
        };
        let sub = SessionUpdate {
            billing: Billing::Unknown,
            status: Some(StatusSnapshot {
                session_id: Some("s2".into()),
                cost_usd: Some(0.5),
                limits,
                ..StatusSnapshot::default()
            }),
            ..api
        };
        history.apply(&sub, now);
        let item = status_item(
            &history,
            &settings,
            AgentKind::Claude,
            Billing::Subscription,
            tab,
            now,
        )
        .unwrap();
        assert!(item.label.starts_with("5h 85%"), "{}", item.label);
        assert!(item.warn);
        // Preferência API força o custo, mesmo na assinatura.
        let api_pref = UsageSettings {
            billing: BillingPreference::Api,
            ..UsageSettings::default()
        };
        let item = status_item(
            &history,
            &api_pref,
            AgentKind::Claude,
            Billing::Subscription,
            tab,
            now,
        )
        .unwrap();
        assert!(item.label.starts_with("US$"));
    }

    #[test]
    fn spend_amount_is_saved_only_when_valid() {
        let mut panel = CostsPanel::default();
        let mut settings = UsageSettings::default();
        let mut typed = |text: &str| {
            let saved = update_settings(
                &mut panel,
                &mut settings,
                SettingsMsg::SpendAmount(text.into()),
            );
            (
                saved,
                settings.spend_alert_usd,
                panel.amount_field(&settings),
            )
        };
        assert_eq!(typed("5"), (true, Some(5.0), ("5".into(), true)));
        // "5," ainda vale 5: nada a salvar, e o campo não apaga a vírgula de quem digita.
        assert_eq!(typed("5,"), (false, Some(5.0), ("5,".into(), true)));
        assert_eq!(typed("5,5"), (true, Some(5.5), ("5,5".into(), true)));
        assert_eq!(typed("5,5x"), (false, Some(5.5), ("5,5x".into(), false)));
        panel.reset_amount_input();
        assert_eq!(panel.amount_field(&settings), ("5,50".into(), true));
        assert!(update_settings(
            &mut panel,
            &mut settings,
            SettingsMsg::SpendAmount(String::new())
        ));
        assert!(settings.is_default());
    }

    #[test]
    fn status_item_turns_yellow_near_the_amount() {
        let now = Utc::now();
        let tab = uuid::Uuid::new_v4();
        let mut history = UsageHistory::default();
        history.apply(
            &SessionUpdate {
                tab,
                billing: Billing::Foundry,
                status: Some(StatusSnapshot {
                    session_id: Some("s".into()),
                    cost_usd: Some(4.2),
                    ..StatusSnapshot::default()
                }),
                ..SessionUpdate::default()
            },
            now,
        );
        let item = |amount| {
            let settings = UsageSettings {
                spend_alert_usd: amount,
                ..UsageSettings::default()
            };
            status_item(
                &history,
                &settings,
                AgentKind::Claude,
                Billing::Foundry,
                tab,
                now,
            )
            .unwrap()
        };
        assert!(!item(None).warn);
        assert!(!item(Some(20.0)).warn);
        let near = item(Some(5.0));
        assert!(near.warn);
        assert!(near
            .detail
            .contains(&"Aviso de gasto: 84% de US$ 5,00".to_string()));
    }

    #[test]
    fn antigravity_tab_shows_its_own_quota() {
        let now = Utc::now();
        let claude_tab = uuid::Uuid::new_v4();
        let agy_tab = uuid::Uuid::new_v4();
        let mut history = UsageHistory::default();
        let settings = UsageSettings::default();
        let window = |used: f64| LimitWindow {
            used_percent: used,
            resets_at: Some(now + Duration::hours(2)),
        };
        // Claude pela API, Antigravity pela assinatura do Google.
        history.apply(
            &SessionUpdate {
                tab: claude_tab,
                agent: Some(AgentKind::Claude),
                billing: Billing::Foundry,
                status: Some(StatusSnapshot {
                    session_id: Some("c".into()),
                    cost_usd: Some(2.0),
                    ..StatusSnapshot::default()
                }),
                ..SessionUpdate::default()
            },
            now,
        );
        history.apply(
            &SessionUpdate {
                tab: agy_tab,
                agent: Some(AgentKind::Agy),
                status: Some(StatusSnapshot {
                    session_id: Some("g".into()),
                    cost_usd: Some(0.42),
                    limits: RateLimits {
                        five_hour: Some(window(25.0)),
                        seven_day: Some(window(6.0)),
                        spend: None,
                    },
                    ..StatusSnapshot::default()
                }),
                ..SessionUpdate::default()
            },
            now,
        );
        let settings_ref = &settings;
        let agy = status_item(
            &history,
            settings_ref,
            AgentKind::Agy,
            Billing::Subscription,
            agy_tab,
            now,
        )
        .unwrap();
        assert!(agy.label.starts_with("5h 25%"), "{}", agy.label);
        // A aba do Claude continua com o custo dela, sem a cota do Antigravity.
        let claude = status_item(
            &history,
            settings_ref,
            AgentKind::Claude,
            Billing::Foundry,
            claude_tab,
            now,
        )
        .unwrap();
        assert!(claude.label.starts_with("US$ 2"), "{}", claude.label);
        assert!(!account_has_limits(&history, AgentKind::Claude));
    }
}
