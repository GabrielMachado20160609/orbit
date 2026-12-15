//! Painel do Azure DevOps: work items do sprint atual do projeto configurado no workspace.
//!
//! O PAT fica só no Gerenciador de Credenciais do Windows (alvo `Orbit:AzureDevOps:<org>`).
//! Ele é lido na thread da requisição, usado e descartado: nunca vai para arquivo, para o
//! estado da interface ou para os logs. Fora do Windows, o painel usa a variável de ambiente
//! `AZURE_DEVOPS_EXT_PAT` (a mesma da extensão `az devops`) e não guarda nada.

use std::time::Duration;

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_input, Column, Space,
};
use iced::{event, Alignment, Element, Event, Font, Length, Task};
use orbit_core::azure_boards::{self, Iteration, StateGroup, WorkItem};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

const SEARCH_ID: &str = "orbit-azure-search";
const TOKEN_ID: &str = "orbit-azure-token";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Cofre do token: Gerenciador de Credenciais no Windows, variável de ambiente nos outros.
pub mod credential {
    pub const ENV_VAR: &str = "AZURE_DEVOPS_EXT_PAT";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Source {
        Stored,
        Env,
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn target(org: &str) -> String {
        format!("Orbit:AzureDevOps:{}", org.trim().to_ascii_lowercase())
    }

    pub fn store_available() -> bool {
        cfg!(windows)
    }

    /// Onde há um token para a organização, sem lê-lo para a interface.
    pub fn source(org: &str) -> Option<Source> {
        if stored(org).is_some() {
            Some(Source::Stored)
        } else if env().is_some() {
            Some(Source::Env)
        } else {
            None
        }
    }

    /// O token, para uso imediato numa requisição.
    pub fn load(org: &str) -> Option<String> {
        stored(org).or_else(env)
    }

    fn env() -> Option<String> {
        std::env::var(ENV_VAR).ok().filter(|v| !v.trim().is_empty())
    }

    #[cfg(windows)]
    fn stored(org: &str) -> Option<String> {
        win::read(&target(org))
    }

    #[cfg(not(windows))]
    fn stored(_org: &str) -> Option<String> {
        None
    }

    #[cfg(windows)]
    pub fn save(org: &str, secret: &str) -> Result<(), String> {
        win::write(&target(org), secret.trim())
    }

    #[cfg(not(windows))]
    pub fn save(_org: &str, _secret: &str) -> Result<(), String> {
        Err(crate::i18n::trf(
            "O Gerenciador de Credenciais só existe no Windows. Aqui, defina {var} no ambiente.",
            &[("var", &ENV_VAR)],
        ))
    }

    #[cfg(windows)]
    pub fn forget(org: &str) -> Result<(), String> {
        win::delete(&target(org))
    }

    #[cfg(not(windows))]
    pub fn forget(_org: &str) -> Result<(), String> {
        Ok(())
    }

    #[cfg(windows)]
    mod win {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::Security::Credentials::{
            CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        };

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        pub fn read(target: &str) -> Option<String> {
            let name = wide(target);
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            // SAFETY: `name` é UTF-16 terminado em zero e vive durante a chamada; `cred` recebe
            // um bloco alocado pelo sistema que liberamos com CredFree logo abaixo.
            let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
            if ok == 0 || cred.is_null() {
                return None;
            }
            // SAFETY: CredReadW teve sucesso, então `cred` aponta para um CREDENTIALW válido cujo
            // blob tem `CredentialBlobSize` bytes.
            let value = unsafe {
                let c = &*cred;
                if c.CredentialBlob.is_null() {
                    None
                } else {
                    let bytes =
                        std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                    String::from_utf8(bytes.to_vec()).ok()
                }
            };
            // SAFETY: libera o bloco devolvido por CredReadW, uma única vez.
            unsafe { CredFree(cred as *const core::ffi::c_void) };
            value.filter(|v| !v.trim().is_empty())
        }

        pub fn write(target: &str, secret: &str) -> Result<(), String> {
            let name = wide(target);
            let user = wide("Orbit");
            let mut blob = secret.as_bytes().to_vec();
            // SAFETY: CREDENTIALW é uma struct C simples; zero é um valor inicial válido.
            let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = name.as_ptr() as *mut u16;
            cred.UserName = user.as_ptr() as *mut u16;
            cred.CredentialBlobSize = blob.len() as u32;
            cred.CredentialBlob = blob.as_mut_ptr();
            cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
            // SAFETY: todos os ponteiros apontam para buffers vivos até o fim da chamada.
            let ok = unsafe { CredWriteW(&cred, 0) };
            blob.fill(0);
            if ok == 0 {
                // SAFETY: lê o erro da chamada anterior nesta thread.
                let code = unsafe { GetLastError() };
                Err(crate::i18n::trf(
                    "Não foi possível salvar no Gerenciador de Credenciais (erro {code}).",
                    &[("code", &code)],
                ))
            } else {
                Ok(())
            }
        }

        pub fn delete(target: &str) -> Result<(), String> {
            let name = wide(target);
            // SAFETY: `name` é UTF-16 terminado em zero e vive durante a chamada.
            let ok = unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                Err(crate::i18n::tr(
                    "Não foi possível remover o token do Gerenciador de Credenciais.",
                )
                .to_string())
            } else {
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sprint {
    pub iteration: Option<Iteration>,
    pub items: Vec<WorkItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    NoToken,
    Unauthorized(String),
    Other(String),
}

/// Endereço da API. Em builds de desenvolvimento, `ORBIT_AZURE_DEVOPS_BASE_URL` aponta para um
/// servidor local de teste.
fn api_url(url: String) -> String {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("ORBIT_AZURE_DEVOPS_BASE_URL") {
        return url.replacen("https://dev.azure.com", base.trim_end_matches('/'), 1);
    }
    url
}

fn get(client: &reqwest::blocking::Client, url: String, auth: &str) -> Result<String, FetchError> {
    let resp = client
        .get(api_url(url))
        .header("Authorization", auth)
        .header("Accept", "application/json")
        .send()
        .map_err(|e| {
            FetchError::Other(trf("Sem conexão com o Azure DevOps: {err}", &[("err", &e)]))
        })?;
    let status = resp.status().as_u16();
    let is_json = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    // Token inválido às vezes volta como 203 com a página de login em HTML.
    if status == 401 || status == 203 || (status == 200 && !is_json) {
        return Err(FetchError::Unauthorized(azure_boards::http_error_message(
            401,
        )));
    }
    if !(200..300).contains(&status) {
        return Err(FetchError::Other(azure_boards::http_error_message(status)));
    }
    resp.text().map_err(|e| {
        FetchError::Other(trf(
            "Resposta incompleta do Azure DevOps: {err}",
            &[("err", &e)],
        ))
    })
}

/// Lê o token, busca o sprint atual e os itens dele. Roda fora da thread da interface.
pub fn fetch_sprint(org: &str, project: &str) -> Result<Sprint, FetchError> {
    let Some(pat) = credential::load(org) else {
        return Err(FetchError::NoToken);
    };
    let auth = {
        use base64::Engine as _;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!(":{}", pat.trim()))
        )
    };
    drop(pat);
    let client = reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| FetchError::Other(e.to_string()))?;
    let body = get(
        &client,
        azure_boards::current_iteration_url(org, project),
        &auth,
    )?;
    let Some(iteration) =
        azure_boards::parse_current_iteration(&body).map_err(FetchError::Other)?
    else {
        return Ok(Sprint {
            iteration: None,
            items: Vec::new(),
        });
    };
    let body = get(
        &client,
        azure_boards::iteration_items_url(org, project, &iteration.id),
        &auth,
    )?;
    let ids = azure_boards::parse_iteration_item_ids(&body).map_err(FetchError::Other)?;
    let mut items = Vec::new();
    for chunk in ids.chunks(azure_boards::MAX_IDS_PER_CALL) {
        let body = get(
            &client,
            azure_boards::work_items_url(org, project, chunk),
            &auth,
        )?;
        items.extend(azure_boards::parse_work_items(&body).map_err(FetchError::Other)?);
    }
    azure_boards::sort_for_board(&mut items, &ids);
    Ok(Sprint {
        iteration: Some(iteration),
        items,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    NotConfigured,
    NeedToken,
    Loading,
    Failed { message: String, unauthorized: bool },
    Loaded(Sprint),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    TokenInput(String),
    SaveToken,
    ForgetToken,
    Refresh,
    Loaded(u64, Result<Sprint, FetchError>),
    Move(isize),
    Pick(usize),
    Accept,
    OpenProjectLinks,
    Close,
    Noop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    OpenUrl(String),
    OpenProjectLinks,
}

pub struct AzurePanel {
    open: bool,
    org: String,
    project: String,
    phase: Phase,
    source: Option<credential::Source>,
    token_input: String,
    token_error: Option<String>,
    query: String,
    selected: usize,
    generation: u64,
}

impl Default for AzurePanel {
    fn default() -> Self {
        Self {
            open: false,
            org: String::new(),
            project: String::new(),
            phase: Phase::NotConfigured,
            source: None,
            token_input: String::new(),
            token_error: None,
            query: String::new(),
            selected: 0,
            generation: 0,
        }
    }
}

impl AzurePanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, org: &str, project: &str) -> Task<Msg> {
        self.open = true;
        let changed = self.org != org.trim() || self.project != project.trim();
        self.org = org.trim().to_string();
        self.project = project.trim().to_string();
        self.token_input.clear();
        self.token_error = None;
        if self.org.is_empty() || self.project.is_empty() {
            self.phase = Phase::NotConfigured;
            return Task::none();
        }
        // O sprint já carregado do mesmo projeto aparece na hora; a atualização vem por trás.
        if changed || !matches!(self.phase, Phase::Loaded(_)) {
            self.query.clear();
            self.selected = 0;
        }
        self.refresh()
    }

    pub fn close(&mut self) {
        self.open = false;
        self.token_input.clear();
        self.generation += 1;
    }

    fn refresh(&mut self) -> Task<Msg> {
        self.source = credential::source(&self.org);
        if self.source.is_none() {
            self.phase = Phase::NeedToken;
            return text_input::focus(text_input::Id::new(TOKEN_ID));
        }
        if !matches!(self.phase, Phase::Loaded(_)) {
            self.phase = Phase::Loading;
        }
        self.generation += 1;
        let gen = self.generation;
        let (org, project) = (self.org.clone(), self.project.clone());
        Task::batch([
            text_input::focus(text_input::Id::new(SEARCH_ID)),
            Task::perform(
                run_blocking(move || fetch_sprint(&org, &project)),
                move |res| {
                    Msg::Loaded(
                        gen,
                        res.unwrap_or_else(|| {
                            Err(FetchError::Other(
                                tr("A busca foi interrompida.").to_string(),
                            ))
                        }),
                    )
                },
            ),
        ])
    }

    fn visible(&self) -> Vec<&WorkItem> {
        let Phase::Loaded(sprint) = &self.phase else {
            return Vec::new();
        };
        filter_items(&sprint.items, &self.query)
    }

    pub fn update(&mut self, msg: Msg) -> (Outcome, Task<Msg>) {
        match msg {
            Msg::Query(q) => {
                self.query = q;
                self.selected = 0;
            }
            Msg::TokenInput(t) => {
                self.token_input = t;
                self.token_error = None;
            }
            Msg::SaveToken => {
                let token = std::mem::take(&mut self.token_input);
                if token.trim().is_empty() {
                    return (Outcome::None, Task::none());
                }
                match credential::save(&self.org, &token) {
                    Ok(()) => {
                        self.phase = Phase::Loading;
                        return (Outcome::None, self.refresh());
                    }
                    Err(e) => self.token_error = Some(e),
                }
            }
            Msg::ForgetToken => match credential::forget(&self.org) {
                Ok(()) => {
                    self.phase = Phase::Loading;
                    return (Outcome::None, self.refresh());
                }
                Err(e) => {
                    self.phase = Phase::Failed {
                        message: e,
                        unauthorized: false,
                    }
                }
            },
            Msg::Refresh => return (Outcome::None, self.refresh()),
            Msg::Loaded(gen, res) => {
                if gen == self.generation {
                    self.phase = match res {
                        Ok(sprint) => Phase::Loaded(sprint),
                        Err(FetchError::NoToken) => Phase::NeedToken,
                        Err(FetchError::Unauthorized(message)) => Phase::Failed {
                            message,
                            unauthorized: true,
                        },
                        Err(FetchError::Other(message)) => Phase::Failed {
                            message,
                            unauthorized: false,
                        },
                    };
                    let len = self.visible().len();
                    self.selected = self.selected.min(len.saturating_sub(1));
                    if matches!(self.phase, Phase::Loaded(_)) && self.open {
                        // O campo de filtro só existe depois que a lista chega.
                        return (
                            Outcome::None,
                            text_input::focus(text_input::Id::new(SEARCH_ID)),
                        );
                    }
                }
            }
            Msg::Move(delta) => {
                let len = self.visible().len();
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
            Msg::OpenProjectLinks => {
                self.close();
                return (Outcome::OpenProjectLinks, Task::none());
            }
            Msg::Close => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            Msg::Noop => {}
        }
        (Outcome::None, Task::none())
    }

    fn accept(&mut self) -> Outcome {
        let Some(id) = self.visible().get(self.selected).map(|item| item.id) else {
            return Outcome::None;
        };
        let url = azure_boards::work_item_web_url(&self.org, &self.project, id);
        self.close();
        Outcome::OpenUrl(url)
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let (title, subtitle) = match &self.phase {
            Phase::Loaded(Sprint {
                iteration: Some(it),
                ..
            }) => (
                it.name.clone(),
                match sprint_range_label(it.start.as_deref(), it.finish.as_deref()) {
                    Some(range) => format!("{range} · {}/{}", self.org, self.project),
                    None => format!("{}/{}", self.org, self.project),
                },
            ),
            _ if !self.org.is_empty() => (
                "Azure DevOps".to_string(),
                format!("{}/{}", self.org, self.project),
            ),
            _ => ("Azure DevOps".to_string(), String::new()),
        };
        let loading = matches!(self.phase, Phase::Loading);
        let header = row![
            icons::icon(Icon::Blocks, 16.0, tokens.text_secondary),
            text(title)
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            text(subtitle)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
            horizontal_space(),
            button(icons::icon(Icon::Refresh, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe(
                    (!loading && !matches!(self.phase, Phase::NotConfigured))
                        .then_some(Msg::Refresh)
                ),
            button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let body: Element<'_, Msg> = match &self.phase {
            Phase::NotConfigured => message_block(
                tr("Projeto do Azure DevOps não configurado"),
                tr("Informe a organização e o projeto deste workspace em Links do projeto."),
                Some((tr("Abrir Links do projeto"), Msg::OpenProjectLinks)),
                tokens,
            ),
            Phase::NeedToken => self.view_token_form(tokens),
            Phase::Loading => message_block(tr("Carregando o sprint atual..."), "", None, tokens),
            Phase::Failed {
                message,
                unauthorized,
            } => {
                let mut col = column![message_block(
                    tr("Não foi possível carregar o sprint"),
                    message,
                    Some((tr("Tentar de novo"), Msg::Refresh)),
                    tokens,
                )];
                if *unauthorized && self.source == Some(credential::Source::Stored) {
                    col = col.push(
                        container(
                            button(text(tr("Trocar token")).size(12))
                                .padding([4, 10])
                                .style(theme::secondary_button)
                                .on_press(Msg::ForgetToken),
                        )
                        .center_x(Length::Fill),
                    );
                }
                col.into()
            }
            Phase::Loaded(Sprint {
                iteration: None, ..
            }) => message_block(
                tr("Nenhum sprint em andamento"),
                tr("O time padrão do projeto não tem uma iteração com a data de hoje."),
                None,
                tokens,
            ),
            Phase::Loaded(sprint) => self.view_list(sprint, tokens, mono),
        };

        let source_label = match self.source {
            Some(credential::Source::Stored) => tr("Token no Gerenciador de Credenciais"),
            Some(credential::Source::Env) => tr("Token da variável AZURE_DEVOPS_EXT_PAT"),
            None => "",
        };
        let mut footer = row![
            text(tr("↑↓: Navegar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Enter: Abrir no navegador"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Esc: Fechar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            text(source_label)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
        ]
        .spacing(14)
        .align_y(Alignment::Center);
        if self.source == Some(credential::Source::Stored) {
            footer = footer.push(
                button(text(tr("Esquecer")).size(11))
                    .padding([2, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Msg::ForgetToken),
            );
        }

        container(
            column![
                header,
                horizontal_rule(1).style(theme::hairline_rule),
                body,
                horizontal_rule(1).style(theme::hairline_rule),
                footer,
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fixed(760.0))
        .max_height(560.0)
        .style(theme::palette_card)
        .into()
    }

    fn view_token_form(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let mut col = Column::new().spacing(10).padding([10, 6]);
        col = col.push(
            text(tr("Conecte um token de acesso pessoal (PAT)"))
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
        );
        if credential::store_available() {
            col = col
                .push(
                    text(trf(
                        "Gere um PAT em dev.azure.com/{org} com permissão de leitura em Work Items. Ele fica só no Gerenciador de Credenciais do Windows, nunca em arquivo.",
                        &[("org", &self.org)],
                    ))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary),
                )
                .push(
                    row![
                        text_input(tr("Cole o PAT aqui"), &self.token_input)
                            .id(text_input::Id::new(TOKEN_ID))
                            .secure(true)
                            .on_input(Msg::TokenInput)
                            .on_submit(Msg::SaveToken)
                            .font(tokens.font_regular())
                            .padding([8, 10])
                            .size(13)
                            .style(theme::command_input_style),
                        button(text(tr("Salvar")).size(12).font(tokens.font_medium()))
                            .padding([7, 12])
                            .style(theme::primary_button)
                            .on_press_maybe(
                                (!self.token_input.trim().is_empty()).then_some(Msg::SaveToken)
                            ),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
        } else {
            col = col.push(
                text(trf(
                    "Neste sistema o Orbit não guarda o token. Defina {var} no ambiente antes de abrir o Orbit, com um PAT de leitura em Work Items.",
                    &[("var", &credential::ENV_VAR)],
                ))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            );
        }
        if let Some(err) = &self.token_error {
            col = col.push(text(err).size(12).color(tokens.warning));
        }
        col.into()
    }

    fn view_list<'a>(
        &'a self,
        sprint: &'a Sprint,
        tokens: ThemeTokens,
        mono: Font,
    ) -> Element<'a, Msg> {
        let search = row![
            icons::icon(Icon::Search, 13.0, tokens.text_muted),
            text_input(
                tr("Filtrar por título, #id, pessoa ou estado..."),
                &self.query
            )
            .id(text_input::Id::new(SEARCH_ID))
            .on_input(Msg::Query)
            .on_submit(Msg::Accept)
            .font(tokens.font_regular())
            .padding([7, 10])
            .size(13)
            .style(theme::command_input_style),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let visible = filter_items(&sprint.items, &self.query);
        let mut list = Column::new().spacing(2);
        if sprint.items.is_empty() {
            list = list.push(message_block(
                tr("Sprint sem itens"),
                tr("Nenhum work item está nesta iteração."),
                None,
                tokens,
            ));
        } else if visible.is_empty() {
            list = list.push(message_block(
                tr("Nada encontrado"),
                tr("Tente outras palavras."),
                None,
                tokens,
            ));
        }
        let mut current_group = None;
        for (idx, item) in visible.iter().enumerate() {
            let group = StateGroup::of(&item.state);
            if current_group != Some(group) {
                current_group = Some(group);
                let count = visible
                    .iter()
                    .filter(|i| StateGroup::of(&i.state) == group)
                    .count();
                list = list.push(
                    container(
                        text(format!("{} · {count}", tr(group.label())))
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                    )
                    .padding([6, 4]),
                );
            }
            let dot = container(Space::new(8, 8))
                .style(theme::status_badge(kind_color(&item.kind, tokens)));
            let mut line = row![
                dot,
                text(format!("#{}", item.id))
                    .size(12)
                    .font(mono)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
                container(
                    text(item.title.as_str())
                        .size(13)
                        .font(tokens.font_regular())
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if let Some(who) = &item.assigned_to {
                line = line.push(
                    text(who.as_str())
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                );
            }
            line = line.push(
                container(
                    text(item.state.as_str())
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary)
                        .wrapping(Wrapping::None),
                )
                .padding([2, 8])
                .style(theme::shortcut_badge),
            );
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::palette_item_button(idx == self.selected))
                    .on_press(Msg::Pick(idx)),
            );
        }
        column![
            search,
            scrollable(list)
                .height(Length::Shrink)
                .width(Length::Fill)
                .style(theme::subtle_scrollbar),
        ]
        .spacing(10)
        .into()
    }
}

fn kind_color(kind: &str, tokens: ThemeTokens) -> iced::Color {
    match kind.to_ascii_lowercase().as_str() {
        "bug" | "issue" | "impediment" => tokens.danger,
        "task" => tokens.accent,
        "user story" | "product backlog item" | "requirement" => tokens.success,
        "feature" | "epic" => tokens.warning,
        _ => tokens.text_muted,
    }
}

fn message_block<'a>(
    title: &'a str,
    hint: &'a str,
    action: Option<(&'a str, Msg)>,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let mut col = column![text(title)
        .size(13)
        .font(tokens.font_medium())
        .color(tokens.text_secondary)]
    .spacing(6)
    .align_x(Alignment::Center);
    if !hint.is_empty() {
        col = col.push(
            text(hint)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
    }
    if let Some((label, msg)) = action {
        col = col.push(
            button(text(label).size(12))
                .padding([4, 10])
                .style(theme::secondary_button)
                .on_press(msg),
        );
    }
    container(col)
        .padding([22, 16])
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into()
}

/// Filtra por título, `#id`, pessoa ou estado, sem diferenciar maiúsculas e acentos.
pub fn filter_items<'a>(items: &'a [WorkItem], query: &str) -> Vec<&'a WorkItem> {
    let q = fold(query.trim().trim_start_matches('#'));
    if q.is_empty() {
        return items.iter().collect();
    }
    items
        .iter()
        .filter(|it| {
            it.id.to_string().starts_with(&q)
                || fold(&it.title).contains(&q)
                || fold(&it.state).contains(&q)
                || fold(&it.kind).contains(&q)
                || it
                    .assigned_to
                    .as_deref()
                    .is_some_and(|a| fold(a).contains(&q))
        })
        .collect()
}

fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// "1 a 14 de dez", "28 de nov a 11 de dez" ou `None` sem datas, no idioma da interface.
pub fn sprint_range_label(start: Option<&str>, finish: Option<&str>) -> Option<String> {
    sprint_range_label_in(crate::i18n::language(), start, finish)
}

/// Em inglês: "Dec 1 to 14", "Nov 28 to Dec 11".
fn sprint_range_label_in(
    language: crate::i18n::Language,
    start: Option<&str>,
    finish: Option<&str>,
) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez",
    ];
    const MONTHS_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parse = |s: &str| -> Option<(u32, usize)> {
        let mut parts = s.split('-');
        let _year = parts.next()?;
        let month: usize = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        (1..=12).contains(&month).then_some((day, month - 1))
    };
    let (sd, sm) = parse(start?)?;
    let (fd, fm) = parse(finish?)?;
    Some(match language {
        crate::i18n::Language::English if sm == fm => format!("{} {sd} to {fd}", MONTHS_EN[fm]),
        crate::i18n::Language::English => {
            format!("{} {sd} to {} {fd}", MONTHS_EN[sm], MONTHS_EN[fm])
        }
        _ if sm == fm => format!("{sd} a {fd} de {}", MONTHS[fm]),
        _ => format!("{sd} de {} a {fd} de {}", MONTHS[sm], MONTHS[fm]),
    })
}

pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::ArrowUp) => Some(Msg::Move(-1)),
        Key::Named(Named::ArrowDown) => Some(Msg::Move(1)),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Accept),
        _ => None,
    }
}

