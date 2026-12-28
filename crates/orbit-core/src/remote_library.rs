//! Skills, agentes e instruções ([`crate::agent_library`]) vistos e mudados por um aparelho pareado.
//!
//! O aparelho nunca manda um caminho: manda o `id` que recebeu na lista, e aqui as pastas são lidas
//! de novo para achar o item. O que, por um atalho, sai do projeto (ou da pasta do usuário) não é
//! lido nem gravado, e um arquivo que mudou depois de lido não é gravado por cima.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::agent_library::{self as library, Homes, Item, Kind, Library, Place, Problem, Scope};
use crate::remote::{
    error_codes, library_errors as errors, truncate_json_text, RemoteLibraryItem,
    RemoteLibraryPlace, RemoteMessage, MAX_REMOTE_TEXT_JSON,
};

/// Um arquivo maior que isto não cabe numa mensagem; nem é lido inteiro.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Parte da mensagem que os itens podem ocupar.
const MAX_LIST_JSON: usize = 150 * 1024;

/// O que cada computador tem de seu ao responder a um aparelho.
pub struct Access<'a> {
    /// Pasta do projeto.
    pub cwd: &'a Path,
    pub homes: &'a Homes,
    /// Arquivos abertos no computador com alterações não salvas.
    pub unsaved: &'a [PathBuf],
    /// Manda para a lixeira do sistema.
    pub trash: &'a dyn Fn(&Path) -> Result<(), String>,
}

/// Por que um pedido não foi feito: um de [`errors`], com o que o sistema disse.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal(&'static str, Option<String>);

impl From<&'static str> for Refusal {
    fn from(code: &'static str) -> Self {
        Self(code, None)
    }
}

/// O projeto de uma mensagem desta tela; `None` nas outras mensagens.
pub fn workspace_of(message: &RemoteMessage) -> Option<&str> {
    match message {
        RemoteMessage::ListLibrary { workspace_id }
        | RemoteMessage::ReadLibraryItem { workspace_id, .. }
        | RemoteMessage::SaveLibraryItem { workspace_id, .. }
        | RemoteMessage::CreateLibraryItem { workspace_id, .. }
        | RemoteMessage::DeleteLibraryItem { workspace_id, .. } => Some(workspace_id),
        _ => None,
    }
}

/// O que a mensagem muda, para o registro de acessos de um servidor. Sem o conteúdo.
pub fn change_of(message: &RemoteMessage, access: &Access) -> Option<String> {
    let existing = |op: &str, id: &str| {
        let item = find(access, id).ok()?;
        let (kind, scope) = (kind_id(item.kind), scope_id(item.scope));
        Some(format!(
            "op={op} kind={kind} scope={scope} name={}",
            item.name
        ))
    };
    match message {
        RemoteMessage::SaveLibraryItem { id, .. } => existing("save", id),
        RemoteMessage::DeleteLibraryItem { id, .. } => existing("delete", id),
        RemoteMessage::CreateLibraryItem { name, .. } => Some(format!("op=create name={name}")),
        _ => None,
    }
}

/// O pedido foi feito.
pub fn worked(replies: &[RemoteMessage]) -> bool {
    matches!(
        replies.first(),
        Some(RemoteMessage::LibraryDone { error: None, .. })
    )
}

