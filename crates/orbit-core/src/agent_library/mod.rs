//! Skills, agentes, comandos e instruções que os agentes leem do projeto aberto e da pasta do
//! usuário, com os servidores MCP e os hooks configurados.
//!
//! Aqui só se leem e gravam arquivos. O que vem de um projeto foi escrito por outra pessoa, então
//! listar nunca executa nada, nunca segue um atalho para a rede e nunca devolve o valor de uma
//! variável, de um cabeçalho ou de um argumento de linha de comando.

mod config;
mod edit;
mod meta;

pub use edit::{clean_name, create, remove, target};

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::AgentKind;
use AgentKind::{Agy, Claude, Codex, Gemini};

/// Subpastas percorridas onde o agente aceita pastas dentro de pastas.
const MAX_DEPTH: usize = 6;
/// Entradas lidas em cada pasta conhecida: um `.claude/skills` normal tem dezenas.
const MAX_ENTRIES: usize = 2000;
/// Basta o começo do arquivo para o nome e a descrição.
const HEAD_BYTES: u64 = 64 * 1024;
/// Outros arquivos de uma skill mostrados na lista.
const MAX_EXTRA: usize = 40;
/// Atalhos seguidos até desistir, como no Linux.
const MAX_HOPS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Skill,
    Agent,
    Command,
    /// `CLAUDE.md`, `AGENTS.md`, `GEMINI.md` e as regras.
    Instructions,
    Mcp,
    Hook,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Skill,
        Kind::Agent,
        Kind::Command,
        Kind::Instructions,
        Kind::Mcp,
        Kind::Hook,
    ];

    /// Cada item é um arquivo próprio. Servidores MCP e hooks dividem um arquivo de configuração
    /// com muitas outras coisas, e ele pode guardar senhas: só aparecem na lista.
    pub fn is_file(self) -> bool {
        !matches!(self, Self::Mcp | Self::Hook)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    Project,
    /// Vale em todos os projetos.
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// `<pasta>/<nome>/SKILL.md`.
    SkillFolders,
    /// `<pasta>/<nome>.md` ou `.toml`; `deep` também olha as subpastas.
    Files { toml: bool, deep: bool },
    /// Antigravity: `<pasta>/<nome>.md` ou `<pasta>/<nome>/agent.md`.
    FilesOrFolders,
    /// O caminho já é o arquivo.
    Single,
}

/// Um lugar que os agentes leem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    pub scope: Scope,
    pub agents: &'static [AgentKind],
    pub path: PathBuf,
    layout: Layout,
    /// Lugares antigos continuam na lista, mas os itens novos vão para o atual.
    pub can_create: bool,
}

impl Place {
    /// `CLAUDE.md` e parecidos: um arquivo só, de nome fixo.
    pub fn is_single(&self) -> bool {
        self.layout == Layout::Single
    }

    fn is_toml(&self) -> bool {
        matches!(self.layout, Layout::Files { toml: true, .. })
    }
}

/// Por que um item não funciona, ou não foi lido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Atalho para um arquivo que não existe mais.
    BrokenLink,
    /// Atalho do projeto para outro computador. Abrir mandaria as credenciais do Windows para lá.
    NetworkLink,
    Unreadable,
    /// O agente não entende o arquivo.
    Invalid,
    NoName,
    NoDescription,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub scope: Scope,
    pub agents: Vec<AgentKind>,
    pub name: String,
    pub description: String,
    /// Arquivo que o editor abre.
    pub file: PathBuf,
    /// O que sai ao apagar: a pasta da skill ou o próprio arquivo. `None` em MCP e hooks.
    pub root: Option<PathBuf>,
    /// Para onde aponta, quando o item é um atalho (symlink).
    pub link: Option<PathBuf>,
    /// Outros arquivos da skill (scripts, referências).
    pub extra: Vec<PathBuf>,
    pub problem: Option<Problem>,
    /// O agente usa outro item com o mesmo nome, do outro nível.
    pub shadowed: bool,
    /// Servidor ou hook desligado na configuração.
    pub off: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    /// Pasta do projeto.
    pub project: Option<PathBuf>,
    pub items: Vec<Item>,
    pub places: Vec<Place>,
    /// Arquivos de configuração que não deu para ler. Sem o erro, que citaria o conteúdo.
    pub unreadable: Vec<PathBuf>,
}

