//! Desfazer o que um pedido a um agente mudou nos arquivos.
//!
//! Antes de cada pedido, e quando o agente termina, o Orbit guarda uma foto dos arquivos do
//! repositório em que ele trabalha. Desfazer um pedido compara as duas fotos com o que está
//! no disco agora e volta só o que o pedido mudou.
//!
//! As fotos ficam num repositório Git à parte, na pasta de configuração do Orbit, com índice
//! próprio. O repositório da pessoa só é lido: histórico, branch e índice dela não mudam. Os
//! objetos dele servem de base (`alternates`), então o que já está no Git não é copiado.
//!
//! Regras para não perder trabalho:
//! - Um arquivo mudado depois do pedido só volta se der para tirar as linhas do pedido e
//!   manter o resto (junção de três vias). Se não der, fica como está.
//! - Um arquivo que outro agente ou a própria pessoa pode ter mudado durante o pedido vem
//!   marcado ([`Shared`]), para a tela não o incluir sozinho.
//! - Nada é trocado ou apagado sem que o conteúdo atual esteja numa foto. Desfazer também
//!   vira um registro, e pode ser desfeito.
//! - Arquivos ignorados pelo Git, submódulos e arquivos acima de [`MAX_FILE_BYTES`] ficam de
//!   fora: não são copiados nem mudados.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::Metadata;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::git::{self, FileDiff, GitError};
use crate::i18n::{tr, trf};
use crate::storage::{atomic_write, atomic_write_private};

/// Arquivos maiores que isto não são copiados nem voltam.
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Quanto uma foto pode copiar de arquivos que o Git da pessoa ainda não tem.
const MAX_NEW_BYTES: u64 = 1024 * 1024 * 1024;
/// Arquivos novos ou mudados numa foto.
const MAX_NEW_FILES: usize = 100_000;
/// Pedidos guardados por repositório, e por quanto tempo.
const MAX_RECORDS: usize = 200;
const KEEP_DAYS: i64 = 7;
/// Intervalo entre as limpezas do repositório das fotos.
const CLEAN_EVERY_HOURS: i64 = 24;
/// Linhas mostradas na prévia de um arquivo.
const MAX_DIFF_LINES: usize = 2_000;

const RECORDS_FILE: &str = "records.json";

/// Pasta das fotos, dentro da pasta de configuração do Orbit.
pub fn undo_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("request-undo")
}

/// Tamanho e data de um arquivo grande demais para copiar: só para saber se mudou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeStamp {
    pub size: u64,
    pub modified_ms: i64,
}

/// Uma foto dos arquivos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub tree: String,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub large: BTreeMap<String, LargeStamp>,
}

/// Um pedido (ou um desfazer) e o que havia antes e depois dele.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: Uuid,
    /// Aba do agente.
    pub session: Uuid,
    /// Nome do agente, para a lista.
    #[serde(default)]
    pub agent: String,
    /// Começo do texto do pedido, quando o Orbit sabe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub before: Snapshot,
    /// `None` enquanto o agente trabalha, ou se o Orbit fechou antes de ele terminar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Snapshot>,
    /// Arquivos que a pessoa salvou no editor do Orbit durante o pedido.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub saved_by_user: BTreeSet<String>,
    /// O Orbit fechou no meio do pedido: a foto de depois é de quando a aba reabriu, e o que
    /// mudou no intervalo pode ser da pessoa.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Este registro é um desfazer daquele pedido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<Uuid>,
}

impl Record {
    /// A foto de antes e a de depois são iguais.
    pub fn is_empty(&self) -> bool {
        self.after
            .as_ref()
            .is_some_and(|after| after.tree == self.before.tree && after.large == self.before.large)
    }
}

/// O que se sabe do texto do pedido quando o agente para.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Unknown,
    /// O texto deste pedido.
    New(String),
    /// Nenhum pedido novo desde o começo do registro: a pessoa só respondeu ao agente.
    Same,
}

/// Um pedido na lista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub record: Record,
    /// Quantos arquivos ele mudou.
    pub files: usize,
    /// O desfazer mais recente deste registro ainda vale.
    pub undone: bool,
}

/// Por que o arquivo pode não ser só do pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// Outro agente trabalhava na mesma pasta quando o arquivo mudou.
    OtherAgent,
    /// A pessoa salvou o arquivo no editor do Orbit durante o pedido.
    You,
    /// A branch foi trocada durante o pedido.
    BranchSwitch,
    /// O Orbit fechou no meio do pedido.
    Interrupted,
}

/// O que desfazer faz com um arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Volta ao conteúdo de antes.
    Restore,
    /// O pedido criou o arquivo: sai.
    Remove,
    /// O pedido apagou o arquivo: volta.
    Recreate,
    /// Mudou depois do pedido: saem só as linhas do pedido.
    Merge,
    /// Não dá para desfazer sem perder algo.
    Blocked(Blocked),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// Mudou depois do pedido, nas mesmas linhas.
    ChangedLater,
    /// Grande demais para o Orbit guardar.
    TooLarge,
    /// O conteúdo de antes não está mais guardado.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Blob {
    mode: String,
    oid: String,
}

/// Um arquivo que o pedido mudou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFile {
    /// Caminho desde a raiz, com `/`.
    pub path: String,
    pub action: Action,
    pub shared: Option<Shared>,
    /// Como o arquivo está agora.
    now: Option<Blob>,
    /// Como ele fica.
    target: Option<Blob>,
}

impl PlanFile {
    pub fn can_undo(&self) -> bool {
        !matches!(self.action, Action::Blocked(_))
    }

    /// Entra na seleção sem a pessoa pedir.
    pub fn default_on(&self) -> bool {
        self.can_undo() && self.shared.is_none()
    }
}

/// O que acontece ao desfazer um pedido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub record: Record,
    pub files: Vec<PlanFile>,
    /// Arquivos que já estão como antes do pedido.
    pub already: usize,
    /// O pedido fez commits: eles ficam.
    pub committed: bool,
    /// A pasta está em outra branch: (a do pedido, a de agora).
    pub other_branch: Option<(String, String)>,
    /// Não é um desfazer: traz para a pasta o que foi feito em outra worktree.
    pub carry: bool,
}