async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-azure".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, title: &str, state: &str, who: Option<&str>) -> WorkItem {
        WorkItem {
            id,
            title: title.into(),
            state: state.into(),
            kind: "Task".into(),
            assigned_to: who.map(Into::into),
        }
    }

    fn loaded(items: Vec<WorkItem>) -> AzurePanel {
        let mut p = AzurePanel {
            open: true,
            org: "acme".into(),
            project: "Meu Projeto".into(),
            ..Default::default()
        };
        p.generation = 3;
        let _ = p.update(Msg::Loaded(
            3,
            Ok(Sprint {
                iteration: None,
                items,
            }),
        ));
        p
    }

    #[test]
    fn filters_by_id_title_person_and_accents() {
        let items = vec![
            item(101, "Configuração do login", "Active", Some("Ana Lima")),
            item(202, "Corrigir build", "New", None),
        ];
        assert_eq!(filter_items(&items, "").len(), 2);
        assert_eq!(filter_items(&items, "#20")[0].id, 202);
        assert_eq!(filter_items(&items, "configuracao")[0].id, 101);
        assert_eq!(filter_items(&items, "ana")[0].id, 101);
        assert_eq!(filter_items(&items, "new")[0].id, 202);
        assert!(filter_items(&items, "deploy").is_empty());
    }

    #[test]
    fn accept_opens_work_item_and_stale_results_are_ignored() {
        let mut p = loaded(vec![item(7, "A", "New", None), item(8, "B", "New", None)]);
        let _ = p.update(Msg::Move(1));
        let (out, _) = p.update(Msg::Accept);
        assert_eq!(
            out,
            Outcome::OpenUrl("https://dev.azure.com/acme/Meu%20Projeto/_workitems/edit/8".into())
        );
        assert!(!p.is_open());
        let gen = p.generation;
        let _ = p.update(Msg::Loaded(gen - 1, Err(FetchError::NoToken)));
        assert!(matches!(p.phase, Phase::Loaded(_)));
        let _ = p.update(Msg::Loaded(gen, Err(FetchError::Unauthorized("x".into()))));
        assert!(matches!(
            p.phase,
            Phase::Failed {
                unauthorized: true,
                ..
            }
        ));
    }

    #[test]
    fn open_without_project_asks_for_configuration() {
        let mut p = AzurePanel::default();
        let _ = p.open("", "proj");
        assert!(p.is_open());
        assert_eq!(p.phase, Phase::NotConfigured);
        let (out, _) = p.update(Msg::OpenProjectLinks);
        assert_eq!(out, Outcome::OpenProjectLinks);
        assert!(!p.is_open());
    }

    #[test]
    fn range_labels() {
        assert_eq!(
            sprint_range_label(Some("2026-12-01"), Some("2026-12-14")).as_deref(),
            Some("1 a 14 de dez")
        );
        assert_eq!(
            sprint_range_label(Some("2026-11-28"), Some("2026-12-11")).as_deref(),
            Some("28 de nov a 11 de dez")
        );
        assert_eq!(sprint_range_label(None, Some("2026-12-11")), None);
        assert_eq!(credential::target(" Acme "), "Orbit:AzureDevOps:acme");
    }

    #[test]
    fn sprint_range_in_english() {
        use crate::i18n::Language;
        assert_eq!(
            sprint_range_label_in(Language::English, Some("2026-12-01"), Some("2026-12-14")),
            Some("Dec 1 to 14".to_string())
        );
        assert_eq!(
            sprint_range_label_in(Language::English, Some("2026-11-28"), Some("2026-12-11")),
            Some("Nov 28 to Dec 11".to_string())
        );
        assert_eq!(
            sprint_range_label_in(Language::Portuguese, Some("2026-11-28"), Some("2026-12-11")),
            Some("28 de nov a 11 de dez".to_string())
        );
        assert_eq!(
            sprint_range_label_in(Language::English, None, Some("2026-12-11")),
            None
        );
    }

    #[test]
    fn state_group_labels_have_english() {
        for group in [
            StateGroup::ToDo,
            StateGroup::Doing,
            StateGroup::Review,
            StateGroup::Done,
            StateGroup::Other,
        ] {
            assert!(
                crate::i18n::has_english(group.label()),
                "{:?}",
                group.label()
            );
        }
    }
}