/// Pastas do usuário em que cada agente guarda as coisas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Homes {
    pub home: PathBuf,
    pub claude: PathBuf,
    /// `.claude.json`, com os servidores MCP do usuário.
    pub claude_json: PathBuf,
    pub codex: PathBuf,
    pub gemini: PathBuf,
}

impl Homes {
    /// As pastas desta máquina, com as variáveis que cada agente respeita.
    pub fn from_env() -> Option<Self> {
        let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
        Some(Self {
            claude: crate::agent_resume::claude_config_dir()?,
            claude_json: crate::agent_costs::claude_global_config_path()?,
            codex: crate::codex_usage::codex_home()?,
            gemini: crate::agent_conversations::gemini_dir()?,
            home,
        })
    }

    /// Lê o Claude de `dir`, quando o projeto aponta outra pasta de configuração.
    pub fn with_claude_dir(mut self, dir: Option<PathBuf>) -> Self {
        if let Some(dir) = dir {
            self.claude_json = dir.join(".claude.json");
            self.claude = dir;
        }
        self
    }

    /// Todas dentro de `home`, sem olhar o ambiente.
    pub fn under(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            claude: home.join(".claude"),
            claude_json: home.join(".claude.json"),
            codex: home.join(".codex"),
            gemini: home.join(".gemini"),
        }
    }

    /// Caminho curto para a tela: a partir da pasta do projeto, ou com `~`.
    pub fn short(&self, path: &Path, project: Option<&Path>) -> String {
        let slashes = |p: &Path| p.display().to_string().replace('\\', "/");
        if let Some(rest) = project.and_then(|p| path.strip_prefix(p).ok()) {
            return slashes(rest);
        }
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", slashes(rest)),
            Err(_) => path.display().to_string(),
        }
    }
}

/// Pastas do projeto que os agentes leem: a aberta e as de cima, até a raiz do repositório. A
/// mais próxima vem primeiro. A pasta do usuário não é um projeto: o que há nela vale em todos.
pub fn project_dirs(cwd: &Path, home: &Path) -> Vec<PathBuf> {
    let cwd = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let home = dunce::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let root = cwd.ancestors().find(|dir| dir.join(".git").exists());
    let last = root.unwrap_or(&cwd);
    cwd.ancestors()
        .take_while(|dir| dir.starts_with(last))
        .filter(|dir| *dir != home)
        .map(Path::to_path_buf)
        .collect()
}

