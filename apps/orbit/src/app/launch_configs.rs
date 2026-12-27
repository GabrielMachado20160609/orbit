//! Layouts nomeados: salvar as abas do workspace em `layouts.toml` e abri-las de novo,
//! com os painéis divididos, a pasta de cada um e os comandos que rodam ao abrir.

use super::*;
use orbit_core::launch_configs::{self, LaunchConfig, LaunchPane, LaunchTab};

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

impl OrbitApp {
    pub(super) fn launch_configs_path(&self) -> PathBuf {
        self.storage
            .config_dir()
            .join(launch_configs::LAUNCH_CONFIGS_FILE_NAME)
    }

    /// Relê `layouts.toml` para a paleta. Erros de leitura aparecem só quando pedido.
    pub(super) fn reload_launch_configs(&mut self, show_errors: bool) {
        self.launch_configs_read = true;
        match launch_configs::load(&self.launch_configs_path()) {
            Ok(list) => self.palette.set_launch_configs(&list),
            Err(err) => {
                if show_errors {
                    self.block_notice = Some(err);
                }
            }
        }
    }

    /// Abas de terminal do workspace ativo como layout (sem histórico nem blocos).
    fn current_launch_config(&self, name: String) -> Option<LaunchConfig> {
        let ws = self.active_workspace()?;
        let root = ws.cwd.clone();
        let home = home_dir();
        let tabs = self.workspace_tabs.get(&ws.id)?;
        let mut out = Vec::new();
        for tab in tabs.tabs() {
            let Some((ordered, _, layout)) = tab.export_layout() else {
                continue;
            };
            let panes: Vec<LaunchPane> = ordered
                .iter()
                .filter_map(|sid| ws.session(*sid))
                .map(|session| {
                    let agent = (session.kind == SessionKind::Agent)
                        .then_some(session.agent_kind)
                        .flatten()
                        .map(|k| k.id().to_string());
                    LaunchPane {
                        cwd: launch_configs::portable_cwd(&session.cwd, &root, home.as_deref()),
                        commands: Vec::new(),
                        agent,
                    }
                })
                .collect();
            if panes.is_empty() {
                continue;
            }
            let layout = (panes.len() == ordered.len() && panes.len() > 1).then_some(layout);
            out.push(LaunchTab {
                title: tab.custom_title.clone(),
                panes,
                layout,
            });
        }
        (!out.is_empty()).then_some(LaunchConfig { name, tabs: out })
    }

    /// Paleta: "Salvar abas como layout". Salva com o nome do workspace e abre o arquivo
    /// para o usuário trocar o nome e pôr os comandos de cada painel.
    pub(super) fn save_launch_config(&mut self) -> Task<Message> {
        let path = self.launch_configs_path();
        let existing = match launch_configs::load(&path) {
            Ok(list) => list,
            Err(err) => {
                self.block_notice = Some(err);
                return Task::none();
            }
        };
        let base = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_default();
        let name = launch_configs::unique_name(&existing, &base);
        let Some(config) = self.current_launch_config(name.clone()) else {
            self.block_notice = Some(tr("Nenhuma aba de terminal para salvar").to_string());
            return Task::none();
        };
        if let Err(err) = launch_configs::append(&path, &config) {
            self.block_notice = Some(err);
            return Task::none();
        }
        self.reload_launch_configs(false);
        let task = self.open_file_in_active_workspace(path, None, None);
        self.block_notice = Some(trf(
            "Layout “{name}” salvo. No arquivo dá para mudar o nome e pôr comandos em cada painel.",
            &[("name", &name)],
        ));
        task
    }