/// Responde a uma mensagem desta tela. Lê e grava arquivos: chame fora da thread da interface.
pub fn answer(message: RemoteMessage, access: &Access) -> Vec<RemoteMessage> {
    match message {
        RemoteMessage::ListLibrary { workspace_id } => vec![list(access, workspace_id)],
        RemoteMessage::ReadLibraryItem {
            workspace_id,
            id,
            file,
        } => match read(access, &id, file.as_deref()) {
            Ok((content, revision)) => vec![RemoteMessage::LibraryText {
                workspace_id,
                id,
                file,
                content,
                revision,
            }],
            Err(refusal) => vec![done(&workspace_id, "read", Some(id), Err(refusal))],
        },
        RemoteMessage::SaveLibraryItem {
            workspace_id,
            id,
            file,
            content,
            revision,
        } => {
            let saved = save(access, &id, file.as_deref(), &content, &revision);
            let text = saved
                .as_ref()
                .ok()
                .and_then(|()| read(access, &id, file.as_deref()).ok())
                .map(|(content, revision)| RemoteMessage::LibraryText {
                    workspace_id: workspace_id.clone(),
                    id: id.clone(),
                    file,
                    content,
                    revision,
                });
            let mut replies = vec![done(&workspace_id, "save", Some(id), saved)];
            replies.extend(text);
            replies.push(list(access, workspace_id));
            replies
        }
        RemoteMessage::CreateLibraryItem {
            workspace_id,
            place,
            name,
            description,
        } => {
            let made = create(access, &place, &name, &description);
            let id = made.as_ref().ok().cloned();
            vec![
                done(&workspace_id, "create", id, made.map(|_| ())),
                list(access, workspace_id),
            ]
        }
        RemoteMessage::DeleteLibraryItem { workspace_id, id } => {
            let gone = delete(access, &id);
            vec![
                done(&workspace_id, "delete", Some(id), gone),
                list(access, workspace_id),
            ]
        }
        _ => Vec::new(),
    }
}

/// The reply when the computer does not know which folder is the user's home.
pub fn no_home() -> RemoteMessage {
    RemoteMessage::Error {
        code: error_codes::INTERNAL_ERROR.to_string(),
        message: crate::i18n::tr("Não encontrei a pasta do usuário.").to_string(),
    }
}

fn done(
    workspace_id: &str,
    op: &str,
    id: Option<String>,
    result: Result<(), Refusal>,
) -> RemoteMessage {
    let (error, detail) = match result {
        Ok(()) => (None, None),
        Err(Refusal(code, detail)) => (Some(code.to_string()), detail),
    };
    RemoteMessage::LibraryDone {
        workspace_id: workspace_id.to_string(),
        op: op.to_string(),
        id,
        error,
        detail,
    }
}

fn scan(access: &Access) -> Library {
    library::scan(Some(access.cwd), access.homes)
}

fn list(access: &Access, workspace_id: String) -> RemoteMessage {
    let found = scan(access);
    let short = |path: &Path| access.homes.short(path, found.project.as_deref());
    let mut items = Vec::new();
    let mut used = 0;
    for item in &found.items {
        let item = summary(access, item, &short);
        used += serde_json::to_vec(&item).map_or(0, |json| json.len());
        if used > MAX_LIST_JSON {
            break;
        }
        items.push(item);
    }
    RemoteMessage::Library {
        workspace_id,
        truncated: items.len() < found.items.len(),
        items,
        places: found
            .places
            .iter()
            .filter(|place| takes_new(place))
            .map(|place| RemoteLibraryPlace {
                id: place_id(place),
                kind: kind_id(place.kind).to_string(),
                scope: scope_id(place.scope).to_string(),
                agents: agents(place.agents),
                path: short(&place.path),
                single: place.is_single(),
            })
            .collect(),
        unreadable: found.unreadable.iter().map(|path| short(path)).collect(),
    }
}

fn takes_new(place: &Place) -> bool {
    place.can_create && (!place.is_single() || place.path.symlink_metadata().is_err())
}

fn summary(access: &Access, item: &Item, short: &dyn Fn(&Path) -> String) -> RemoteLibraryItem {
    let outside = item.root.is_some() && !cut_off(item.problem) && !inside(access, item);
    let blocked = cut_off(item.problem) || outside;
    let shown = item.root.as_ref().unwrap_or(&item.file);
    // Num projeto, um atalho para fora pode ter sido posto por outra pessoa, para um arquivo que
    // não é uma skill: nem o nome nem a descrição tirados de lá vão para o aparelho.
    let hidden = outside && item.scope == Scope::Project;
    let from_text = matches!(item.kind, Kind::Skill | Kind::Agent);
    let name = shown
        .file_stem()
        .filter(|_| hidden && from_text)
        .map_or_else(
            || item.name.clone(),
            |name| name.to_string_lossy().into_owned(),
        );
    RemoteLibraryItem {
        id: item_id(item),
        kind: kind_id(item.kind).to_string(),
        scope: scope_id(item.scope).to_string(),
        agents: agents(&item.agents),
        name,
        description: if hidden {
            String::new()
        } else {
            item.description.clone()
        },
        path: short(shown),
        link: item.link.as_deref().map(short),
        files: if outside {
            Vec::new()
        } else {
            item.extra
                .iter()
                .filter_map(|path| extra_name(item, path))
                .collect()
        },
        problem: item.problem.map(|problem| problem_id(problem).to_string()),
        shadowed: item.shadowed,
        off: item.off,
        opens: item.root.is_some() && !blocked,
        deletes: item.root.is_some(),
        outside,
    }
}