/// Onde cada agente procura cada coisa, segundo a documentação de cada um.
fn places(dirs: &[PathBuf], homes: &Homes) -> Vec<Place> {
    use Kind::{Agent, Command, Instructions, Skill};
    const MD: Layout = Layout::Files {
        toml: false,
        deep: false,
    };
    const MD_DEEP: Layout = Layout::Files {
        toml: false,
        deep: true,
    };
    const TOML: Layout = Layout::Files {
        toml: true,
        deep: false,
    };
    const TOML_DEEP: Layout = Layout::Files {
        toml: true,
        deep: true,
    };
    use Layout::{FilesOrFolders, Single, SkillFolders};

    let mut all = Vec::new();
    let mut add = |kind, scope, agents: &'static [AgentKind], path: PathBuf, layout, create| {
        all.push(Place {
            kind,
            scope,
            agents,
            path,
            layout,
            can_create: create,
        });
    };

    for (index, dir) in dirs.iter().enumerate() {
        // Os itens novos vão para a pasta aberta, não para as de cima.
        let here = index == 0;
        let mut project = |kind, agents, path: &str, layout, create: bool| {
            add(
                kind,
                Scope::Project,
                agents,
                dir.join(path),
                layout,
                create && here,
            );
        };
        project(Skill, &[Claude], ".claude/skills", SkillFolders, true);
        project(
            Skill,
            &[Codex, Gemini, Agy],
            ".agents/skills",
            SkillFolders,
            true,
        );
        project(Skill, &[Gemini], ".gemini/skills", SkillFolders, false);
        project(Agent, &[Claude], ".claude/agents", MD_DEEP, true);
        project(Agent, &[Codex], ".codex/agents", TOML, true);
        project(Agent, &[Gemini], ".gemini/agents", MD, true);
        project(Agent, &[Agy], ".agents/agents", FilesOrFolders, true);
        project(Command, &[Claude], ".claude/commands", MD_DEEP, true);
        project(Command, &[Gemini], ".gemini/commands", TOML_DEEP, true);
        project(Instructions, &[Claude], "CLAUDE.md", Single, true);
        project(Instructions, &[Claude], ".claude/CLAUDE.md", Single, false);
        project(Instructions, &[Claude], "CLAUDE.local.md", Single, true);
        project(Instructions, &[Codex, Agy], "AGENTS.md", Single, true);
        project(Instructions, &[Codex], "AGENTS.override.md", Single, false);
        project(Instructions, &[Gemini, Agy], "GEMINI.md", Single, true);
        project(Instructions, &[Claude], ".claude/rules", MD_DEEP, true);
        project(Instructions, &[Agy], ".agents/rules", MD, true);
    }

    let mut user = |kind, agents, path: PathBuf, layout, create| {
        add(kind, Scope::User, agents, path, layout, create);
    };
    let (claude, codex, gemini) = (&homes.claude, &homes.codex, &homes.gemini);
    let agy = gemini.join("config");
    user(Skill, &[Claude], claude.join("skills"), SkillFolders, true);
    user(
        Skill,
        &[Codex, Gemini, Agy],
        homes.home.join(".agents/skills"),
        SkillFolders,
        true,
    );
    // Lugar antigo do Codex, de antes do `~/.agents/skills`.
    user(Skill, &[Codex], codex.join("skills"), SkillFolders, false);
    user(
        Skill,
        &[Gemini, Agy],
        gemini.join("skills"),
        SkillFolders,
        false,
    );
    user(Skill, &[Agy], agy.join("skills"), SkillFolders, false);
    user(
        Skill,
        &[Agy],
        gemini.join("antigravity-cli/skills"),
        SkillFolders,
        false,
    );
    user(Agent, &[Claude], claude.join("agents"), MD_DEEP, true);
    user(Agent, &[Codex], codex.join("agents"), TOML, true);
    user(Agent, &[Gemini], gemini.join("agents"), MD, true);
    user(Agent, &[Agy], agy.join("agents"), FilesOrFolders, true);
    user(Command, &[Claude], claude.join("commands"), MD_DEEP, true);
    // O Codex trocou os prompts por skills: os antigos aparecem, os novos vão como skill.
    user(Command, &[Codex], codex.join("prompts"), MD, false);
    user(Command, &[Gemini], gemini.join("commands"), TOML_DEEP, true);
    let file = Instructions;
    user(file, &[Claude], claude.join("CLAUDE.md"), Single, true);
    user(file, &[Codex], codex.join("AGENTS.md"), Single, true);
    user(
        file,
        &[Codex],
        codex.join("AGENTS.override.md"),
        Single,
        false,
    );
    user(file, &[Gemini, Agy], gemini.join("GEMINI.md"), Single, true);
    user(file, &[Agy], gemini.join("AGENTS.md"), Single, true);
    user(file, &[Claude], claude.join("rules"), MD_DEEP, true);
    user(file, &[Agy], agy.join("rules"), MD, true);
    all
}