/// Resultado de um desfazer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub done: usize,
    /// Arquivos que ficaram como estavam e por quê.
    pub skipped: Vec<(String, String)>,
    /// Registro do desfazer, para voltar atrás.
    pub record: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    Git(GitError),
    /// A pasta não serve: é a pasta pessoal ou a raiz do disco.
    TooBroad,
    /// Arquivos demais, ou grandes demais no total.
    TooMuch,
    Io(String),
    /// O registro não existe mais.
    NotFound,
}

impl std::fmt::Display for UndoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git(err) => err.fmt(f),
            Self::TooBroad => f.write_str(tr("Esta pasta é ampla demais para guardar os pedidos")),
            Self::TooMuch => f.write_str(tr(
                "Há arquivos novos demais nesta pasta para guardar os pedidos",
            )),
            Self::Io(err) => f.write_str(err),
            Self::NotFound => f.write_str(tr("Este pedido não está mais guardado")),
        }
    }
}

impl std::error::Error for UndoError {}

impl From<GitError> for UndoError {
    fn from(err: GitError) -> Self {
        Self::Git(err)
    }
}

impl From<io::Error> for UndoError {
    fn from(err: io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

type Result<T> = std::result::Result<T, UndoError>;

mod delta;
pub use delta::AgentDelta;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Records {
    #[serde(default)]
    root: PathBuf,
    #[serde(default)]
    cleaned_at: Option<DateTime<Utc>>,
    #[serde(default)]
    records: Vec<Record>,
    /// Activity Insights: agent changes up to this snapshot were already counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    counted: Option<Snapshot>,
}

/// As fotos de um repositório.
#[derive(Debug, Clone)]
pub struct UndoRepo {
    root: PathBuf,
    dir: PathBuf,
    /// Índice próprio, para fotografar outra worktree do mesmo repositório.
    index: Option<PathBuf>,
}

/// Um arquivo diferente entre duas fotos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// Sem contagem de linhas.
    pub binary: bool,
    /// Passa do limite: o conteúdo não foi guardado.
    pub too_large: bool,
}

/// Um repositório é usado por uma operação de cada vez: elas dividem o índice das fotos.
fn lock_for(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Arc::clone(locks.entry(dir.to_path_buf()).or_default())
}

fn hold(lock: &Mutex<()>) -> MutexGuard<'_, ()> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tira do ambiente o que apontaria o Git para outro repositório ou índice.
fn clean_env(cmd: &mut Command) {
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        cmd.env_remove(name);
    }
}

fn finish(mut cmd: Command, stdin: Option<&[u8]>) -> Result<Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            UndoError::Git(GitError::NotInstalled)
        } else {
            UndoError::Io(e.to_string())
        }
    })?;
    // Escreve noutra thread: com muita saída, os dois lados esperariam um pelo outro.
    let input = child.stdin.take().zip(stdin.map(<[u8]>::to_vec));
    let writer = input.map(|(mut pipe, bytes)| {
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        })
    });
    let output = child.wait_with_output()?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(output)
}

fn checked(output: Output) -> Result<Vec<u8>> {
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(git::failure(&output).into())
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// Caminhos separados por NUL. Os que não são UTF-8 ficam de fora.
fn nul_paths(raw: &[u8]) -> impl Iterator<Item = String> + '_ {
    raw.split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .filter_map(|p| std::str::from_utf8(p).ok().map(str::to_string))
}

fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
}

#[cfg(unix)]
fn mode_of(meta: &Metadata) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    if meta.file_type().is_symlink() {
        "120000"
    } else if meta.permissions().mode() & 0o100 != 0 {
        "100755"
    } else {
        "100644"
    }
}

fn modified_ms(meta: &Metadata) -> i64 {
    meta.modified()
        .map(|at| DateTime::<Utc>::from(at).timestamp_millis())
        .unwrap_or_default()
}

impl UndoRepo {
    /// Abre (ou cria) as fotos do repositório que contém `cwd`.
    pub fn open(base: &Path, cwd: &Path) -> Result<Self> {
        let mut cmd = git::git_command(cwd);
        clean_env(&mut cmd);
        cmd.args([
            "rev-parse",
            "--path-format=absolute",
            "--show-object-format",
            "--git-path",
            "objects",
            "--show-toplevel",
        ]);
        let out = text(checked(finish(cmd, None)?)?);
        let mut lines = out.lines();
        let (Some(format), Some(objects), Some(root)) = (lines.next(), lines.next(), lines.next())
        else {
            return Err(GitError::NotARepository.into());
        };
        let root = dunce::simplified(Path::new(root)).to_path_buf();
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        if root.parent().is_none() || home.is_some_and(|home| home.starts_with(&root)) {
            return Err(UndoError::TooBroad);
        }
        let digest = Sha256::digest(root.to_string_lossy().as_bytes());
        let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        let repo = Self {
            dir: base.join(key),
            root,
            index: None,
        };
        let lock = lock_for(&repo.dir);
        let _held = hold(&lock);
        if !repo.git_dir().join("HEAD").is_file() {
            repo.init(format)?;
        }
        // A pasta do repositório pode ter mudado de lugar e voltado: confere sempre.
        let alternates = repo.git_dir().join("objects/info/alternates");
        let wanted = format!("{objects}\n");
        if std::fs::read_to_string(&alternates).ok().as_deref() != Some(wanted.as_str()) {
            std::fs::create_dir_all(repo.git_dir().join("objects/info"))?;
            atomic_write(&alternates, wanted.as_bytes())?;
        }
        Ok(repo)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn git_dir(&self) -> PathBuf {
        self.dir.join("git")
    }

    fn init(&self, format: &str) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let format = format!("--object-format={format}");
        checked(finish(
            self.shadow(&["init", "-q", "--template=", &format]),
            None,
        )?)?;
        // Os bytes do disco entram sem conversão de fim de linha nem filtros (LFS, por exemplo):
        // o que volta é exatamente o que estava lá.
        let info = self.git_dir().join("info");
        std::fs::create_dir_all(&info)?;
        atomic_write(
            &info.join("attributes"),
            b"* -text -filter -ident !working-tree-encoding\n",
        )?;
        Ok(())
    }