/// O texto não está ao alcance: num atalho de rede, tocar no destino já seria chegar lá.
fn cut_off(problem: Option<Problem>) -> bool {
    matches!(
        problem,
        Some(Problem::BrokenLink | Problem::NetworkLink | Problem::Unreadable)
    )
}

fn agents(kinds: &[crate::AgentKind]) -> Vec<String> {
    kinds.iter().map(|kind| kind.id().to_string()).collect()
}

fn kind_id(kind: Kind) -> &'static str {
    match kind {
        Kind::Skill => "skill",
        Kind::Agent => "agent",
        Kind::Command => "command",
        Kind::Instructions => "instructions",
        Kind::Mcp => "mcp",
        Kind::Hook => "hook",
    }
}

fn scope_id(scope: Scope) -> &'static str {
    match scope {
        Scope::Project => "project",
        Scope::User => "user",
    }
}

fn problem_id(problem: Problem) -> &'static str {
    match problem {
        Problem::BrokenLink => "broken_link",
        Problem::NetworkLink => "network_link",
        Problem::Unreadable => "unreadable",
        Problem::Invalid => "invalid",
        Problem::NoName => "no_name",
        Problem::NoDescription => "no_description",
    }
}

pub(crate) fn digest(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

/// Muda quando o item muda de lugar ou passa a ser (ou deixa de ser) um atalho: o que a pessoa
/// confirmou na tela é o que sai.
fn item_id(item: &Item) -> String {
    let link = item.link.as_deref().map_or(&[] as &[u8], bytes);
    // Vários servidores e hooks dividem o mesmo arquivo.
    let name = if item.root.is_some() {
        ""
    } else {
        item.name.as_str()
    };
    digest(&[
        kind_id(item.kind).as_bytes(),
        scope_id(item.scope).as_bytes(),
        bytes(item.root.as_ref().unwrap_or(&item.file)),
        link,
        name.as_bytes(),
    ])
}

fn place_id(place: &Place) -> String {
    digest(&[
        b"place",
        kind_id(place.kind).as_bytes(),
        scope_id(place.scope).as_bytes(),
        bytes(&place.path),
    ])
}

fn extra_name(item: &Item, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(item.root.as_ref()?).ok()?;
    Some(rest.display().to_string().replace('\\', "/"))
}

fn find(access: &Access, id: &str) -> Result<Item, Refusal> {
    let found = scan(access).items.into_iter();
    found
        .filter(|item| item.root.is_some())
        .find(|item| item_id(item) == id)
        .ok_or_else(|| errors::GONE.into())
}

/// As pastas de onde um item deste nível não pode sair.
fn borders(access: &Access, scope: Scope) -> Vec<PathBuf> {
    match scope {
        Scope::Project => library::project_dirs(access.cwd, &access.homes.home)
            .pop()
            .into_iter()
            .collect(),
        Scope::User => [
            &access.homes.home,
            &access.homes.claude,
            &access.homes.codex,
            &access.homes.gemini,
        ]
        .into_iter()
        .filter_map(|dir| dunce::canonicalize(dir).ok())
        .collect(),
    }
}

/// `path`, já sem atalhos, continua dentro do projeto ou da pasta do usuário.
fn is_within(access: &Access, scope: Scope, path: &Path) -> bool {
    dunce::canonicalize(path).is_ok_and(|real| {
        borders(access, scope)
            .iter()
            .any(|dir| real.starts_with(dir))
    })
}

fn inside(access: &Access, item: &Item) -> bool {
    is_within(access, item.scope, &item.file)
}

/// O arquivo de verdade que `id` e `file` dizem, já conferido.
fn target(access: &Access, id: &str, file: Option<&str>) -> Result<PathBuf, Refusal> {
    let item = find(access, id)?;
    if cut_off(item.problem) {
        return Err(errors::DISK.into());
    }
    let path = match file {
        None => item.file.clone(),
        Some(name) => item
            .extra
            .iter()
            .find(|path| extra_name(&item, path).as_deref() == Some(name))
            .cloned()
            .ok_or(errors::GONE)?,
    };
    if !is_within(access, item.scope, &path) {
        return Err(errors::OUTSIDE.into());
    }
    dunce::canonicalize(&path).map_err(|_| errors::GONE.into())
}

fn load(path: &Path) -> Result<Vec<u8>, Refusal> {
    let disk = |err: std::io::Error| Refusal(errors::DISK, Some(err.to_string()));
    // Um pipe travaria a leitura.
    if !path.metadata().map_err(disk)?.is_file() {
        return Err(errors::DISK.into());
    }
    let mut raw = Vec::new();
    std::fs::File::open(path)
        .map_err(disk)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(disk)?;
    if raw.len() as u64 > MAX_FILE_BYTES {
        return Err(errors::SIZE.into());
    }
    Ok(raw)
}

const BOM: char = '\u{feff}';

/// O texto como o aparelho o edita: sem a marca do começo e com o fim de linha do Unix.
fn text_of(raw: &[u8]) -> Result<String, Refusal> {
    let text = std::str::from_utf8(raw).map_err(|_| errors::BINARY)?;
    let text = text.strip_prefix(BOM).unwrap_or(text).replace("\r\n", "\n");
    // Um campo de texto não guarda estes dois: gravar de volta mudaria o arquivo.
    if text.contains(['\0', '\r']) {
        return Err(errors::BINARY.into());
    }
    Ok(text)
}

/// Muda quando qualquer byte do arquivo muda.
pub(crate) fn revision_of(raw: &[u8]) -> String {
    digest(&[raw])
}

fn read(access: &Access, id: &str, file: Option<&str>) -> Result<(String, String), Refusal> {
    let raw = load(&target(access, id, file)?)?;
    let mut content = text_of(&raw)?;
    let cut = truncate_json_text(&mut content, MAX_REMOTE_TEXT_JSON);
    let revision = if cut {
        String::new()
    } else {
        revision_of(&raw)
    };
    Ok((content, revision))
}

fn save(
    access: &Access,
    id: &str,
    file: Option<&str>,
    content: &str,
    revision: &str,
) -> Result<(), Refusal> {
    let path = target(access, id, file)?;
    if is_unsaved(access, &path) {
        return Err(errors::UNSAVED.into());
    }
    let raw = load(&path)?;
    let old = text_of(&raw)?;
    let content = content.replace("\r\n", "\n");
    // O pedido pode chegar de novo depois de uma queda, já gravado.
    if old == content {
        return Ok(());
    }
    if revision.is_empty() {
        return Err(errors::SIZE.into());
    }
    if revision != revision_of(&raw) {
        return Err(errors::CHANGED.into());
    }
    if content.contains(['\0', '\r']) {
        return Err(errors::BINARY.into());
    }
    let raw = std::str::from_utf8(&raw).map_err(|_| errors::BINARY)?;
    let out = keep_form(raw, &content);
    let disk = |err: std::io::Error| Refusal(errors::DISK, Some(err.to_string()));
    // Um script da skill continua executável.
    let permissions = path.metadata().map_err(disk)?.permissions();
    if permissions.readonly() {
        return Err(disk(std::io::ErrorKind::PermissionDenied.into()));
    }
    crate::storage::atomic_write(&path, out.as_bytes()).map_err(disk)?;
    std::fs::set_permissions(&path, permissions).map_err(disk)
}

/// `new`, editado num campo de texto, com a marca do começo e os fins de linha de `old`.
pub(crate) fn keep_form(old: &str, new: &str) -> String {
    let mut out = keep_line_ends(old.strip_prefix(BOM).unwrap_or(old), new);
    if old.starts_with(BOM) && !new.starts_with(BOM) {
        out.insert(0, BOM);
    }
    out
}

/// `new`, com o fim de linha que cada linha já tinha em `old`. As linhas novas usam o mais comum.
fn keep_line_ends(old: &str, new: &str) -> String {
    fn split(line: &str) -> (&str, &str) {
        let end = match line {
            line if line.ends_with("\r\n") => 2,
            line if line.ends_with('\n') => 1,
            _ => 0,
        };
        line.split_at(line.len() - end)
    }
    let before: Vec<(&str, &str)> = old.split_inclusive('\n').map(split).collect();
    let after: Vec<(&str, &str)> = new.split_inclusive('\n').map(split).collect();
    let windows = before.iter().filter(|(_, end)| *end == "\r\n").count();
    let common = if windows * 2 > before.len() {
        "\r\n"
    } else {
        "\n"
    };
    let same = |a: &(&str, &str), b: &(&str, &str)| a.0 == b.0;
    let start = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| same(a, b))
        .count();
    let rest = before.len().min(after.len()) - start;
    let end = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take(rest)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut out = String::with_capacity(new.len() + after.len());
    for (index, (text, line_end)) in after.iter().enumerate() {
        out.push_str(text);
        if line_end.is_empty() {
            continue;
        }
        let was = if index < start {
            before.get(index)
        } else if index + end >= after.len() {
            before.get(index + before.len() - after.len())
        } else {
            None
        };
        out.push_str(match was {
            Some((_, was)) if !was.is_empty() => was,
            _ => common,
        });
    }
    out
}