/// Lê tudo. Chame fora da thread da interface.
pub fn scan(cwd: Option<&Path>, homes: &Homes) -> Library {
    let dirs = cwd.map_or_else(Vec::new, |cwd| project_dirs(cwd, &homes.home));
    let mut places = places(&dirs, homes);
    let mut items: Vec<Item> = Vec::new();
    for place in &mut places {
        let base = match place.scope {
            Scope::Project => dirs.iter().find(|dir| place.path.starts_with(dir)),
            Scope::User => None,
        };
        let base = base.map(PathBuf::as_path);
        if base.is_some_and(|base| leads_to_network(&place.path, base)) {
            place.can_create = false;
            continue;
        }
        for item in read_place(place, base) {
            merge(&mut items, item);
        }
    }
    claude_reads_agents_md(&mut items);
    mark_shadowed(&mut items);
    let mut unreadable = Vec::new();
    config::read(&dirs, homes, &mut items, &mut unreadable);
    items.sort_by_cached_key(|item| {
        (
            item.kind as u8,
            item.scope,
            item.agents.first().map(|a| *a as u8),
            item.name.to_lowercase(),
            item.file.clone(),
        )
    });
    Library {
        project: dirs.first().cloned(),
        items,
        places,
        unreadable,
    }
}

/// `.claude/skills` pode ser um atalho para `.agents/skills`: é a mesma pasta, então o item
/// aparece uma vez, com os agentes das duas.
fn merge(items: &mut Vec<Item>, item: Item) {
    let same = items.iter_mut().find(|other| {
        other.kind == item.kind && other.root == item.root && other.scope == item.scope
    });
    match same {
        Some(other) => {
            for agent in item.agents {
                if !other.agents.contains(&agent) {
                    other.agents.push(agent);
                }
            }
        }
        None => items.push(item),
    }
}

/// Sem nenhum `CLAUDE.md` no projeto, o Claude Code lê o `AGENTS.md`.
fn claude_reads_agents_md(items: &mut [Item]) {
    let project = |item: &Item| item.kind == Kind::Instructions && item.scope == Scope::Project;
    let named = |item: &Item, name: &str| item.file.file_name().is_some_and(|n| n == name);
    let own = items
        .iter()
        .any(|item| project(item) && (named(item, "CLAUDE.md") || named(item, "CLAUDE.local.md")));
    if own {
        return;
    }
    for item in items.iter_mut() {
        if project(item) && named(item, "AGENTS.md") {
            item.agents.insert(0, Claude);
        }
    }
}

/// No Claude Code, a skill do usuário vence a do projeto, e o agente do projeto vence o do
/// usuário. Os outros têm regras que dependem da pasta, então só este é marcado.
fn mark_shadowed(items: &mut [Item]) {
    let winners: Vec<(Kind, String)> = items
        .iter()
        .filter(|i| i.agents == [Claude] && i.problem.is_none())
        .filter(|i| {
            matches!(
                (i.kind, i.scope),
                (Kind::Skill, Scope::User) | (Kind::Agent, Scope::Project)
            )
        })
        .map(|i| (i.kind, i.name.clone()))
        .collect();
    for item in items.iter_mut().filter(|i| i.agents == [Claude]) {
        let loses = matches!(
            (item.kind, item.scope),
            (Kind::Skill, Scope::Project) | (Kind::Agent, Scope::User)
        );
        item.shadowed = loses
            && winners
                .iter()
                .any(|(kind, name)| *kind == item.kind && *name == item.name);
    }
}

/// `base` é a pasta do projeto: dela para baixo, os atalhos foram criados por outra pessoa.
fn read_place(place: &Place, base: Option<&Path>) -> Vec<Item> {
    if place.is_single() {
        let found = place.path.symlink_metadata().is_ok_and(|m| !m.is_dir());
        return found
            .then(|| read_item(place, &place.path, &place.path, base))
            .into_iter()
            .collect();
    }
    let mut budget = MAX_ENTRIES;
    let mut found = Vec::new();
    // A pasta de verdade: é por ela que dois lugares iguais se reconhecem.
    let dir = dunce::canonicalize(&place.path).unwrap_or_else(|_| place.path.clone());
    walk(place, &dir, base, 0, &mut budget, &mut found);
    found
}