    /// Git com o repositório das fotos e a pasta da pessoa.
    fn shadow(&self, args: &[&str]) -> Command {
        let mut cmd = git::git_command(&self.root);
        clean_env(&mut cmd);
        if let Some(index) = &self.index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        cmd.env("GIT_DIR", self.git_dir())
            .env("GIT_WORK_TREE", &self.root)
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.safecrlf=false",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.longpaths=true",
                "-c",
                "core.compression=1",
                "-c",
                "gc.auto=0",
            ])
            .args(args);
        cmd
    }

    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>> {
        checked(finish(self.shadow(args), stdin)?)
    }

    /// Git no repositório da pessoa, só para ler.
    fn user(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = git::git_command(&self.root);
        clean_env(&mut cmd);
        cmd.args(args);
        checked(finish(cmd, None)?)
    }

    /// Fotografa os arquivos de agora.
    fn snapshot(&self) -> Result<Snapshot> {
        let at = Utc::now();
        // O `info/exclude` da pessoa vale aqui também.
        let exclude = text(self.user(&["rev-parse", "--git-path", "info/exclude"])?);
        let exclude = std::fs::read(self.root.join(exclude)).unwrap_or_default();
        let ours = self.git_dir().join("info/exclude");
        if std::fs::read(&ours).unwrap_or_default() != exclude {
            atomic_write(&ours, &exclude)?;
        }

        let ignored = ["ls-files", "-z", "-c", "-i", "--exclude-standard"];
        // Ignorados que mesmo assim estão no Git da pessoa contam como arquivos normais.
        let tracked: BTreeSet<String> = nul_paths(&self.user(&ignored)?).collect();
        let stale: BTreeSet<String> = nul_paths(&self.run(&ignored, None)?).collect();
        let changed = self.run(
            &["ls-files", "-z", "-m", "-d", "-o", "--exclude-standard"],
            None,
        )?;
        let mut paths: BTreeSet<String> = nul_paths(&changed).collect();
        paths.extend(tracked.difference(&stale).cloned());

        let mut large = BTreeMap::new();
        let mut remove = Vec::new();
        let mut add = Vec::new();
        let mut bytes = 0u64;
        for path in stale.difference(&tracked) {
            push_path(&mut remove, path);
        }
        // `foo/` é um submódulo ou outro repositório dentro deste.
        for path in paths.iter().filter(|p| !p.ends_with('/')) {
            let full = self.root.join(path);
            match std::fs::symlink_metadata(&full) {
                Err(_) => push_path(&mut remove, path),
                Ok(meta) if meta.is_dir() => push_path(&mut remove, path),
                Ok(meta) if meta.is_file() && meta.len() > MAX_FILE_BYTES => {
                    push_path(&mut remove, path);
                    let stamp = LargeStamp {
                        size: meta.len(),
                        modified_ms: modified_ms(&meta),
                    };
                    large.insert(path.clone(), stamp);
                }
                // Um arquivo que não abre (preso por outro programa, sem permissão) faria o Git
                // recusar a foto toda. Fica como na foto anterior: sair pareceria apagado.
                Ok(meta) if meta.is_file() && std::fs::File::open(&full).is_err() => {}
                Ok(meta) => {
                    bytes += meta.len();
                    push_path(&mut add, path);
                }
            }
        }
        if bytes > MAX_NEW_BYTES || paths.len() > MAX_NEW_FILES {
            return Err(UndoError::TooMuch);
        }
        if !remove.is_empty() {
            self.run(
                &["update-index", "--force-remove", "-z", "--stdin"],
                Some(&remove),
            )?;
        }
        if !add.is_empty() {
            self.run(
                &[
                    "update-index",
                    "--add",
                    "--remove",
                    "--replace",
                    "-z",
                    "--stdin",
                ],
                Some(&add),
            )?;
        }
        let tree = text(self.run(&["write-tree"], None)?);
        let (head, branch) = self.head();
        Ok(Snapshot {
            tree,
            at,
            head,
            branch,
            large,
        })
    }

    /// Commit e branch atuais da pessoa.
    fn head(&self) -> (Option<String>, Option<String>) {
        let read = |args: &[&str]| self.user(args).ok().map(text).filter(|s| !s.is_empty());
        (
            read(&["rev-parse", "--verify", "-q", "HEAD"]),
            read(&["symbolic-ref", "--short", "-q", "HEAD"]),
        )
    }

    fn load(&self) -> Records {
        std::fs::read(self.dir.join(RECORDS_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self, records: &mut Records) -> Result<()> {
        records.root = self.root.clone();
        let json = serde_json::to_vec(records).map_err(|e| UndoError::Io(e.to_string()))?;
        Ok(atomic_write_private(&self.dir.join(RECORDS_FILE), &json)?)
    }

    /// Protege a árvore da limpeza do Git.
    fn keep(&self, tree: &str) -> Result<()> {
        self.run(&["update-ref", &format!("refs/undo/{tree}"), tree], None)?;
        Ok(())
    }

    /// A aba `session` abriu. Tira a primeira foto, a mais demorada, antes de o primeiro pedido
    /// precisar dela, e fecha o pedido que ficou pela metade quando o Orbit fechou.
    pub fn open_tab(&self, session: Uuid) -> Result<()> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let now = self.snapshot()?;
        let mut all = self.load();
        let last = index_of_last(&all.records, session);
        if let Some(open) = last.filter(|i| all.records[*i].after.is_none()) {
            self.keep(&now.tree)?;
            all.records[open].after = Some(now);
            all.records[open].interrupted = true;
            // What changed while Orbit was closed may be the person's: never counted.
            all.counted = all.records[open].after.clone();
            self.save(&mut all)?;
        }
        Ok(())
    }

    /// Um pedido vai começar na aba `session`.
    pub fn begin(&self, session: Uuid, agent: &str, title: Option<&str>) -> Result<Uuid> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let before = self.snapshot()?;
        self.keep(&before.tree)?;
        let mut all = self.load();
        // With no other request at work, what changed since the last one is the person's.
        if !all.records.iter().any(|r| delta::is_at_work(r, before.at)) {
            all.counted = Some(before.clone());
        }
        // O pedido anterior da aba que ficou sem fim acaba aqui.
        if let Some(last) = index_of_last(&all.records, session) {
            all.records[last]
                .after
                .get_or_insert_with(|| before.clone());
        }
        all.records.retain(|r| !r.is_empty());
        let record = Record {
            id: Uuid::new_v4(),
            session,
            agent: agent.to_string(),
            title: title.map(clean_title).filter(|t| !t.is_empty()),
            before,
            after: None,
            saved_by_user: BTreeSet::new(),
            interrupted: false,
            undo_of: None,
        };
        let id = record.id;
        all.records.push(record);
        self.clean(&mut all);
        self.save(&mut all)?;
        Ok(id)
    }

    /// O agente da aba parou. `more` diz que ele trabalhou depois do último aviso: sem isso, o
    /// que mudou desde então é da pessoa, e a foto de depois não é refeita.
    pub fn finish(&self, session: Uuid, asked: Asked, more: bool) -> Result<()> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let mut all = self.load();
        let Some(index) = index_of_last(&all.records, session) else {
            return Ok(());
        };
        if all.records[index].after.is_none() || more {
            let after = self.snapshot()?;
            self.keep(&after.tree)?;
            all.records[index].after = Some(after);
        }
        match asked {
            Asked::Unknown => {}
            Asked::New(title) => {
                let title = Some(clean_title(&title)).filter(|t| !t.is_empty());
                if all.records[index].title.is_none() {
                    all.records[index].title = title;
                }
            }
            // O Enter respondeu ao agente no meio de um pedido: é o mesmo pedido.
            Asked::Same => {
                let previous = index_of_last(&all.records[..index], session);
                if let Some(previous) = previous {
                    let joined = all.records[previous].after.as_ref().map(|s| &s.tree)
                        == Some(&all.records[index].before.tree);
                    if joined {
                        let last = all.records.remove(index);
                        all.records[previous].after = last.after;
                        all.records[previous]
                            .saved_by_user
                            .extend(last.saved_by_user);
                    } else if all.records[index].title.is_none() {
                        all.records[index].title = all.records[previous].title.clone();
                    }
                }
            }
        }
        self.save(&mut all)
    }

    /// A pessoa salvou `file` no editor do Orbit: durante um pedido, a mudança não é do agente.
    pub fn saved_by_user(&self, file: &Path) -> Result<()> {
        let Ok(path) = file.strip_prefix(&self.root) else {
            return Ok(());
        };
        let path = path.to_string_lossy().replace('\\', "/");
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let mut all = self.load();
        let mut changed = false;
        for record in all.records.iter_mut().filter(|r| r.after.is_none()) {
            changed |= record.saved_by_user.insert(path.clone());
        }
        if changed {
            self.save(&mut all)?;
        }
        Ok(())
    }

    /// Pedidos que mudaram algum arquivo, do mais novo ao mais antigo.
    pub fn list(&self) -> Result<Vec<Entry>> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let all = self.load();
        // O que está em aberto se compara com os arquivos de agora.
        let now = match all.records.iter().any(|r| r.after.is_none()) {
            true => Some(self.snapshot()?),
            false => None,
        };
        let mut entries = Vec::new();
        for record in all.records.iter().rev() {
            let Some(after) = record.after.as_ref().or(now.as_ref()) else {
                continue;
            };
            let files = self
                .changes(&record.before.tree, &after.tree)
                .map(|c| c.len())
                .unwrap_or_default()
                + large_changes(&record.before, after).len();
            if files > 0 {
                entries.push(Entry {
                    undone: is_undone(&all.records, record.id),
                    record: record.clone(),
                    files,
                });
            }
        }
        // Sem nada para mostrar, uma foto diz se a pasta não pode ser guardada.
        if entries.is_empty() && now.is_none() {
            self.snapshot()?;
        }
        Ok(entries)
    }

    /// Arquivos diferentes entre duas árvores: como era e como ficou.
    fn changes(&self, from: &str, to: &str) -> Result<BTreeMap<String, Change>> {
        if from == to {
            return Ok(BTreeMap::new());
        }
        let raw = self.run(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--no-renames",
                "--no-abbrev",
                from,
                to,
            ],
            None,
        )?;
        let mut parts = raw.split(|b| *b == 0);
        let mut changes = BTreeMap::new();
        while let (Some(info), Some(path)) = (parts.next(), parts.next()) {
            let (Ok(info), Ok(path)) = (std::str::from_utf8(info), std::str::from_utf8(path))
            else {
                continue;
            };
            let fields: Vec<&str> = info.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, ..] = fields[..] else {
                continue;
            };
            let blob = |mode: &str, oid: &str| {
                (mode != "000000").then(|| Blob {
                    mode: mode.to_string(),
                    oid: oid.to_string(),
                })
            };
            let change = Change {
                from: blob(old_mode, old),
                to: blob(new_mode, new),
            };
            changes.insert(path.to_string(), change);
        }
        Ok(changes)
    }

    /// Conteúdo de um objeto, ou `None` se ele não existe mais.
    fn blob(&self, oid: &str) -> Result<Option<Vec<u8>>> {
        let output = finish(self.shadow(&["cat-file", "blob", oid]), None)?;
        Ok(output.status.success().then_some(output.stdout))
    }

    fn missing(&self, oids: &BTreeSet<&str>) -> Result<BTreeSet<String>> {
        if oids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let input: String = oids.iter().map(|oid| format!("{oid}\n")).collect();
        let out = text(self.run(&["cat-file", "--batch-check"], Some(input.as_bytes()))?);
        Ok(out
            .lines()
            .filter_map(|l| l.strip_suffix(" missing").map(str::to_string))
            .collect())
    }

    /// Tira as linhas do pedido (`after` contra `before`) do conteúdo de agora.
    fn merge(&self, now: &Blob, after: &Blob, before: &Blob) -> Result<Option<Blob>> {
        if now.mode == "120000" || after.mode == "120000" || before.mode == "120000" {
            return Ok(None);
        }
        let mut files = Vec::new();
        let work = self.dir.join(format!("merge-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&work)?;
        let result = (|| {
            for (name, blob) in [("now", now), ("after", after), ("before", before)] {
                let Some(bytes) = self.blob(&blob.oid)?.filter(|b| is_text(b)) else {
                    return Ok(None);
                };
                let path = work.join(name);
                std::fs::write(&path, bytes)?;
                files.push(path.to_string_lossy().into_owned());
            }
            let output = finish(
                self.shadow(&["merge-file", "-p", "-q", &files[0], &files[1], &files[2]]),
                None,
            )?;
            // Sai com o número de conflitos.
            if !output.status.success() {
                return Ok(None);
            }
            let oid = text(self.run(
                &["hash-object", "-w", "--no-filters", "--stdin"],
                Some(&output.stdout),
            )?);
            Ok(Some(Blob {
                mode: now.mode.clone(),
                oid,
            }))
        })();
        let _ = std::fs::remove_dir_all(&work);
        result
    }

    /// Mostra o que desfazer `id` faria com os arquivos de agora. Não muda nada.
    pub fn plan(&self, id: Uuid) -> Result<Plan> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        self.plan_now(id)
    }

    fn plan_now(&self, id: Uuid) -> Result<Plan> {
        let all = self.load();
        let record = all.records.iter().find(|r| r.id == id).cloned();
        self.plan_record(record.ok_or(UndoError::NotFound)?, &all.records)
    }

    /// Compara as fotos de `record` com os arquivos de agora.
    fn plan_record(&self, record: Record, all: &[Record]) -> Result<Plan> {
        let now = self.snapshot()?;
        let after = record.after.clone().unwrap_or_else(|| now.clone());
        let changes = self.changes(&record.before.tree, &after.tree)?;
        let later = self.changes(&after.tree, &now.tree)?;
        let others = self.changed_by_others(all, &record, &now)?;
        let switched = record.before.branch != after.branch;
        let missing = self.missing(
            &changes
                .values()
                .flat_map(|c| [&c.from, &c.to])
                .flatten()
                .map(|b| b.oid.as_str())
                .collect(),
        )?;

        let mut files = Vec::new();
        let mut already = 0;
        for (path, change) in changes {
            // Estado de agora: o de depois do pedido, a não ser que tenha mudado de novo.
            let current = match later.get(&path) {
                Some(c) => c.to.clone(),
                None => change.to.clone(),
            };
            let blocked = |why| (Action::Blocked(why), None);
            let gone = |b: &Option<Blob>| b.as_ref().is_some_and(|b| missing.contains(&b.oid));
            let too_large = [&record.before, &after, &now]
                .iter()
                .any(|s| s.large.contains_key(&path));
            if current == change.from && !too_large {
                already += 1;
                continue;
            }
            let (action, target) = if too_large {
                blocked(Blocked::TooLarge)
            } else if gone(&change.from) {
                blocked(Blocked::Gone)
            } else if current == change.to {
                let action = match (&change.from, &change.to) {
                    (None, _) => Action::Remove,
                    (_, None) => Action::Recreate,
                    _ => Action::Restore,
                };
                (action, change.from.clone())
            } else {
                let merged = match (&current, &change.to, &change.from) {
                    (Some(now), Some(after), Some(before)) => self.merge(now, after, before)?,
                    _ => None,
                };
                match merged {
                    // As linhas do pedido já não estão lá.
                    Some(merged) if Some(&merged) == current.as_ref() => {
                        already += 1;
                        continue;
                    }
                    Some(merged) => (Action::Merge, Some(merged)),
                    None => blocked(Blocked::ChangedLater),
                }
            };
            let shared = if record.saved_by_user.contains(&path) {
                Some(Shared::You)
            } else if others.contains(&path) {
                Some(Shared::OtherAgent)
            } else if record.interrupted {
                Some(Shared::Interrupted)
            } else if switched {
                Some(Shared::BranchSwitch)
            } else {
                None
            };
            files.push(PlanFile {
                path,
                action,
                shared,
                now: current,
                target,
            });
        }
        for path in large_changes(&record.before, &after) {
            if !files.iter().any(|f| f.path == path) {
                files.push(PlanFile {
                    path,
                    action: Action::Blocked(Blocked::TooLarge),
                    shared: None,
                    now: None,
                    target: None,
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let other_branch = (after.branch != now.branch).then(|| {
            let name = |b: &Option<String>| b.clone().unwrap_or_else(|| tr("sem branch").into());
            (name(&after.branch), name(&now.branch))
        });
        let plan = Plan {
            files,
            already,
            committed: !switched && record.before.head != after.head,
            other_branch,
            carry: false,
            record,
        };
        Ok(plan)
    }

    /// Arquivos que mudaram enquanto outra aba (ou um desfazer) também mexia na pasta.
    fn changed_by_others(
        &self,
        all: &[Record],
        record: &Record,
        now: &Snapshot,
    ) -> Result<BTreeSet<String>> {
        let end = record.after.as_ref().unwrap_or(now);
        let mut paths = BTreeSet::new();
        for other in all {
            if other.id == record.id
                || (other.session == record.session && other.undo_of.is_none())
                || record.undo_of.is_some()
            {
                continue;
            }
            let other_end = other.after.as_ref().unwrap_or(now);
            let from = if other.before.at > record.before.at {
                &other.before
            } else {
                &record.before
            };
            let to = if other_end.at < end.at {
                other_end
            } else {
                end
            };
            if from.at < to.at {
                paths.extend(self.changes(&from.tree, &to.tree)?.into_keys());
            }
        }
        Ok(paths)
    }

    /// Diferença que desfazer faria num arquivo do plano.
    pub fn preview(&self, file: &PlanFile) -> Result<FileDiff> {
        let empty = FileDiff::default();
        if !file.can_undo() {
            return Ok(empty);
        }
        // Árvore vazia no lugar do que não existe: o Git mostra o arquivo inteiro.
        let none = text(self.run(&["hash-object", "-w", "-t", "blob", "--stdin"], Some(b""))?);
        let oid = |b: &Option<Blob>| b.as_ref().map_or(none.clone(), |b| b.oid.clone());
        let raw = self.run(
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                &oid(&file.now),
                &oid(&file.target),
            ],
            None,
        )?;
        Ok(git::parse_unified_diff(
            &String::from_utf8_lossy(&raw),
            MAX_DIFF_LINES,
        ))
    }

    /// Desfaz `id` nos arquivos `paths`, do jeito que `plan` mostrou. Um arquivo que mudou
    /// desde então fica como está.
    pub fn undo(&self, plan: &Plan, paths: &BTreeSet<String>) -> Result<Report> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let before = self.snapshot()?;
        self.keep(&before.tree)?;
        let mut report = Report::default();
        // Lê tudo antes de mexer no primeiro arquivo.
        let mut work = Vec::new();
        for file in plan.files.iter().filter(|f| paths.contains(&f.path)) {
            if !file.can_undo() {
                continue;
            }
            if self.blob_in(&before.tree, &file.path)? != file.now {
                report.skipped.push((
                    file.path.clone(),
                    tr("mudou depois que a lista foi aberta").to_string(),
                ));
                continue;
            }
            let read = |blob: &Option<Blob>| match blob {
                Some(b) => self
                    .blob(&b.oid)?
                    .map(|bytes| Some((b.mode.clone(), bytes)))
                    .ok_or(UndoError::NotFound),
                None => Ok(None),
            };
            work.push((&file.path, read(&file.now)?, read(&file.target)?));
        }
        for (path, now, target) in work {
            match self.write(path, now, target) {
                Ok(()) => report.done += 1,
                Err(err) => report.skipped.push((path.clone(), err)),
            }
        }
        let after = self.snapshot()?;
        self.keep(&after.tree)?;
        let mut all = self.load();
        // Undoing is not editing.
        all.counted = Some(after.clone());
        if after.tree == before.tree {
            self.save(&mut all)?;
        } else {
            let record = Record {
                id: Uuid::new_v4(),
                session: plan.record.session,
                agent: plan.record.agent.clone(),
                title: plan.record.title.clone(),
                before,
                after: Some(after),
                saved_by_user: BTreeSet::new(),
                interrupted: false,
                undo_of: (!plan.carry).then_some(plan.record.id),
            };
            report.record = Some(record.id);
            all.records.push(record);
            self.save(&mut all)?;
        }
        Ok(report)
    }

    /// As mesmas fotos para outra worktree do repositório. Cada worktree tem o índice dela, e
    /// os conteúdos ficam juntos.
    pub fn beside(&self, worktree: &Path) -> Self {
        let digest = Sha256::digest(worktree.to_string_lossy().as_bytes());
        let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        Self {
            root: worktree.to_path_buf(),
            dir: self.dir.clone(),
            index: Some(self.git_dir().join(format!("index-{key}"))),
        }
    }

    /// Fotografa os arquivos de agora e guarda a foto até [`UndoRepo::keep_only`] soltá-la.
    pub fn capture(&self) -> Result<Snapshot> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let snapshot = match self.snapshot() {
            // A limpeza não conhece os índices das outras worktrees: um que aponta para algo
            // que ela levou é refeito do zero.
            Err(UndoError::Git(_)) if self.index.as_ref().is_some_and(|i| i.exists()) => {
                self.forget_index();
                self.snapshot()?
            }
            other => other?,
        };
        let name = format!("refs/kept/{}", snapshot.tree);
        self.run(&["update-ref", &name, &snapshot.tree], None)?;
        Ok(snapshot)
    }

    /// A worktree saiu: o índice dela não serve mais.
    pub fn forget_index(&self) {
        if let Some(index) = &self.index {
            let _ = std::fs::remove_file(index);
        }
    }

    /// Solta as fotos de [`UndoRepo::capture`] que não estão em `trees`.
    pub fn keep_only(&self, trees: &BTreeSet<String>) -> Result<()> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        self.drop_refs("refs/kept", &|tree| trees.contains(tree))
    }

    /// O que mudou de uma foto para a outra, em ordem de caminho.
    pub fn compare(&self, from: &Snapshot, to: &Snapshot) -> Result<Vec<FileChange>> {
        let raw = self.run(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--numstat",
                "--no-renames",
                &from.tree,
                &to.tree,
            ],
            None,
        )?;
        let large: BTreeSet<String> = large_changes(from, to).into_iter().collect();
        let mut files: Vec<FileChange> = nul_paths(&raw)
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let (added, removed) = (parts.next()?.to_string(), parts.next()?.to_string());
                let path = parts.next()?.to_string();
                Some(FileChange {
                    too_large: large.contains(&path),
                    binary: added == "-",
                    added: added.parse().unwrap_or(0),
                    removed: removed.parse().unwrap_or(0),
                    path,
                })
            })
            .collect();
        for path in large {
            if !files.iter().any(|f| f.path == path) {
                files.push(FileChange {
                    path,
                    added: 0,
                    removed: 0,
                    binary: true,
                    too_large: true,
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// A diferença de um arquivo entre duas fotos.
    pub fn file_diff(&self, from: &Snapshot, to: &Snapshot, path: &str) -> Result<FileDiff> {
        let file = PlanFile {
            path: path.to_string(),
            action: Action::Restore,
            shared: None,
            now: self.blob_in(&from.tree, path)?,
            target: self.blob_in(&to.tree, path)?,
        };
        self.preview(&file)
    }

    /// Mostra o que acontece ao trazer para esta pasta o que mudou de `from` para `to` em outra
    /// worktree. [`UndoRepo::undo`] aplica, com as mesmas garantias de um desfazer, e o
    /// resultado entra na lista de pedidos para poder ser desfeito.
    pub fn plan_carry(
        &self,
        session: Uuid,
        agent: &str,
        title: &str,
        from: &Snapshot,
        to: &Snapshot,
    ) -> Result<Plan> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        // Trazer é um desfazer ao contrário: sai o de partida, entra o resultado.
        let record = Record {
            id: Uuid::new_v4(),
            session,
            agent: agent.to_string(),
            title: Some(clean_title(title)),
            before: to.clone(),
            after: Some(from.clone()),
            saved_by_user: BTreeSet::new(),
            interrupted: false,
            undo_of: None,
        };
        let mut plan = self.plan_record(record, &[])?;
        for file in &mut plan.files {
            file.shared = None;
            if file.action == Action::Blocked(Blocked::ChangedLater) {
                self.carry_other_endings(file, from, to)?;
            }
        }
        Ok(Plan {
            committed: false,
            other_branch: None,
            carry: true,
            ..plan
        })
    }

    /// Uma worktree nova pode nascer com outras quebras de linha (`core.autocrlf`): o arquivo
    /// parece mudado em todas as linhas. Refaz a conta com as da pasta principal.
    fn carry_other_endings(
        &self,
        file: &mut PlanFile,
        from: &Snapshot,
        to: &Snapshot,
    ) -> Result<()> {
        let (Some(now), Some(start), Some(end)) = (
            file.now.clone(),
            self.blob_in(&from.tree, &file.path)?,
            self.blob_in(&to.tree, &file.path)?,
        ) else {
            return Ok(());
        };
        let read = |b: &Blob| Ok::<_, UndoError>(self.blob(&b.oid)?.filter(|t| is_text(t)));
        let (Some(now_text), Some(start_text), Some(end_text)) =
            (read(&now)?, read(&start)?, read(&end)?)
        else {
            return Ok(());
        };
        let crlf = |text: &[u8]| text.windows(2).any(|w| w == b"\r\n");
        if crlf(&now_text) == crlf(&start_text) {
            return Ok(());
        }
        let like_now = |text: &[u8]| {
            let mut lf = Vec::with_capacity(text.len());
            for (i, byte) in text.iter().enumerate() {
                if !(*byte == b'\r' && text.get(i + 1) == Some(&b'\n')) {
                    if *byte == b'\n' && crlf(&now_text) {
                        lf.push(b'\r');
                    }
                    lf.push(*byte);
                }
            }
            lf
        };
        let store = |text: Vec<u8>, mode: &str| {
            let oid = self.run(
                &["hash-object", "-w", "--no-filters", "--stdin"],
                Some(&text),
            )?;
            Ok::<_, UndoError>(Blob {
                mode: mode.to_string(),
                oid: self::text(oid),
            })
        };
        let start = store(like_now(&start_text), &start.mode)?;
        let end = store(like_now(&end_text), &end.mode)?;
        if now.oid == start.oid {
            file.action = Action::Restore;
            file.target = Some(end);
        } else if let Some(merged) = self.merge(&now, &start, &end)? {
            file.action = Action::Merge;
            file.target = Some(merged);
        }
        Ok(())
    }

    fn blob_in(&self, tree: &str, path: &str) -> Result<Option<Blob>> {
        let raw = self.run(&["ls-tree", "-z", tree, "--", path], None)?;
        let line = String::from_utf8_lossy(&raw).into_owned();
        let mut fields = line.split(['\t', '\0']).next().unwrap_or("").split(' ');
        Ok(match (fields.next(), fields.next(), fields.next()) {
            (Some(mode), Some("blob"), Some(oid)) => Some(Blob {
                mode: mode.to_string(),
                oid: oid.to_string(),
            }),
            _ => None,
        })
    }

    /// Troca um arquivo, se ele ainda está como `now`.
    fn write(
        &self,
        path: &str,
        now: Option<(String, Vec<u8>)>,
        target: Option<(String, Vec<u8>)>,
    ) -> std::result::Result<(), String> {
        let relative = Path::new(path);
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(tr("caminho inválido").to_string());
        }
        let full = self.root.join(relative);
        // Uma pasta trocada por um atalho levaria a escrita para fora do projeto.
        let mut parent = self.root.clone();
        for part in relative.parent().into_iter().flat_map(Path::components) {
            parent.push(part);
            match std::fs::symlink_metadata(&parent) {
                Ok(meta) if !meta.is_dir() => {
                    return Err(tr("a pasta dele virou outra coisa").to_string())
                }
                _ => {}
            }
        }
        let link = |f: &Option<(String, Vec<u8>)>| f.as_ref().is_some_and(|f| f.0 == "120000");
        let disk = read_disk(&full).map_err(|e| why_locked(&e))?;
        // Só o conteúdo decide: o bit de execução não é confiável em todo sistema de arquivos.
        let same = disk.as_ref().map(|f| &f.1) == now.as_ref().map(|f| &f.1);
        if !same || link(&disk) != link(&now) {
            return Err(tr("mudou depois que a lista foi aberta").to_string());
        }
        let Some((mode, bytes)) = target else {
            std::fs::remove_file(&full).map_err(|e| why_locked(&e))?;
            self.remove_empty_parents(relative);
            return Ok(());
        };
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        write_disk(&full, &mode, &bytes, now.is_some()).map_err(|e| why_locked(&e))
    }

    /// O Git não guarda pastas: as que ficaram vazias saem junto com o arquivo.
    fn remove_empty_parents(&self, relative: &Path) {
        for parent in relative.ancestors().skip(1) {
            if parent.as_os_str().is_empty() || std::fs::remove_dir(self.root.join(parent)).is_err()
            {
                return;
            }
        }
    }

    /// Esquece os registros velhos e, uma vez por dia, os objetos que só eles usavam.
    fn clean(&self, all: &mut Records) {
        let now = Utc::now();
        let oldest = now - Duration::days(KEEP_DAYS);
        all.records
            .retain(|r| r.after.as_ref().unwrap_or(&r.before).at > oldest);
        let extra = all.records.len().saturating_sub(MAX_RECORDS);
        all.records.drain(..extra);
        let due = all
            .cleaned_at
            .is_none_or(|at| now - at > Duration::hours(CLEAN_EVERY_HOURS));
        if !due {
            return;
        }
        let first = all.cleaned_at.is_none();
        all.cleaned_at = Some(now);
        if !first {
            let _ = self.drop_unused(&all.records, all.counted.as_ref());
        }
    }

    /// Apaga as referências de `namespace` cuja árvore não está em uso.
    fn drop_refs(&self, namespace: &str, used: &dyn Fn(&str) -> bool) -> Result<()> {
        let refs = text(self.run(&["for-each-ref", "--format=%(refname)", namespace], None)?);
        let gone: String = refs
            .lines()
            .filter(|r| r.rsplit('/').next().is_some_and(|tree| !used(tree)))
            .map(|r| format!("delete {r}\n"))
            .collect();
        if !gone.is_empty() {
            self.run(&["update-ref", "--stdin"], Some(gone.as_bytes()))?;
        }
        Ok(())
    }

    fn drop_unused(&self, records: &[Record], counted: Option<&Snapshot>) -> Result<()> {
        let used: BTreeSet<&str> = records
            .iter()
            .flat_map(|r| [Some(&r.before), r.after.as_ref()])
            .flatten()
            .chain(counted)
            .map(|s| s.tree.as_str())
            .collect();
        self.drop_refs("refs/undo", &|tree| used.contains(tree))?;
        self.run(&["repack", "-a", "-d", "-l", "-q"], None)?;
        self.run(&["prune", "--expire=1.hour.ago"], None)?;
        Ok(())
    }
}

#[derive(Debug)]
struct Change {
    from: Option<Blob>,
    to: Option<Blob>,
}

/// Apaga as fotos de todos os repositórios.
pub fn forget_all(base: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(base) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for dir in entries.flatten().map(|e| e.path()) {
        // Só o que tem a cara das fotos.
        if dir.join("git").is_dir() {
            let lock = lock_for(&dir);
            let _held = hold(&lock);
            std::fs::remove_dir_all(&dir)?;
        }
    }
    Ok(())
}

fn push_path(list: &mut Vec<u8>, path: &str) {
    list.extend_from_slice(path.as_bytes());
    list.push(0);
}

/// Último pedido da aba (um desfazer não conta).
fn index_of_last(records: &[Record], session: Uuid) -> Option<usize> {
    records
        .iter()
        .rposition(|r| r.session == session && r.undo_of.is_none())
}

/// `true` se o último desfazer de `id` não foi, ele mesmo, desfeito.
fn is_undone(records: &[Record], id: Uuid) -> bool {
    records
        .iter()
        .rev()
        .find(|r| r.undo_of == Some(id))
        .is_some_and(|undo| !is_undone(records, undo.id))
}

fn large_changes(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut paths: BTreeSet<&String> = before.large.keys().collect();
    paths.extend(after.large.keys());
    paths
        .into_iter()
        .filter(|p| before.large.get(*p) != after.large.get(*p))
        .cloned()
        .collect()
}

fn clean_title(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = line.chars().take(200).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

/// Por que o arquivo não pôde ser lido ou trocado. No Windows, um programa que está com o
/// arquivo aberto pode impedir as duas coisas.
fn why_locked(err: &io::Error) -> String {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_USER_MAPPED_FILE.
    if cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32 | 33 | 1224)) {
        return tr("está aberto em outro programa ou é só para leitura").to_string();
    }
    err.to_string()
}

