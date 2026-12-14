//! Configurações > Terminal > Conexões SSH: cadastrar, editar e remover as conexões
//! salvas em `config.toml` (`[[ssh_hosts]]`). Senha nunca é pedida nem guardada.

use super::*;
use iced::widget::{column, row};
use orbit_core::ssh::SavedSshHost;

#[derive(Debug, Clone)]
pub(crate) enum SshSettingsMsg {
    Name(String),
    Host(String),
    User(String),
    Port(String),
    Identity(String),
    PickIdentity,
    IdentityPicked(Option<PathBuf>),
    Save,
    Edit(usize),
    Remove(usize),
    Cancel,
}

/// Campos do formulário, como texto digitado.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SshForm {
    /// Índice da conexão em edição; `None` cadastra uma nova.
    pub editing: Option<usize>,
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: String,
    pub identity: String,
    pub error: Option<String>,
}

impl SshForm {
    fn from_host(index: usize, host: &SavedSshHost) -> Self {
        Self {
            editing: Some(index),
            name: host.name.clone(),
            host: host.host.clone(),
            user: host.user.clone().unwrap_or_default(),
            port: host.port.map(|p| p.to_string()).unwrap_or_default(),
            identity: host.identity_file.clone().unwrap_or_default(),
            error: None,
        }
    }

    fn is_blank(&self) -> bool {
        self.editing.is_none()
            && [
                &self.name,
                &self.host,
                &self.user,
                &self.port,
                &self.identity,
            ]
            .iter()
            .all(|v| v.trim().is_empty())
    }
}

/// Valida o formulário e devolve a conexão pronta para salvar.
pub(crate) fn form_to_host(
    form: &SshForm,
    existing: &[SavedSshHost],
) -> Result<SavedSshHost, String> {
    if form.host.trim().is_empty() {
        return Err(tr("Informe o endereço do servidor").to_string());
    }
    let port = match form.port.trim() {
        "" => None,
        raw => match raw.parse::<u16>() {
            Ok(p) if p > 0 => Some(p),
            _ => return Err(tr("A porta precisa ser um número de 1 a 65535").to_string()),
        },
    };
    let host = SavedSshHost {
        name: form.name.clone(),
        host: form.host.clone(),
        user: Some(form.user.clone()),
        port,
        identity_file: Some(form.identity.clone()),
    }
    .sanitized()
    .ok_or_else(|| tr("Endereço ou usuário com espaços ou caracteres inválidos").to_string())?;

    let duplicate = existing.iter().enumerate().any(|(i, h)| {
        Some(i) != form.editing && h.name.trim().eq_ignore_ascii_case(host.name.trim())
    });
    if duplicate {
        return Err(trf(
            "Já existe uma conexão chamada \"{name}\"",
            &[("name", &host.name)],
        ));
    }
    Ok(host)
}

/// Insere a conexão nova ou substitui a que está em edição.
pub(crate) fn upsert_host(
    hosts: &mut Vec<SavedSshHost>,
    editing: Option<usize>,
    host: SavedSshHost,
) {
    match editing {
        Some(i) if i < hosts.len() => hosts[i] = host,
        _ => hosts.push(host),
    }
}

/// Texto da linha de detalhe: `usuario@host:porta`.
pub(crate) fn host_detail(host: &SavedSshHost) -> String {
    let mut out = String::new();
    if let Some(user) = &host.user {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&host.host);
    if let Some(port) = host.port {
        out.push_str(&format!(":{port}"));
    }
    out
}