fn is_unsaved(access: &Access, path: &Path) -> bool {
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    access.unsaved.iter().any(|open| {
        let open = dunce::canonicalize(open).unwrap_or_else(|_| open.clone());
        open.starts_with(&path)
    })
}

fn create(access: &Access, place: &str, name: &str, description: &str) -> Result<String, Refusal> {
    let found = scan(access);
    let place = found
        .places
        .iter()
        .find(|p| p.can_create && place_id(p) == place)
        .ok_or(errors::GONE)?;
    let name = if place.is_single() {
        String::new()
    } else {
        library::clean_name(name).ok_or(errors::NAME)?
    };
    let description = description.trim();
    if matches!(place.kind, Kind::Skill | Kind::Agent) && description.is_empty() {
        return Err(errors::DESCRIPTION.into());
    }
    let file = library::target(place, &name);
    // A pasta pode ainda não existir: vale a de cima mais próxima que existe.
    let folder = file.ancestors().skip(1).find(|dir| dir.exists());
    if !folder.is_some_and(|dir| is_within(access, place.scope, dir)) {
        return Err(errors::OUTSIDE.into());
    }
    let taken = |path: &Path| path.symlink_metadata().is_ok();
    // A pasta de uma skill pode ter arquivos de alguém, mesmo sem um SKILL.md.
    let own_folder = place.kind == Kind::Skill && file.parent().is_some_and(taken);
    if taken(&file) || own_folder {
        return Err(errors::EXISTS.into());
    }
    library::create(place, &name, description)
        .map_err(|reason| Refusal(errors::DISK, Some(reason)))?;
    let real = dunce::canonicalize(&file).unwrap_or(file);
    scan(access)
        .items
        .iter()
        .find(|item| {
            item.kind == place.kind
                && dunce::canonicalize(&item.file).unwrap_or_else(|_| item.file.clone()) == real
        })
        .map(item_id)
        .ok_or_else(|| errors::GONE.into())
}

fn delete(access: &Access, id: &str) -> Result<(), Refusal> {
    let item = find(access, id)?;
    let root = item.root.as_ref().ok_or(errors::GONE)?;
    // O item pode ser um atalho para fora, e aí sai só o atalho. A pasta em que ele está, não.
    let folder = root.parent().ok_or(errors::OUTSIDE)?;
    if !is_within(access, item.scope, folder) {
        return Err(errors::OUTSIDE.into());
    }
    if item.link.is_none() && is_unsaved(access, root) {
        return Err(errors::UNSAVED.into());
    }
    library::remove(&item, |path| (access.trash)(path))
        .map_err(|reason| Refusal(errors::TRASH, Some(reason)))
}

#[cfg(test)]
mod tests;