    /// Paleta: "Editar layouts". Cria o arquivo com o cabeçalho de ajuda se não existir.
    pub(super) fn edit_launch_configs(&mut self) -> Task<Message> {
        let path = self.launch_configs_path();
        if !path.exists() {
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, launch_configs::FILE_HEADER));
            if let Err(err) = written {
                self.block_notice = Some(trf(
                    "Não foi possível criar layouts.toml: {err}",
                    &[("err", &err)],
                ));
                return Task::none();
            }
        }
        self.open_file_in_active_workspace(path, None, None)
    }

    /// Paleta: "Layout: <nome>". Abre as abas do layout no workspace ativo.
    pub(super) fn open_launch_config(&mut self, name: &str) {
        let config = match launch_configs::load(&self.launch_configs_path()) {
            Ok(list) => list.into_iter().find(|c| c.name == name),
            Err(err) => {
                self.block_notice = Some(err);
                return;
            }
        };
        let Some(config) = config else {
            self.block_notice = Some(trf(
                "O layout “{name}” não está mais em layouts.toml",
                &[("name", &name)],
            ));
            return;
        };
        let Some(root) = self.active_workspace().map(|w| w.cwd.clone()) else {
            return;
        };
        let home = home_dir();
        let ws_id = self.active_workspace;
        let mut first_tab = None;
        let mut missing_dirs = Vec::new();
        for tab in &config.tabs {
            let mut ids = Vec::new();
            for pane in &tab.panes {
                let wanted =
                    launch_configs::resolve_cwd(pane.cwd.as_deref(), &root, home.as_deref());
                let cwd = if wanted.is_dir() {
                    wanted
                } else {
                    missing_dirs.push(wanted.display().to_string());
                    root.clone()
                };
                if let Some(sid) = self.open_launch_pane(pane, cwd) {
                    ids.push(sid);
                }
            }
            if let Some(mut new_tab) =
                TerminalTab::from_persisted(&ids, tab.layout.as_ref(), 0, config.name.clone())
            {
                // Sem título no arquivo, a aba segue o título automático (shell: pasta).
                new_tab.set_custom_title(tab.title.as_deref().unwrap_or(""));
                let id = self
                    .workspace_tabs
                    .entry(ws_id)
                    .or_default()
                    .push_restored_tab(new_tab);
                first_tab.get_or_insert(id);
            }
        }
        if let Some(id) = first_tab {
            if let Some(tabs) = self.workspace_tabs.get_mut(&ws_id) {
                tabs.select_tab(id);
            }
        }
        if let Some(dir) = missing_dirs.first() {
            self.block_notice = Some(trf(
                "A pasta {dir} não existe; o painel abriu na pasta do workspace",
                &[("dir", dir)],
            ));
        }
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Cria a sessão de um painel: agente, quando pedido e achado, ou shell com os comandos.
    fn open_launch_pane(&mut self, pane: &LaunchPane, cwd: PathBuf) -> Option<SessionId> {
        if let Some(kind) = pane.agent_kind() {
            let binary = self
                .detected_agents
                .iter()
                .find(|a| a.kind == kind)
                .and_then(|a| a.resolved_path.clone());
            if let Some(binary_path) = binary {
                let sid = {
                    let ws = self.active_workspace_mut()?;
                    let id = ws.add_agent_session(kind);
                    if let Some(session) = ws.session_mut(id) {
                        session.cwd = cwd.clone();
                    }
                    id
                };
                self.session_display_modes.insert(sid, DisplayMode::Raw);
                self.init_agent_runtime(sid, kind, binary_path, cwd, LaunchMode::New);
                return Some(sid);
            }
            self.block_notice = Some(trf(
                "Agente '{name}' não encontrado no PATH",
                &[("name", &kind.binary())],
            ));
        } else if let Some(name) = pane.agent.as_deref().filter(|n| !n.trim().is_empty()) {
            self.block_notice = Some(trf(
                "Agente '{name}' não encontrado no PATH",
                &[("name", &name)],
            ));
        }
        let (sid, _) =
            self.create_session_in_active_workspace_with_cwd(SessionKind::Shell, Some(cwd))?;
        if let Some(pty) = self.host.get(sid) {
            for command in pane.startup_commands() {
                let _ = pty.send_command(command);
            }
        }
        Some(sid)
    }
}