impl OrbitApp {
    pub(super) fn handle_ssh_settings(&mut self, msg: SshSettingsMsg) -> Task<Message> {
        let form = &mut self.ssh_form;
        match msg {
            SshSettingsMsg::Name(v) => form.name = v,
            SshSettingsMsg::Host(v) => form.host = v,
            SshSettingsMsg::User(v) => form.user = v,
            SshSettingsMsg::Port(v) => form.port = v,
            SshSettingsMsg::Identity(v) => form.identity = v,
            SshSettingsMsg::PickIdentity => {
                return Task::perform(pick_identity_file(), |path| {
                    Message::SshSettings(SshSettingsMsg::IdentityPicked(path))
                });
            }
            SshSettingsMsg::IdentityPicked(Some(path)) => {
                form.identity = path.display().to_string();
            }
            SshSettingsMsg::IdentityPicked(None) => {}
            SshSettingsMsg::Save => {
                match form_to_host(form, &self.config.ssh_hosts) {
                    Ok(host) => {
                        upsert_host(&mut self.config.ssh_hosts, form.editing, host);
                        *form = SshForm::default();
                        self.persist_config();
                    }
                    Err(err) => form.error = Some(err),
                }
                return Task::none();
            }
            SshSettingsMsg::Edit(i) => {
                if let Some(host) = self.config.ssh_hosts.get(i) {
                    *form = SshForm::from_host(i, host);
                }
                return Task::none();
            }
            SshSettingsMsg::Remove(i) => {
                if i < self.config.ssh_hosts.len() {
                    self.config.ssh_hosts.remove(i);
                    // A edição em andamento aponta para índices antigos.
                    *form = SshForm::default();
                    self.persist_config();
                }
                return Task::none();
            }
            SshSettingsMsg::Cancel => {
                *form = SshForm::default();
                return Task::none();
            }
        }
        form.error = None;
        Task::none()
    }

