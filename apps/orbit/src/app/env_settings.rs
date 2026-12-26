//! Configurações > Agentes > Variáveis de ambiente: perfis nomeados (ex.: Microsoft Foundry)
//! que entram nos terminais e agentes abertos depois da troca. Segredos vão para o cofre do
//! sistema ([`crate::env_secrets`]); o `config.toml` guarda só os nomes.

use super::*;
use crate::env_secrets::EnvSecrets;
use iced::widget::{column, row};
use orbit_core::env_profiles::{self, EnvProfile, EnvVar};

#[derive(Debug, Clone)]
pub(crate) enum EnvSettingsMsg {
    Activate(EnvChoice),
    Project(ProjectEnvChoice),
    New,
    Foundry,
    Edit(usize),
    Remove(usize),
    Name(String),
    Key(usize, String),
    Value(usize, String),
    ToggleSecret(usize),
    AddRow,
    RemoveRow(usize),
    Save,
    Cancel,
}

/// Item do seletor "Ambiente ativo": `None` é o padrão, sem variáveis extras.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EnvChoice(pub Option<String>);

impl std::fmt::Display for EnvChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(name) => f.write_str(name),
            None => f.write_str(tr("Padrão (sem variáveis extras)")),
        }
    }
}

/// Item do seletor do projeto, como em [`orbit_core::Workspace::env_profile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectEnvChoice(pub Option<String>);

impl std::fmt::Display for ProjectEnvChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.as_deref() {
            None => f.write_str(tr("Usar o perfil ativo")),
            Some(env_profiles::NO_PROFILE) => f.write_str(tr("Não usar perfil")),
            Some(name) => f.write_str(name),
        }
    }
}

/// Linha do editor, como digitada. Num segredo, `value` só tem algo se for um valor novo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EnvRow {
    pub key: String,
    pub value: String,
    pub secret: bool,
    /// Já existe um valor guardado no cofre para este segredo.
    pub stored: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EnvForm {
    /// O editor está aberto.
    pub open: bool,
    /// Índice do perfil em edição; `None` cria um novo.
    pub editing: Option<usize>,
    pub name: String,
    pub rows: Vec<EnvRow>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

impl EnvForm {
    fn from_profile(index: Option<usize>, profile: &EnvProfile, secrets: &EnvSecrets) -> Self {
        let rows = profile
            .vars
            .iter()
            .map(|v| EnvRow {
                key: v.key.clone(),
                value: if v.secret {
                    String::new()
                } else {
                    v.value.clone()
                },
                secret: v.secret,
                stored: v.secret
                    && index.is_some()
                    && secrets.has(&env_profiles::secret_id(&profile.name, &v.key)),
            })
            .collect();
        Self {
            open: true,
            editing: index,
            name: profile.name.clone(),
            rows,
            error: None,
            notice: None,
        }
    }
}

/// Perfil pronto para salvar e os segredos novos (chave, valor) digitados no formulário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormResult {
    pub profile: EnvProfile,
    pub new_secrets: Vec<(String, String)>,
}