fn walk(
    place: &Place,
    dir: &Path,
    base: Option<&Path>,
    depth: usize,
    budget: &mut usize,
    found: &mut Vec<Item>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let path = entry.path();
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if hidden {
            continue;
        }
        if kind.is_symlink() {
            let network = base.is_some_and(|base| leads_to_network(&path, base));
            if network || !path.exists() {
                if place.layout != Layout::SkillFolders && !has_ext(&path, place.is_toml()) {
                    continue;
                }
                let mut item = blank(place, &path, &path);
                item.link = std::fs::read_link(&path).ok();
                item.problem = Some(if network {
                    Problem::NetworkLink
                } else {
                    Problem::BrokenLink
                });
                found.push(item);
                continue;
            }
        }
        let is_dir = path.is_dir();
        match place.layout {
            Layout::SkillFolders if is_dir => {
                let file = path.join("SKILL.md");
                if file.symlink_metadata().is_ok() {
                    found.push(read_item(place, &file, &path, base));
                }
            }
            Layout::FilesOrFolders if is_dir => {
                let file = path.join("agent.md");
                if file.symlink_metadata().is_ok() {
                    found.push(read_item(place, &file, &path, base));
                }
            }
            Layout::Files { deep: true, .. } if is_dir => {
                if depth < MAX_DEPTH {
                    walk(place, &path, base, depth + 1, budget, found);
                }
            }
            Layout::Files { toml, .. } if !is_dir && has_ext(&path, toml) => {
                found.push(read_item(place, &path, &path, base));
            }
            Layout::FilesOrFolders if !is_dir && has_ext(&path, false) => {
                found.push(read_item(place, &path, &path, base));
            }
            _ => {}
        }
    }
}

fn has_ext(path: &Path, toml: bool) -> bool {
    let wanted = if toml { "toml" } else { "md" };
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

fn blank(place: &Place, file: &Path, root: &Path) -> Item {
    Item {
        kind: place.kind,
        scope: place.scope,
        agents: place.agents.to_vec(),
        name: item_name(place, root),
        description: String::new(),
        file: file.to_path_buf(),
        root: Some(root.to_path_buf()),
        link: None,
        extra: Vec::new(),
        problem: None,
        shadowed: false,
        off: false,
    }
}

/// Nome tirado do caminho: o da pasta da skill, ou o do arquivo sem a extensão. Um comando numa
/// subpasta leva a pasta no nome, como no agente: `git/commit` vira `git:commit`.
fn item_name(place: &Place, root: &Path) -> String {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    if place.is_single() {
        return root
            .file_name()
            .map(|n| text(n.as_ref()))
            .unwrap_or_default();
    }
    if place.layout == Layout::SkillFolders || root.is_dir() {
        return root
            .file_name()
            .map(|n| text(n.as_ref()))
            .unwrap_or_default();
    }
    let stem = root
        .file_stem()
        .map(|n| text(n.as_ref()))
        .unwrap_or_default();
    if place.kind != Kind::Command {
        return stem;
    }
    let dir = dunce::canonicalize(&place.path).unwrap_or_else(|_| place.path.clone());
    let folders = root.parent().and_then(|p| p.strip_prefix(&dir).ok());
    folders
        .into_iter()
        .flat_map(|p| p.components())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .chain([stem])
        .collect::<Vec<_>>()
        .join(":")
}

fn read_item(place: &Place, file: &Path, root: &Path, base: Option<&Path>) -> Item {
    let mut item = blank(place, file, root);
    item.link = std::fs::read_link(root).ok();
    if base.is_some_and(|base| leads_to_network(file, base)) {
        item.problem = Some(Problem::NetworkLink);
        return item;
    }
    let Some(head) = read_head(file) else {
        item.problem = Some(if file.exists() {
            Problem::Unreadable
        } else {
            Problem::BrokenLink
        });
        return item;
    };
    if place.layout == Layout::SkillFolders {
        item.extra = other_files(root, file);
    }
    if place.kind == Kind::Instructions {
        item.description = meta::first_line(&head);
        return item;
    }
    let meta = if has_ext(file, true) {
        match meta::from_toml(&head) {
            Some(meta) => meta,
            None => {
                item.problem = Some(Problem::Invalid);
                return item;
            }
        }
    } else {
        meta::from_markdown(&head)
    };
    item.description = meta.description.unwrap_or_default();
    match place.kind {
        // Sem nome ou descrição, o agente ignora o arquivo.
        Kind::Agent => match meta.name {
            Some(name) => item.name = name,
            None => item.problem = Some(Problem::NoName),
        },
        Kind::Skill => {
            if let Some(name) = meta.name {
                item.name = name;
            }
        }
        _ => {}
    }
    let needs_description = matches!(place.kind, Kind::Agent | Kind::Skill);
    if item.problem.is_none() && needs_description && item.description.is_empty() {
        item.problem = Some(Problem::NoDescription);
    }
    item
}

/// O começo do arquivo, só quando ele é um arquivo comum: um pipe travaria a leitura.
fn read_head(path: &Path) -> Option<String> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEAD_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Os outros arquivos da pasta da skill, sem entrar em atalhos.
fn other_files(root: &Path, main: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0)];
    let mut budget = MAX_ENTRIES;
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && depth < MAX_DEPTH => pending.push((path, depth + 1)),
                Ok(kind) if kind.is_file() && path != main => files.push(path),
                _ => {}
            }
        }
    }
    files.sort();
    files.truncate(MAX_EXTRA);
    files
}