/// O arquivo como o Git o guardaria: modo e conteúdo.
fn read_disk(path: &Path) -> io::Result<Option<(String, Vec<u8>)>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    #[cfg(unix)]
    if meta.file_type().is_symlink() {
        use std::os::unix::ffi::OsStrExt;
        let to = std::fs::read_link(path)?;
        return Ok(Some(("120000".into(), to.as_os_str().as_bytes().to_vec())));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    #[cfg(unix)]
    let mode = mode_of(&meta).to_string();
    #[cfg(not(unix))]
    let mode = {
        let _ = &meta;
        "100644".to_string()
    };
    Ok(Some((mode, bytes)))
}

/// Grava num arquivo temporário ao lado e troca de uma vez.
fn write_disk(path: &Path, mode: &str, bytes: &[u8], exists: bool) -> io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.orbit-{}", Uuid::new_v4().simple()));
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if mode == "120000" {
                use std::os::unix::ffi::OsStrExt;
                std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(bytes), &temp)?;
                return std::fs::rename(&temp, path);
            }
            std::fs::write(&temp, bytes)?;
            // Mantém as permissões do arquivo de agora; o Git só guarda se ele executa.
            let old = exists
                .then(|| std::fs::symlink_metadata(path).ok())
                .flatten()
                .filter(|m| m.is_file())
                .map(|m| m.permissions().mode());
            let base = match old {
                Some(old) => old,
                None => std::fs::metadata(&temp)?.permissions().mode(),
            };
            let wanted = if mode == "100755" {
                base | ((base & 0o444) >> 2)
            } else {
                base & !0o111
            };
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(wanted))?;
        }
        #[cfg(not(unix))]
        {
            let _ = exists;
            if mode == "120000" {
                return Err(io::Error::other(tr(
                    "é um atalho, e o Windows não deixa recriar",
                )));
            }
            std::fs::write(&temp, bytes)?;
        }
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Nome da ação ao trazer o resultado de outra worktree ([`UndoRepo::plan_carry`]).
pub fn carry_label(action: &Action) -> String {
    match action {
        Action::Restore => tr("muda").to_string(),
        Action::Remove => tr("sai").to_string(),
        Action::Recreate => tr("arquivo novo").to_string(),
        Action::Merge => tr("junta com o que você mudou").to_string(),
        Action::Blocked(Blocked::ChangedLater) => {
            tr("você mudou as mesmas linhas: fica como está").to_string()
        }
        Action::Blocked(Blocked::Gone) => tr("não está mais guardado: fica como está").to_string(),
        Action::Blocked(Blocked::TooLarge) => action_label(action),
    }
}

/// Nome da ação para a lista de arquivos.
pub fn action_label(action: &Action) -> String {
    match action {
        Action::Restore => tr("volta como era").to_string(),
        Action::Remove => tr("não existia antes: sai").to_string(),
        Action::Recreate => tr("existia antes: volta").to_string(),
        Action::Merge => tr("mudou depois: saem só as linhas do pedido").to_string(),
        Action::Blocked(Blocked::ChangedLater) => {
            tr("mudou depois, nas mesmas linhas: fica como está").to_string()
        }
        Action::Blocked(Blocked::TooLarge) => trf(
            "passa de {mb} MB: fica como está",
            &[("mb", &(MAX_FILE_BYTES / 1024 / 1024))],
        ),
        Action::Blocked(Blocked::Gone) => {
            tr("o conteúdo de antes não está mais guardado: fica como está").to_string()
        }
    }
}

#[cfg(test)]
mod tests;