/// Valida o formulário. Linhas totalmente vazias são ignoradas.
pub(crate) fn form_to_profile(
    form: &EnvForm,
    existing: &[EnvProfile],
) -> Result<FormResult, String> {
    let name = form.name.trim();
    if name.is_empty() {
        return Err(tr("Dê um nome ao perfil").to_string());
    }
    let duplicate = existing
        .iter()
        .enumerate()
        .any(|(i, p)| Some(i) != form.editing && p.name.trim().eq_ignore_ascii_case(name));
    if duplicate {
        return Err(trf(
            "Já existe um perfil chamado \"{name}\"",
            &[("name", &name)],
        ));
    }
    let mut vars: Vec<EnvVar> = Vec::new();
    let mut new_secrets = Vec::new();
    for row in &form.rows {
        let key = row.key.trim();
        if key.is_empty() && row.value.is_empty() {
            continue;
        }
        if !env_profiles::is_valid_key(key) {
            return Err(trf(
                "Nome de variável inválido: \"{key}\". Use letras, números e _, sem começar com número.",
                &[("key", &key)],
            ));
        }
        if env_profiles::is_reserved_key(key) {
            return Err(trf(
                "{key} é definida pelo próprio Orbit e não pode ser trocada.",
                &[("key", &key)],
            ));
        }
        if vars.iter().any(|v| v.key.eq_ignore_ascii_case(key)) {
            return Err(trf("{key} aparece duas vezes", &[("key", &key)]));
        }
        if row.secret && !row.value.is_empty() {
            new_secrets.push((key.to_string(), row.value.trim().to_string()));
        }
        vars.push(EnvVar {
            key: key.to_string(),
            value: if row.secret {
                String::new()
            } else {
                row.value.clone()
            },
            secret: row.secret,
        });
    }
    Ok(FormResult {
        profile: EnvProfile {
            name: name.to_string(),
            vars,
        },
        new_secrets,
    })
}

/// Nome livre para um perfil novo: `base`, `base 2`, `base 3`...
fn unique_name(base: &str, existing: &[EnvProfile]) -> String {
    let taken = |n: &str| existing.iter().any(|p| p.name.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| base.to_string())
}

impl OrbitApp {
    fn env_secrets(&self) -> EnvSecrets {
        EnvSecrets::new(self.storage.config_dir())
    }

    /// Variáveis que os terminais e agentes de `ws` recebem.
    pub(super) fn workspace_env(&self, ws: Option<&Workspace>) -> Vec<(String, String)> {
        self.config
            .environment
            .profile_for(ws.and_then(|w| w.env_profile.as_deref()))
            .and_then(|p| self.resolved_env.get(&p.name))
            .cloned()
            .unwrap_or_default()
    }

    /// A pasta do Claude que o perfil do projeto aponta, se aponta.
    pub(super) fn workspace_claude_dir(&self, ws: Option<&Workspace>) -> Option<PathBuf> {
        orbit_core::agent_resume::claude_dir_from_env(&self.workspace_env(ws))
    }

    /// [`Self::workspace_env`] do projeto da sessão `sid`.
    pub(super) fn session_env(&self, sid: SessionId) -> Vec<(String, String)> {
        self.workspace_env(self.workspaces.iter().find(|w| w.session(sid).is_some()))
    }

    /// Lê os perfis em uso, o ativo e os dos projetos (segredos do cofre), para as próximas
    /// sessões. Devolve um aviso quando falta algum segredo.
    pub(super) fn apply_env_profile(&mut self) -> Option<String> {
        let env = &self.config.environment;
        let names: Vec<String> = env.profiles.iter().map(|p| p.name.clone()).collect();
        self.palette.set_env_profiles(&names, env.active.as_deref());
        let mut in_use: Vec<&EnvProfile> = Vec::new();
        let choices = self.workspaces.iter().map(|w| w.env_profile.as_deref());
        for profile in std::iter::once(None)
            .chain(choices)
            .filter_map(|choice| env.profile_for(choice))
        {
            if !in_use.iter().any(|p| p.name == profile.name) {
                in_use.push(profile);
            }
        }
        let secrets = self.env_secrets();
        let mut resolved_env = HashMap::new();
        let mut warnings = Vec::new();
        for profile in in_use {
            let resolved = env_profiles::resolve(profile, |id| secrets.read(id));
            if !resolved.missing_secrets.is_empty() {
                warnings.push(trf(
                    "Perfil {name}: sem valor guardado para {keys}. Edite o perfil e digite de novo.",
                    &[
                        ("name", &profile.name),
                        ("keys", &resolved.missing_secrets.join(", ")),
                    ],
                ));
            }
            resolved_env.insert(profile.name.clone(), resolved.vars);
        }
        self.resolved_env = resolved_env;
        self.api_remember_secrets();
        (!warnings.is_empty()).then(|| warnings.join(" "))
    }