/// Chegar a `path` passa por um atalho para outro computador (`\\\\servidor\\pasta`). Resolve os
/// atalhos um a um e só lê cada atalho: tocar no destino já faria o Windows se apresentar lá.
/// O que está acima de `base`, a pasta que a pessoa abriu, não conta.
fn leads_to_network(path: &Path, base: &Path) -> bool {
    fn push_parts(parts: &mut Vec<PathBuf>, path: &Path) {
        let start = parts.len();
        parts.extend(path.components().map(|c| PathBuf::from(c.as_os_str())));
        parts[start..].reverse();
    }
    let mut parts = Vec::new();
    let mut current = PathBuf::new();
    match path.strip_prefix(base) {
        Ok(rest) => {
            current.push(base);
            push_parts(&mut parts, rest);
        }
        Err(_) => push_parts(&mut parts, path),
    }
    let mut hops = 0;
    while let Some(part) = parts.pop() {
        if part == Path::new("..") {
            current.pop();
            continue;
        }
        current.push(&part);
        let Ok(target) = std::fs::read_link(&current) else {
            continue;
        };
        if is_network(&target) {
            return true;
        }
        hops += 1;
        if hops > MAX_HOPS {
            // Um laço de atalhos não leva a lugar nenhum.
            return false;
        }
        current.pop();
        if target.has_root() {
            current = PathBuf::new();
        }
        push_parts(&mut parts, &target);
    }
    false
}

fn is_network(target: &Path) -> bool {
    let text = target.to_string_lossy().replace('/', "\\");
    let lower = text.to_lowercase();
    if lower.starts_with("\\\\?\\unc\\") {
        return true;
    }
    // `\\?\C:\...` e `\\.\` são desta máquina, e `\\wsl$` é o Linux dela.
    let local = ["\\\\?\\", "\\\\.\\", "\\\\wsl$\\", "\\\\wsl.localhost\\"];
    lower.starts_with("\\\\") && !local.iter().any(|prefix| lower.starts_with(prefix))
}

#[cfg(test)]
mod tests;