    pub(super) fn view_ssh_settings(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let form = &self.ssh_form;
        let msg = Message::SshSettings;

        let mut list = column![].spacing(4);
        if self.config.ssh_hosts.is_empty() {
            list = list.push(
                ui_text(tr("Nenhuma conexão salva."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        }
        for (i, host) in self.config.ssh_hosts.iter().enumerate() {
            let editing = form.editing == Some(i);
            let entry = row![
                icons::icon(Icon::Terminal, 13.0, tokens.accent),
                ui_text(host.name.clone(), tokens)
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                text(host_detail(host))
                    .size(11)
                    .font(iced::Font::with_name("JetBrains Mono"))
                    .color(tokens.text_muted)
                    .width(Length::Fill),
                button(icons::icon(
                    Icon::Edit,
                    12.0,
                    if editing {
                        tokens.accent
                    } else {
                        tokens.text_muted
                    }
                ))
                .padding([4, 6])
                .style(theme::icon_ghost_button)
                .on_press(msg(SshSettingsMsg::Edit(i))),
                button(icons::icon(Icon::Trash, 12.0, tokens.text_muted))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(msg(SshSettingsMsg::Remove(i))),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            list = list.push(
                container(entry)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(theme::shortcut_badge),
            );
        }

        let field = |placeholder: &str, value: &str, on: fn(String) -> SshSettingsMsg| {
            text_input(placeholder, value)
                .on_input(move |v| Message::SshSettings(on(v)))
                .on_submit(Message::SshSettings(SshSettingsMsg::Save))
                .font(tokens.font_regular())
                .padding([7, 10])
                .size(13)
                .style(theme::command_input_style)
        };

        let first_line = row![
            field(tr("Nome"), &form.name, SshSettingsMsg::Name).width(Length::FillPortion(3)),
            field(tr("Endereço"), &form.host, SshSettingsMsg::Host).width(Length::FillPortion(4)),
            field(tr("Usuário"), &form.user, SshSettingsMsg::User).width(Length::FillPortion(3)),
            field(tr("Porta"), &form.port, SshSettingsMsg::Port).width(Length::Fixed(72.0)),
        ]
        .spacing(6);

        let save_label = if form.editing.is_some() {
            tr("Salvar")
        } else {
            tr("Adicionar")
        };
        let mut second_line = row![
            field(
                tr("Chave privada (opcional)"),
                &form.identity,
                SshSettingsMsg::Identity
            )
            .width(Length::Fill),
            button(
                row![
                    icons::icon(Icon::FolderOpen, 12.0, tokens.text_secondary),
                    ui_text(tr("Arquivo..."), tokens).size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::secondary_button)
            .on_press(msg(SshSettingsMsg::PickIdentity)),
            button(ui_text(save_label, tokens).size(11))
                .padding([6, 10])
                .style(theme::secondary_button)
                .on_press(msg(SshSettingsMsg::Save)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if !form.is_blank() {
            second_line = second_line.push(
                button(ui_text(tr("Cancelar"), tokens).size(11))
                    .padding([6, 10])
                    .style(theme::icon_ghost_button)
                    .on_press(msg(SshSettingsMsg::Cancel)),
            );
        }

        let mut col = column![
            text(tr("CONEXÕES SSH"))
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            list,
            first_line,
            second_line,
            ui_text(
                tr("Senhas não são guardadas: a autenticação fica com o ssh (chave, agente ou senha digitada na hora). Hosts do ~/.ssh/config aparecem na paleta sem cadastro."),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(8);
        if let Some(err) = &form.error {
            col = col.push(ui_text(err.clone(), tokens).size(11).color(tokens.warning));
        }

        container(col)
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card)
            .into()
    }
}

async fn pick_identity_file() -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(tr("Selecionar chave privada SSH"));
    if let Some(dir) =
        orbit_core::ssh::user_ssh_config_path().and_then(|p| p.parent().map(Path::to_path_buf))
    {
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
    use super::*;

    fn form(name: &str, host: &str, user: &str, port: &str) -> SshForm {
        SshForm {
            name: name.into(),
            host: host.into(),
            user: user.into(),
            port: port.into(),
            ..SshForm::default()
        }
    }

    #[test]
    fn validates_required_host_and_port_range() {
        assert!(form_to_host(&form("x", " ", "", ""), &[]).is_err());
        assert!(form_to_host(&form("x", "srv", "", "0"), &[]).is_err());
        assert!(form_to_host(&form("x", "srv", "", "70000"), &[]).is_err());
        assert!(form_to_host(&form("x", "srv", "", "abc"), &[]).is_err());
        let ok = form_to_host(&form("", " srv.local ", " ana ", "2222"), &[]).unwrap();
        assert_eq!(ok.name, "srv.local");
        assert_eq!(ok.host, "srv.local");
        assert_eq!(ok.user.as_deref(), Some("ana"));
        assert_eq!(ok.port, Some(2222));
        assert_eq!(ok.identity_file, None);
    }

    #[test]
    fn rejects_option_injection_and_duplicate_names() {
        assert!(form_to_host(&form("x", "-oProxyCommand=x", "", ""), &[]).is_err());
        assert!(form_to_host(&form("x", "srv", "a b", ""), &[]).is_err());
        let existing = vec![form_to_host(&form("Prod", "srv", "", ""), &[]).unwrap()];
        assert!(form_to_host(&form("prod", "other", "", ""), &existing).is_err());
        let mut editing = form("prod", "other", "", "");
        editing.editing = Some(0);
        assert!(form_to_host(&editing, &existing).is_ok());
    }

    #[test]
    fn upsert_replaces_edited_entry_and_appends_new_one() {
        let a = form_to_host(&form("a", "a.host", "", ""), &[]).unwrap();
        let b = form_to_host(&form("b", "b.host", "", ""), &[]).unwrap();
        let mut hosts = vec![a];
        upsert_host(&mut hosts, None, b.clone());
        assert_eq!(hosts.len(), 2);
        let c = form_to_host(&form("c", "c.host", "root", "22"), &[]).unwrap();
        upsert_host(&mut hosts, Some(0), c.clone());
        assert_eq!(hosts, vec![c.clone(), b]);
        assert_eq!(host_detail(&c), "root@c.host:22");
    }

    #[test]
    fn edit_form_round_trips_a_saved_host() {
        let host = form_to_host(&form("dev", "dev.box", "me", "2200"), &[]).unwrap();
        let f = SshForm::from_host(3, &host);
        assert_eq!(f.editing, Some(3));
        assert_eq!(f.port, "2200");
        assert!(!f.is_blank());
        assert!(SshForm::default().is_blank());
    }
}