    /// Troca a escolha dos projetos que usam o perfil `from` (renomeado ou removido).
    fn move_projects_env(&mut self, from: &str, to: Option<&str>) {
        let mut changed = false;
        for ws in &mut self.workspaces {
            if ws
                .env_profile
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(from))
            {
                ws.env_profile = to.map(str::to_string);
                changed = true;
            }
        }
        if changed {
            self.persist_state();
        }
    }

    /// Troca o perfil ativo (seletor ou paleta).
    pub(super) fn activate_env_profile(&mut self, name: Option<String>) -> String {
        self.config.environment.active = name
            .as_deref()
            .and_then(|n| self.config.environment.find(n))
            .map(|p| p.name.clone());
        self.persist_config();
        let warning = self.apply_env_profile();
        let base = match &self.config.environment.active {
            Some(name) => trf(
                "Perfil {name} ativo nos terminais e agentes abertos a partir de agora.",
                &[("name", name)],
            ),
            None => tr("Sem perfil: terminais e agentes novos usam só as variáveis do sistema.")
                .to_string(),
        };
        match warning {
            Some(w) => format!("{base} {w}"),
            None => base,
        }
    }

    pub(super) fn handle_env_settings(&mut self, msg: EnvSettingsMsg) -> Task<Message> {
        match msg {
            EnvSettingsMsg::Activate(EnvChoice(name)) => {
                let notice = self.activate_env_profile(name);
                self.env_form.notice = Some(notice);
                self.env_form.error = None;
            }
            EnvSettingsMsg::Project(ProjectEnvChoice(choice)) => {
                if let Some(ws) = self.active_workspace_mut() {
                    ws.env_profile = choice;
                    self.persist_state();
                    let mut notice =
                        tr("Vale para terminais e agentes abertos a partir de agora.").to_string();
                    if let Some(warning) = self.apply_env_profile() {
                        notice.push(' ');
                        notice.push_str(&warning);
                    }
                    self.env_form.notice = Some(notice);
                    self.env_form.error = None;
                }
            }
            EnvSettingsMsg::New => {
                let name = unique_name(tr("Novo perfil"), &self.config.environment.profiles);
                self.env_form = EnvForm {
                    open: true,
                    name,
                    rows: vec![EnvRow::default()],
                    ..EnvForm::default()
                };
            }
            EnvSettingsMsg::Foundry => {
                let name = unique_name("Microsoft Foundry", &self.config.environment.profiles);
                let template = env_profiles::foundry_template(&name);
                self.env_form = EnvForm::from_profile(None, &template, &self.env_secrets());
            }
            EnvSettingsMsg::Edit(i) => {
                if let Some(profile) = self.config.environment.profiles.get(i).cloned() {
                    self.env_form = EnvForm::from_profile(Some(i), &profile, &self.env_secrets());
                }
            }
            EnvSettingsMsg::Remove(i) => {
                if let Some(profile) = self.config.environment.profiles.get(i).cloned() {
                    let secrets = self.env_secrets();
                    for var in profile.vars.iter().filter(|v| v.secret) {
                        secrets.delete(&env_profiles::secret_id(&profile.name, &var.key));
                    }
                    self.config.environment.profiles.remove(i);
                    let was_active = self
                        .config
                        .environment
                        .active
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(&profile.name));
                    if was_active {
                        self.config.environment.active = None;
                    }
                    self.persist_config();
                    self.move_projects_env(&profile.name, None);
                    let _ = self.apply_env_profile();
                    self.env_form = EnvForm {
                        notice: Some(trf(
                            "Perfil {name} removido, com os segredos dele.",
                            &[("name", &profile.name)],
                        )),
                        ..EnvForm::default()
                    };
                }
            }
            EnvSettingsMsg::Name(v) => self.env_form.name = v,
            EnvSettingsMsg::Key(i, v) => {
                if let Some(row) = self.env_form.rows.get_mut(i) {
                    row.key = v;
                }
            }
            EnvSettingsMsg::Value(i, v) => {
                if let Some(row) = self.env_form.rows.get_mut(i) {
                    row.value = v;
                }
            }
            EnvSettingsMsg::ToggleSecret(i) => {
                if let Some(row) = self.env_form.rows.get_mut(i) {
                    row.secret = !row.secret;
                    if !row.secret && row.stored {
                        // O valor guardado não volta para a tela; digita-se de novo.
                        row.stored = false;
                    }
                }
            }
            EnvSettingsMsg::AddRow => self.env_form.rows.push(EnvRow::default()),
            EnvSettingsMsg::RemoveRow(i) => {
                if i < self.env_form.rows.len() {
                    self.env_form.rows.remove(i);
                }
            }
            EnvSettingsMsg::Save => self.save_env_form(),
            EnvSettingsMsg::Cancel => self.env_form = EnvForm::default(),
        }
        Task::none()
    }

    fn save_env_form(&mut self) {
        let form = self.env_form.clone();
        let result = match form_to_profile(&form, &self.config.environment.profiles) {
            Ok(r) => r,
            Err(err) => {
                self.env_form.error = Some(err);
                return;
            }
        };
        let secrets = self.env_secrets();
        let old = form
            .editing
            .and_then(|i| self.config.environment.profiles.get(i).cloned());
        let new_name = result.profile.name.clone();

        // Segredos que continuam: renomeia no cofre se o perfil mudou de nome.
        if let Some(old) = &old {
            for var in old.vars.iter().filter(|v| v.secret) {
                let still_secret = result
                    .profile
                    .vars
                    .iter()
                    .any(|v| v.secret && v.key.eq_ignore_ascii_case(&var.key));
                let old_id = env_profiles::secret_id(&old.name, &var.key);
                if still_secret {
                    let new_key = result
                        .profile
                        .vars
                        .iter()
                        .find(|v| v.key.eq_ignore_ascii_case(&var.key))
                        .map(|v| v.key.clone())
                        .unwrap_or_else(|| var.key.clone());
                    if let Err(err) =
                        secrets.rename(&old_id, &env_profiles::secret_id(&new_name, &new_key))
                    {
                        self.env_form.error = Some(err);
                        return;
                    }
                } else {
                    secrets.delete(&old_id);
                }
            }
        }
        let mut stored_in = None;
        for (key, value) in &result.new_secrets {
            match secrets.write(&env_profiles::secret_id(&new_name, key), value) {
                Ok(backend) => stored_in = Some(backend),
                Err(err) => {
                    self.env_form.error = Some(err);
                    return;
                }
            }
        }

        let env = &mut self.config.environment;
        let was_active = old.as_ref().is_some_and(|o| {
            env.active
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&o.name))
        });
        match form.editing {
            Some(i) if i < env.profiles.len() => env.profiles[i] = result.profile,
            _ => env.profiles.push(result.profile),
        }
        if was_active {
            env.active = Some(new_name.clone());
        }
        self.persist_config();
        if let Some(old) = &old {
            self.move_projects_env(&old.name, Some(&new_name));
        }
        let warning = self.apply_env_profile();
        let mut notice = trf("Perfil {name} salvo.", &[("name", &new_name)]);
        if let Some(backend) = stored_in {
            notice.push(' ');
            notice.push_str(&trf(
                "Segredos guardados no {place}.",
                &[("place", &backend.label())],
            ));
        }
        if was_active {
            notice.push(' ');
            notice.push_str(tr(
                "Vale para terminais e agentes abertos a partir de agora.",
            ));
        }
        if let Some(w) = warning {
            notice.push(' ');
            notice.push_str(&w);
        }
        self.env_form = EnvForm {
            notice: Some(notice),
            ..EnvForm::default()
        };
    }

    pub(super) fn view_env_settings(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let form = &self.env_form;
        let env = &self.config.environment;
        let msg = Message::EnvSettings;

        let mut choices = vec![EnvChoice(None)];
        choices.extend(env.profiles.iter().map(|p| EnvChoice(Some(p.name.clone()))));
        let selected = EnvChoice(env.active_profile().map(|p| p.name.clone()));
        let active_row = row![
            ui_text(tr("Perfil ativo"), tokens)
                .size(12)
                .color(tokens.text_secondary),
            pick_list(choices, Some(selected), |c| {
                Message::EnvSettings(EnvSettingsMsg::Activate(c))
            })
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fill)
            .style(theme::settings_pick_list)
            .menu_style(theme::settings_pick_menu),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let project_row = self.active_workspace().map(|ws| {
            let mut choices = vec![
                ProjectEnvChoice(None),
                ProjectEnvChoice(Some(env_profiles::NO_PROFILE.to_string())),
            ];
            choices.extend(
                env.profiles
                    .iter()
                    .map(|p| ProjectEnvChoice(Some(p.name.clone()))),
            );
            row![
                ui_text(trf("No projeto {name}", &[("name", &ws.name)]), tokens)
                    .size(12)
                    .color(tokens.text_secondary),
                pick_list(
                    choices,
                    Some(ProjectEnvChoice(ws.env_profile.clone())),
                    |c| Message::EnvSettings(EnvSettingsMsg::Project(c)),
                )
                .text_size(12)
                .padding([5, 8])
                .width(Length::Fill)
                .style(theme::settings_pick_list)
                .menu_style(theme::settings_pick_menu),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
        });

        let mut list = column![].spacing(4);
        for (i, profile) in env.profiles.iter().enumerate() {
            let active = env
                .active
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&profile.name));
            let editing = form.open && form.editing == Some(i);
            let count = profile.vars.len();
            let detail = if count == 1 {
                tr("1 variável").to_string()
            } else {
                trf("{count} variáveis", &[("count", &count)])
            };
            let mut entry = row![
                icons::icon(
                    Icon::FileConfig,
                    13.0,
                    if active {
                        tokens.accent
                    } else {
                        tokens.text_muted
                    }
                ),
                ui_text(profile.name.clone(), tokens)
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                ui_text(detail, tokens)
                    .size(11)
                    .color(tokens.text_muted)
                    .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if active {
                entry = entry.push(ui_text(tr("ativo"), tokens).size(11).color(tokens.accent));
            }
            entry = entry
                .push(
                    button(icons::icon(
                        Icon::Edit,
                        12.0,
                        if editing {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        },
                    ))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(msg(EnvSettingsMsg::Edit(i))),
                )
                .push(
                    button(icons::icon(Icon::Trash, 12.0, tokens.text_muted))
                        .padding([4, 6])
                        .style(theme::icon_ghost_button)
                        .on_press(msg(EnvSettingsMsg::Remove(i))),
                );
            list = list.push(
                container(entry)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(theme::shortcut_badge),
            );
        }

        let small_button = |label: &'static str, on: EnvSettingsMsg| {
            button(ui_text(tr(label), tokens).size(11))
                .padding([6, 10])
                .style(theme::secondary_button)
                .on_press(msg(on))
        };
        let actions = row![
            small_button("Novo perfil", EnvSettingsMsg::New),
            small_button("Modelo Microsoft Foundry", EnvSettingsMsg::Foundry),
        ]
        .spacing(6);

        let mut col = column![
            text(tr("VARIÁVEIS DE AMBIENTE"))
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            ui_text(
                tr("Perfis de variáveis que o Orbit põe nos terminais e agentes que abre, por cima das variáveis do sistema. Troque de perfil aqui ou na paleta (Ambiente: ...); quem já está aberto continua como estava."),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
            active_row,
        ]
        .push_maybe(project_row)
        .push(list)
        .push(actions)
        .spacing(8);

        if form.open {
            col = col.push(self.view_env_editor());
        }
        if let Some(err) = &form.error {
            col = col.push(ui_text(err.clone(), tokens).size(11).color(tokens.warning));
        }
        if let Some(notice) = &form.notice {
            col = col.push(
                ui_text(notice.clone(), tokens)
                    .size(11)
                    .color(tokens.text_secondary),
            );
        }

        container(col)
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card)
            .into()
    }

    fn view_env_editor(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let form = &self.env_form;
        let msg = Message::EnvSettings;
        let mono = iced::Font::with_name("JetBrains Mono");

        let name_row = row![
            ui_text(tr("Nome"), tokens)
                .size(12)
                .color(tokens.text_secondary),
            text_input(tr("Nome do perfil"), &form.name)
                .on_input(move |v| msg(EnvSettingsMsg::Name(v)))
                .on_submit(msg(EnvSettingsMsg::Save))
                .font(tokens.font_regular())
                .padding([7, 10])
                .size(13)
                .style(theme::command_input_style),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut rows = column![].spacing(6);
        for (i, r) in form.rows.iter().enumerate() {
            let placeholder = if r.secret && r.stored {
                tr("•••••••• guardado (digite para trocar)")
            } else if r.secret {
                tr("valor secreto")
            } else {
                tr("valor")
            };
            let value = text_input(placeholder, &r.value)
                .on_input(move |v| msg(EnvSettingsMsg::Value(i, v)))
                .on_submit(msg(EnvSettingsMsg::Save))
                .secure(r.secret)
                .font(mono)
                .padding([7, 10])
                .size(12)
                .style(theme::command_input_style)
                .width(Length::FillPortion(5));
            let line = row![
                text_input(tr("NOME_DA_VARIAVEL"), &r.key)
                    .on_input(move |v| msg(EnvSettingsMsg::Key(i, v)))
                    .on_submit(msg(EnvSettingsMsg::Save))
                    .font(mono)
                    .padding([7, 10])
                    .size(12)
                    .style(theme::command_input_style)
                    .width(Length::FillPortion(4)),
                value,
                button(ui_text(tr("Segredo"), tokens).size(11))
                    .padding([6, 8])
                    .style(theme::choice_button(r.secret))
                    .on_press(msg(EnvSettingsMsg::ToggleSecret(i))),
                button(icons::icon(Icon::Trash, 12.0, tokens.text_muted))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(msg(EnvSettingsMsg::RemoveRow(i))),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            rows = rows.push(line);
        }

        let buttons = row![
            button(
                row![
                    icons::icon(Icon::Plus, 12.0, tokens.text_secondary),
                    ui_text(tr("Variável"), tokens).size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::secondary_button)
            .on_press(msg(EnvSettingsMsg::AddRow)),
            horizontal_space(),
            button(ui_text(tr("Cancelar"), tokens).size(11))
                .padding([6, 10])
                .style(theme::icon_ghost_button)
                .on_press(msg(EnvSettingsMsg::Cancel)),
            button(ui_text(tr("Salvar"), tokens).size(11))
                .padding([6, 10])
                .style(theme::primary_button)
                .on_press(msg(EnvSettingsMsg::Save)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let place = self.env_secrets().preferred().label();
        let mut col = column![
            name_row,
            rows,
            buttons,
            ui_text(
                trf(
                    "Valores marcados como Segredo ficam no {place}, nunca no config.toml, e não aparecem de novo na tela. Variáveis sem valor não são exportadas.",
                    &[("place", &place)],
                ),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(8);

        let mentions_foundry = form.rows.iter().any(|r| {
            let k = r.key.trim().to_ascii_uppercase();
            k.starts_with("ANTHROPIC_FOUNDRY") || k == "CLAUDE_CODE_USE_FOUNDRY"
        });
        if mentions_foundry {
            col = col.push(
                ui_text(
                    tr("Foundry: ANTHROPIC_FOUNDRY_RESOURCE é só o nome do recurso (ex.: meu-recurso); para o endereço completo use ANTHROPIC_FOUNDRY_BASE_URL. Os modelos são os nomes das implantações. Sem chave, o Claude Code usa o login do az (Entra ID)."),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
            );
            let draft = EnvProfile {
                name: String::new(),
                vars: form
                    .rows
                    .iter()
                    .map(|r| EnvVar {
                        key: r.key.trim().to_string(),
                        value: r.value.trim().to_string(),
                        secret: r.secret,
                    })
                    .collect(),
            };
            if draft.foundry_resource_looks_like_url() {
                col = col.push(
                    ui_text(
                        tr("ANTHROPIC_FOUNDRY_RESOURCE parece um endereço; o Claude Code recusa. Use só o nome do recurso."),
                        tokens,
                    )
                    .size(11)
                    .color(tokens.warning),
                );
            }
        }

        container(col)
            .padding(10)
            .width(Length::Fill)
            .style(theme::shortcut_badge)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, value: &str, secret: bool) -> EnvRow {
        EnvRow {
            key: key.into(),
            value: value.into(),
            secret,
            stored: false,
        }
    }

    fn form(name: &str, rows: Vec<EnvRow>) -> EnvForm {
        EnvForm {
            open: true,
            name: name.into(),
            rows,
            ..EnvForm::default()
        }
    }

    #[test]
    fn form_keeps_secret_values_out_of_the_profile() {
        let f = form(
            " Foundry ",
            vec![
                row("CLAUDE_CODE_USE_FOUNDRY", "1", false),
                row("ANTHROPIC_FOUNDRY_API_KEY", " abc ", true),
                row("ANTHROPIC_FOUNDRY_RESOURCE", "", false),
                row("", "", false),
            ],
        );
        let r = form_to_profile(&f, &[]).unwrap();
        assert_eq!(r.profile.name, "Foundry");
        assert_eq!(r.profile.vars.len(), 3);
        assert!(r
            .profile
            .vars
            .iter()
            .all(|v| !v.secret || v.value.is_empty()));
        assert_eq!(
            r.new_secrets,
            vec![("ANTHROPIC_FOUNDRY_API_KEY".to_string(), "abc".to_string())]
        );
    }

    #[test]
    fn form_rejects_bad_names_and_duplicates() {
        assert!(form_to_profile(&form(" ", vec![]), &[]).is_err());
        assert!(form_to_profile(&form("x", vec![row("1A", "v", false)]), &[]).is_err());
        assert!(form_to_profile(&form("x", vec![row("TERM", "v", false)]), &[]).is_err());
        assert!(form_to_profile(
            &form("x", vec![row("A", "1", false), row("a", "2", false)]),
            &[]
        )
        .is_err());
        let existing = vec![EnvProfile {
            name: "Foundry".into(),
            vars: vec![],
        }];
        assert!(form_to_profile(&form("foundry", vec![]), &existing).is_err());
        let mut editing = form("foundry", vec![]);
        editing.editing = Some(0);
        assert!(form_to_profile(&editing, &existing).is_ok());
    }

    #[test]
    fn unique_names_get_a_number() {
        let existing = vec![EnvProfile {
            name: "Microsoft Foundry".into(),
            vars: vec![],
        }];
        assert_eq!(unique_name("Novo", &existing), "Novo");
        assert_eq!(
            unique_name("Microsoft Foundry", &existing),
            "Microsoft Foundry 2"
        );
    }

    #[test]
    fn default_choice_has_a_label() {
        assert!(!EnvChoice(None).to_string().is_empty());
        assert_eq!(EnvChoice(Some("F".into())).to_string(), "F");
    }
}
