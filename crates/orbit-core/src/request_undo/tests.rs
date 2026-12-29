use super::*;

/// Repositório de verdade numa pasta temporária, com as fotos em outra.
struct Lab {
    dir: PathBuf,
    root: PathBuf,
    repo: UndoRepo,
    tab: Uuid,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Lab {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("orbit-undo-{name}-{}", Uuid::new_v4()));
        // Espaço e acento no caminho, como numa pasta de usuário comum.
        let root = dir.join("Loja do João");
        std::fs::create_dir_all(&root).unwrap();
        let root = dunce::canonicalize(&root).unwrap();
        git_in(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "build/\n.env\n").unwrap();
        std::fs::write(root.join("a.txt"), lines(1..=12)).unwrap();
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-qm", "um"]);
        let repo = UndoRepo::open(&dir.join("cópias de segurança"), &root).unwrap();
        Self {
            dir,
            root,
            repo,
            tab: Uuid::new_v4(),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(path)).ok()
    }

    fn begin(&self) -> Uuid {
        self.repo.begin(self.tab, "Codex", Some("pedido")).unwrap()
    }

    fn finish(&self) {
        self.repo.finish(self.tab, Asked::Unknown, false).unwrap();
    }

    fn plan(&self, id: Uuid) -> Plan {
        self.repo.plan(id).unwrap()
    }

    /// Desfaz o que vem marcado.
    fn undo(&self, id: Uuid) -> Report {
        let plan = self.plan(id);
        let paths = plan.files.iter().filter(|f| f.default_on());
        let paths = paths.map(|f| f.path.clone()).collect();
        self.repo.undo(&plan, &paths).unwrap()
    }
}

fn git_in(root: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    clean_env(&mut cmd);
    let out = cmd
        .current_dir(root)
        .args(["-c", "user.name=Ana", "-c", "user.email=ana@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn lines(range: std::ops::RangeInclusive<u32>) -> String {
    range.map(|n| format!("linha {n}\n")).collect()
}

fn actions(plan: &Plan) -> Vec<(&str, &Action, Option<Shared>)> {
    plan.files
        .iter()
        .map(|f| (f.path.as_str(), &f.action, f.shared))
        .collect()
}

#[test]
fn undoes_edits_creations_and_deletions_and_redoes_them() {
    let lab = Lab::new("ida-e-volta");
    lab.write("solto.txt", "ainda fora do git\n");
    let id = lab.begin();
    lab.write("a.txt", "trocado\n");
    lab.write("novo/dentro/c.txt", "criado\n");
    std::fs::remove_file(lab.root.join("b.txt")).unwrap();
    std::fs::remove_file(lab.root.join("solto.txt")).unwrap();
    lab.finish();

    let entries = lab.repo.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].files, entries[0].undone), (4, false));
    assert_eq!(
        actions(&lab.plan(id)),
        [
            ("a.txt", &Action::Restore, None),
            ("b.txt", &Action::Recreate, None),
            ("novo/dentro/c.txt", &Action::Remove, None),
            ("solto.txt", &Action::Recreate, None),
        ]
    );

    let report = lab.undo(id);
    assert_eq!((report.done, report.skipped.len()), (4, 0));
    assert_eq!(lab.read("a.txt").unwrap(), lines(1..=12));
    assert_eq!(lab.read("b.txt").unwrap(), "b\n");
    assert_eq!(lab.read("solto.txt").unwrap(), "ainda fora do git\n");
    assert!(!lab.root.join("novo").exists());
    let entries = lab.repo.list().unwrap();
    assert!(entries[1].undone && entries[0].record.undo_of == Some(id));

    // Desfazer o desfazer traz tudo de volta.
    let report = lab.undo(report.record.unwrap());
    assert_eq!(report.done, 4);
    assert_eq!(lab.read("a.txt").unwrap(), "trocado\n");
    assert_eq!(lab.read("novo/dentro/c.txt").unwrap(), "criado\n");
    assert_eq!((lab.read("b.txt"), lab.read("solto.txt")), (None, None));
    let undone = lab.repo.list().unwrap();
    assert!(!undone.iter().find(|e| e.record.id == id).unwrap().undone);
}

#[test]
fn the_users_git_is_left_alone() {
    let lab = Lab::new("git-intacto");
    lab.write("b.txt", "preparado\n");
    git_in(&lab.root, &["add", "b.txt"]);
    let state = || {
        (
            git_in(&lab.root, &["rev-parse", "HEAD"]),
            git_in(&lab.root, &["for-each-ref"]),
            git_in(&lab.root, &["ls-files", "-s"]),
            git_in(&lab.root, &["count-objects", "-v"]),
            git_in(&lab.root, &["config", "--local", "--list"]),
        )
    };
    let before = state();
    let id = lab.begin();
    lab.write("a.txt", "trocado\n");
    lab.write("b.txt", "outro\n");
    lab.finish();
    assert_eq!(lab.undo(id).done, 2);
    assert_eq!(state(), before);
    // Volta ao que estava na pasta, não ao último commit.
    assert_eq!(lab.read("b.txt").unwrap(), "preparado\n");
}

#[test]
fn later_edits_survive() {
    let lab = Lab::new("depois");
    let id = lab.begin();
    lab.write("a.txt", &lines(1..=12).replace("linha 2\n", "do agente\n"));
    lab.write("b.txt", "do agente\n");
    lab.write("c.txt", "do agente\n");
    lab.finish();
    // A pessoa muda outra linha de a.txt, a mesma linha de b.txt e o arquivo criado.
    let mine = lab.read("a.txt").unwrap().replace("linha 11\n", "minha\n");
    lab.write("a.txt", &mine);
    lab.write("b.txt", "minha\n");
    lab.write("c.txt", "do agente\nminha\n");
    let later = Action::Blocked(Blocked::ChangedLater);
    assert_eq!(
        actions(&lab.plan(id)),
        [
            ("a.txt", &Action::Merge, None),
            ("b.txt", &later, None),
            ("c.txt", &later, None),
        ]
    );
    assert_eq!(lab.undo(id).done, 1);
    let expected = lines(1..=12).replace("linha 11\n", "minha\n");
    assert_eq!(lab.read("a.txt").unwrap(), expected);
    assert_eq!(lab.read("b.txt").unwrap(), "minha\n");
    assert_eq!(lab.read("c.txt").unwrap(), "do agente\nminha\n");
    // O que já voltou não aparece de novo.
    assert_eq!(lab.plan(id).already, 1);
}

#[test]
fn a_file_that_changes_after_the_preview_is_skipped() {
    let lab = Lab::new("corrida");
    let id = lab.begin();
    lab.write("a.txt", "do agente\n");
    lab.write("b.txt", "do agente\n");
    lab.finish();
    let plan = lab.plan(id);
    lab.write("a.txt", "mudou agora\n");
    let all = plan.files.iter().map(|f| f.path.clone()).collect();
    let report = lab.repo.undo(&plan, &all).unwrap();
    assert_eq!((report.done, report.skipped.len()), (1, 1));
    assert_eq!(report.skipped[0].0, "a.txt");
    assert_eq!(lab.read("a.txt").unwrap(), "mudou agora\n");
}

#[test]
fn work_of_another_agent_or_of_the_user_is_not_picked() {
    let lab = Lab::new("juntos");
    let other = Uuid::new_v4();
    let id = lab.begin();
    lab.write("antes.txt", "só deste\n");
    lab.repo.begin(other, "Claude", None).unwrap();
    lab.write("junto.txt", "de um dos dois\n");
    lab.write("meu.txt", "salvo no editor\n");
    let mine = lab.root.join("meu.txt");
    lab.repo.saved_by_user(&mine).unwrap();
    lab.repo.finish(other, Asked::Unknown, true).unwrap();
    lab.write("sozinho.txt", "o outro já acabou\n");
    lab.finish();
    let plan = lab.plan(id);
    let shared: Vec<_> = plan
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.shared, f.default_on()))
        .collect();
    assert_eq!(
        shared,
        [
            ("antes.txt", None, true),
            ("junto.txt", Some(Shared::OtherAgent), false),
            ("meu.txt", Some(Shared::You), false),
            ("sozinho.txt", None, true),
        ]
    );
}

#[test]
fn ignored_large_and_nested_repositories_stay_out() {
    let lab = Lab::new("fora");
    lab.write(".env", "CHAVE=1\n");
    lab.write("outro/x.txt", "x\n");
    git_in(&lab.root.join("outro"), &["init", "-q"]);
    let id = lab.begin();
    lab.write(".env", "CHAVE=2\n");
    lab.write("build/saida.o", "gerado\n");
    lab.write("outro/x.txt", "y\n");
    let big = std::fs::File::create(lab.root.join("video.bin")).unwrap();
    big.set_len(MAX_FILE_BYTES + 1).unwrap();
    lab.write("a.txt", "do agente\n");
    lab.finish();
    let large = Action::Blocked(Blocked::TooLarge);
    assert_eq!(
        actions(&lab.plan(id)),
        [
            ("a.txt", &Action::Restore, None),
            ("video.bin", &large, None)
        ]
    );
    assert_eq!(lab.undo(id).done, 1);
    assert_eq!(lab.read(".env").unwrap(), "CHAVE=2\n");
    assert!(lab.root.join("video.bin").exists() && lab.root.join("build/saida.o").exists());
    // Nada do que é ignorado foi copiado.
    let copied = text(lab.repo.run(&["ls-files"], None).unwrap());
    assert!(!copied.contains(".env") && !copied.contains("build"));
}

#[test]
fn bytes_come_back_exactly() {
    let lab = Lab::new("bytes");
    git_in(&lab.root, &["config", "core.autocrlf", "true"]);
    lab.write(".gitattributes", "*.txt text\n");
    let mixed = "um\r\ndois\ntr\u{ea}s\r\n";
    lab.write("misto.txt", mixed);
    std::fs::write(lab.root.join("bin.dat"), [0u8, 13, 10, 255, 10]).unwrap();
    let id = lab.begin();
    lab.write("misto.txt", "outro\n");
    std::fs::write(lab.root.join("bin.dat"), [1u8]).unwrap();
    lab.finish();
    assert_eq!(lab.undo(id).done, 2);
    assert_eq!(lab.read("misto.txt").unwrap(), mixed);
    let bin = std::fs::read(lab.root.join("bin.dat")).unwrap();
    assert_eq!(bin, [0u8, 13, 10, 255, 10]);
}

#[cfg(unix)]
#[test]
fn links_and_the_executable_bit_come_back() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let lab = Lab::new("unix");
    let script = lab.root.join("roda.sh");
    lab.write("roda.sh", "#!/bin/sh\n");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink("a.txt", lab.root.join("atalho")).unwrap();
    let fora = lab.dir.join("fora");
    std::fs::create_dir_all(&fora).unwrap();
    lab.write("pasta/x.txt", "x\n");
    let id = lab.begin();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::remove_file(lab.root.join("atalho")).unwrap();
    symlink("b.txt", lab.root.join("atalho")).unwrap();
    std::fs::remove_dir_all(lab.root.join("pasta")).unwrap();
    lab.finish();
    // A pasta virou um atalho para fora do projeto: nada pode ser escrito lá.
    symlink(&fora, lab.root.join("pasta")).unwrap();
    let report = lab.undo(id);
    let mode = std::fs::metadata(&script).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    let link = std::fs::read_link(lab.root.join("atalho")).unwrap();
    assert_eq!(link, Path::new("a.txt"));
    assert_eq!(report.done, 2);
    assert_eq!(report.skipped[0].0, "pasta/x.txt");
    assert!(!fora.join("x.txt").exists());
}

#[test]
fn requests_follow_the_tab() {
    let lab = Lab::new("abas");
    // Sem mudança não entra na lista.
    lab.begin();
    lab.finish();
    let first = lab.repo.begin(lab.tab, "Codex", None).unwrap();
    lab.write("a.txt", "1\n");
    lab.finish();
    // A pessoa mexe depois: um aviso repetido não leva a mudança para o pedido.
    lab.write("b.txt", "minha\n");
    lab.finish();
    assert_eq!(lab.plan(first).files.len(), 1);
    lab.write("b.txt", "b\n");
    // Um Enter que só aprovou algo continua o mesmo pedido.
    lab.repo.begin(lab.tab, "Codex", None).unwrap();
    lab.write("c.txt", "2\n");
    lab.repo.finish(lab.tab, Asked::Same, true).unwrap();
    // Um pedido que ficou sem aviso de fim acaba quando o próximo começa.
    let open = lab.repo.begin(lab.tab, "Codex", None).unwrap();
    lab.write("d.txt", "3\n");
    assert_eq!(lab.plan(open).files.len(), 1);
    lab.repo.begin(lab.tab, "Codex", None).unwrap();
    let title = "  um\n pedido ".to_string();
    lab.write("e.txt", "4\n");
    lab.repo.finish(lab.tab, Asked::New(title), true).unwrap();
    let list = lab.repo.list().unwrap();
    let seen: Vec<_> = list
        .iter()
        .map(|e| (e.record.title.as_deref(), e.files))
        .collect();
    assert_eq!(seen, [(Some("um pedido"), 1), (None, 1), (None, 2)]);
}

#[test]
fn a_request_cut_by_closing_orbit_is_not_picked() {
    let lab = Lab::new("fechou");
    let id = lab.begin();
    lab.write("a.txt", "do agente\n");
    lab.write("meu.txt", "feito com o Orbit fechado\n");
    // A aba reabre com o mesmo id; outra aba não interfere.
    lab.repo.open_tab(Uuid::new_v4()).unwrap();
    assert!(!lab.plan(id).record.interrupted);
    lab.repo.open_tab(lab.tab).unwrap();
    let plan = lab.plan(id);
    assert!(plan.record.interrupted && plan.record.after.is_some());
    assert!(plan
        .files
        .iter()
        .all(|f| f.shared == Some(Shared::Interrupted) && !f.default_on()));
    // Um pedido terminado não é reaberto.
    let id = lab.begin();
    lab.write("b.txt", "do agente\n");
    lab.finish();
    lab.repo.open_tab(lab.tab).unwrap();
    assert!(lab.plan(id).files[0].default_on());
}

#[test]
fn says_when_the_branch_or_the_commits_changed() {
    let lab = Lab::new("branch");
    let id = lab.begin();
    lab.write("a.txt", "do agente\n");
    git_in(&lab.root, &["commit", "-qam", "do agente"]);
    lab.finish();
    let plan = lab.plan(id);
    assert!(plan.committed && plan.other_branch.is_none());
    git_in(&lab.root, &["switch", "-qc", "outra"]);
    let names = Some(("main".to_string(), "outra".to_string()));
    assert_eq!(lab.plan(id).other_branch, names);
    // Trocar de branch durante o pedido: nada vem marcado.
    let id = lab.begin();
    git_in(&lab.root, &["switch", "-q", "main"]);
    git_in(&lab.root, &["reset", "-q", "--hard", "HEAD~1"]);
    lab.finish();
    let plan = lab.plan(id);
    assert!(!plan.files.is_empty() && plan.files.iter().all(|f| !f.default_on()));
}

#[test]
fn old_records_and_their_copies_are_dropped() {
    let lab = Lab::new("limpeza");
    let id = lab.begin();
    lab.write("a.txt", "do agente\n");
    lab.finish();
    let mut all = lab.repo.load();
    let long_ago = Utc::now() - Duration::days(KEEP_DAYS + 1);
    all.cleaned_at = Some(long_ago);
    all.records[0].before.at = long_ago;
    all.records[0].after.as_mut().unwrap().at = long_ago;
    lab.repo.save(&mut all).unwrap();
    let keep = lab.begin();
    assert_eq!(lab.repo.plan(id), Err(UndoError::NotFound));
    let refs = text(lab.repo.run(&["for-each-ref"], None).unwrap());
    assert_eq!(refs.lines().count(), 1);
    lab.write("a.txt", "de novo\n");
    lab.finish();
    assert_eq!(lab.undo(keep).done, 1);
    assert_eq!(lab.read("a.txt").unwrap(), "do agente\n");
    // Apagar tudo some com as pastas das fotos e não toca no projeto.
    forget_all(&lab.dir.join("cópias de segurança")).unwrap();
    assert!(!lab.repo.dir.exists() && lab.root.join("a.txt").exists());
}

#[test]
fn folders_outside_a_repository_are_refused() {
    let dir = std::env::temp_dir().join(format!("orbit-undo-solta-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let opened = UndoRepo::open(&dir.join("fotos"), &dir);
    assert!(matches!(
        opened,
        Err(UndoError::Git(GitError::NotARepository))
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_with_spaces_and_accents_work_and_clean_files_are_not_copied() {
    let lab = Lab::new("nomes");
    lab.write("Relatório de março.txt", "antes\n");
    lab.write("ação & reação/não 100%.txt", "antes\n");
    let id = lab.begin();
    lab.write("Relatório de março.txt", "depois\n");
    std::fs::remove_dir_all(lab.root.join("ação & reação")).unwrap();
    lab.write("日本語/ファイル.txt", "novo\n");
    lab.finish();
    let report = lab.undo(id);
    assert_eq!((report.done, report.skipped), (3, Vec::new()));
    assert_eq!(lab.read("Relatório de março.txt").unwrap(), "antes\n");
    assert_eq!(lab.read("ação & reação/não 100%.txt").unwrap(), "antes\n");
    assert!(!lab.root.join("日本語").exists());
    // a.txt está no Git da pessoa: a foto aponta para ele em vez de copiar.
    let oid = text(lab.repo.user(&["rev-parse", "HEAD:a.txt"]).unwrap());
    let copy = lab.repo.git_dir().join("objects").join(&oid[..2]);
    assert!(!copy.join(&oid[2..]).exists());
}

#[test]
fn windows_line_endings_survive_a_merge() {
    let lab = Lab::new("crlf");
    git_in(&lab.root, &["config", "core.autocrlf", "true"]);
    let crlf = lines(1..=12).replace('\n', "\r\n");
    lab.write("a.txt", &crlf);
    let id = lab.begin();
    lab.write("a.txt", &crlf.replace("linha 2\r\n", "do agente\r\n"));
    lab.finish();
    let mine = lab
        .read("a.txt")
        .unwrap()
        .replace("linha 11\r\n", "minha\r\n");
    lab.write("a.txt", &mine);
    assert_eq!(lab.plan(id).files[0].action, Action::Merge);
    assert_eq!(lab.undo(id).done, 1);
    let expected = crlf.replace("linha 11\r\n", "minha\r\n");
    assert_eq!(lab.read("a.txt").unwrap(), expected);
}

#[test]
fn paths_longer_than_the_old_windows_limit_come_back() {
    let lab = Lab::new("longo");
    let deep = format!("{}arquivo.txt", "uma-pasta-com-nome-comprido/".repeat(12));
    assert!(lab.root.join(&deep).as_os_str().len() > 330);
    lab.write(&deep, "antes\n");
    let id = lab.begin();
    lab.write(&deep, "depois\n");
    let created = deep.replace("arquivo", "criado");
    lab.write(&created, "novo\n");
    lab.finish();
    let report = lab.undo(id);
    assert_eq!((report.done, report.skipped), (2, Vec::new()));
    assert_eq!(lab.read(&deep).unwrap(), "antes\n");
    assert_eq!(lab.read(&created), None);
}

/// Um programa pode abrir o arquivo sem deixar mais ninguém ler (`share` 0) ou deixando ler e
/// não trocar (`share` 1, como muitos editores).
#[cfg(windows)]
#[test]
fn a_file_held_by_another_program_is_left_alone() {
    use std::os::windows::fs::OpenOptionsExt;
    for share in [0, 1] {
        let lab = Lab::new("preso");
        let hold = |path: &str| {
            let mut options = std::fs::OpenOptions::new();
            options.read(true).share_mode(share);
            options.open(lab.root.join(path)).unwrap()
        };
        let id = lab.begin();
        lab.write("a.txt", "do agente\n");
        lab.write("b.txt", "do agente\n");
        lab.write("novo.txt", "do agente\n");
        lab.finish();
        let held = [hold("a.txt"), hold("novo.txt")];
        let report = lab.undo(id);
        assert_eq!(report.done, 1, "{report:?}");
        let skipped: Vec<_> = report.skipped.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(skipped, ["a.txt", "novo.txt"], "{report:?}");
        assert!(report
            .skipped
            .iter()
            .all(|(_, why)| why.contains("outro programa")));
        drop(held);
        assert_eq!(lab.read("a.txt").unwrap(), "do agente\n");
        assert_eq!(lab.read("b.txt").unwrap(), "b\n");
        // Nada sobra na pasta, e com o arquivo livre dá para terminar.
        let names = std::fs::read_dir(&lab.root).unwrap().flatten();
        assert!(!names
            .into_iter()
            .any(|e| e.file_name().to_string_lossy().contains(".orbit-")));
        assert_eq!(lab.undo(id).done, 2);
        assert_eq!(lab.read("a.txt").unwrap(), lines(1..=12));
        assert!(!lab.root.join("novo.txt").exists());
    }
}

/// Preso na hora da foto, o arquivo não pode parecer apagado pelo pedido.
#[cfg(windows)]
#[test]
fn a_file_held_during_the_snapshot_does_not_look_deleted() {
    use std::os::windows::fs::OpenOptionsExt;
    let lab = Lab::new("preso-na-foto");
    let id = lab.begin();
    lab.write("b.txt", "do agente\n");
    let path = lab.root.join("a.txt");
    // Muda a data, para o Git querer ler o arquivo de novo.
    std::fs::write(&path, lines(1..=12)).unwrap();
    let mut options = std::fs::OpenOptions::new();
    let held = options.read(true).share_mode(0).open(&path).unwrap();
    lab.finish();
    let plan = lab.plan(id);
    let paths: Vec<_> = plan.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["b.txt"]);
    drop(held);
    assert_eq!(lab.undo(id).done, 1);
}

#[test]
fn the_result_of_another_worktree_is_carried_and_can_be_undone() {
    let lab = Lab::new("trazer");
    // O git do Windows costuma vir com isto ligado, e o teste escreve com LF.
    git_in(&lab.root, &["config", "core.autocrlf", "false"]);
    let other = lab.dir.join("outra árvore");
    let path = other.to_string_lossy().into_owned();
    git_in(&lab.root, &["worktree", "add", "-q", "-b", "agente", &path]);
    let there = lab.repo.beside(&other);
    let start = there.capture().unwrap();
    // O agente muda, cria, apaga e até faz um commit na worktree dele.
    let changed = lines(1..=12).replace("linha 2\n", "do agente\n");
    std::fs::write(other.join("a.txt"), changed).unwrap();
    std::fs::write(other.join("novo.txt"), "novo\n").unwrap();
    git_in(&other, &["add", "."]);
    git_in(&other, &["commit", "-qm", "do agente"]);
    std::fs::remove_file(other.join("b.txt")).unwrap();
    let result = there.capture().unwrap();
    let seen: Vec<_> = there.compare(&start, &result).unwrap();
    let seen: Vec<_> = seen
        .iter()
        .map(|f| (f.path.as_str(), f.added, f.removed))
        .collect();
    assert_eq!(seen, [("a.txt", 1, 1), ("b.txt", 0, 1), ("novo.txt", 1, 0)]);
    let diff = there.file_diff(&start, &result, "a.txt").unwrap();
    assert_eq!((diff.added(), diff.removed()), (1, 1));

    // Na pasta principal a pessoa mexeu em outra linha e está num arquivo que não junta.
    lab.write("a.txt", &lines(1..=12).replace("linha 11\n", "minha\n"));
    lab.write("novo.txt", "outro com o mesmo nome\n");
    let plan = |tab| {
        lab.repo
            .plan_carry(tab, "claude", "a tarefa", &start, &result)
            .unwrap()
    };
    let plan = plan(lab.tab);
    let later = Action::Blocked(Blocked::ChangedLater);
    assert_eq!(
        actions(&plan),
        [
            ("a.txt", &Action::Merge, None),
            ("b.txt", &Action::Remove, None),
            ("novo.txt", &later, None),
        ]
    );
    // A worktree pode sair: o resultado está guardado.
    git_in(&lab.root, &["worktree", "remove", "--force", &path]);
    there.forget_index();
    let paths = plan.files.iter().map(|f| f.path.clone()).collect();
    let report = lab.repo.undo(&plan, &paths).unwrap();
    assert_eq!(report.done, 2);
    let both = lines(1..=12)
        .replace("linha 2\n", "do agente\n")
        .replace("linha 11\n", "minha\n");
    assert_eq!(lab.read("a.txt").unwrap(), both);
    assert_eq!(lab.read("novo.txt").unwrap(), "outro com o mesmo nome\n");
    let entry = &lab.repo.list().unwrap()[0];
    assert_eq!(entry.record.title.as_deref(), Some("a tarefa"));
    assert_eq!(entry.record.undo_of, None);
    lab.undo(entry.record.id);
    assert!(lab.read("a.txt").unwrap().contains("linha 2\n"));
    assert!(lab.read("b.txt").is_some());
}

#[test]
fn a_worktree_index_that_lost_its_objects_is_rebuilt() {
    let lab = Lab::new("índice");
    let there = lab.repo.beside(&lab.root);
    lab.write("solto.txt", "só aqui\n");
    let first = there.capture().unwrap();
    // Solta a foto e limpa: o índice da worktree aponta para objetos que sumiram.
    lab.repo.keep_only(&BTreeSet::new()).unwrap();
    lab.repo.run(&["prune", "--expire=now"], None).unwrap();
    assert!(
        lab.repo
            .missing(&BTreeSet::from([first.tree.as_str()]))
            .unwrap()
            .len()
            == 1
    );
    lab.write("mais.txt", "outro\n");
    let second = there.capture().unwrap();
    assert!(there.blob_in(&second.tree, "solto.txt").unwrap().is_some());
}

fn commit_as_ana(lab: &Lab, message: &str) -> String {
    git_in(&lab.root, &["config", "user.email", "ana@example.com"]);
    git_in(&lab.root, &["add", "-A"]);
    git_in(&lab.root, &["commit", "-qm", message]);
    git_in(&lab.root, &["rev-parse", "HEAD"]).trim().to_string()
}

#[test]
fn an_agent_delta_reports_its_commit_and_edits_only_once() {
    let lab = Lab::new("delta-commit");
    lab.begin();
    lab.write("c.txt", "one\ntwo\n");
    let oid = commit_as_ana(&lab, "agent");
    lab.finish();
    let delta = lab.repo.take_agent_delta(lab.tab).unwrap().unwrap();
    assert_eq!(delta.commits, vec![oid]);
    assert_eq!(
        (delta.files[0].path.as_str(), delta.files[0].added),
        ("c.txt", 2)
    );
    let again = lab.repo.take_agent_delta(lab.tab).unwrap().unwrap();
    assert!(again.files.is_empty() && again.commits.is_empty());
}

#[test]
fn overlapping_agents_count_each_change_once() {
    let lab = Lab::new("delta-overlap");
    let other = Uuid::new_v4();
    lab.begin();
    lab.repo.begin(other, "Claude", None).unwrap();
    lab.write("c.txt", "one\n");
    lab.finish();
    lab.repo.finish(other, Asked::Unknown, false).unwrap();
    let first = lab.repo.take_agent_delta(lab.tab).unwrap().unwrap();
    let second = lab.repo.take_agent_delta(other).unwrap().unwrap();
    assert_eq!((first.files.len(), second.files.len()), (1, 0));
}

#[test]
fn commits_brought_from_elsewhere_drop_the_tree_changes() {
    let lab = Lab::new("delta-pull");
    lab.begin();
    lab.write("theirs.txt", "x\n");
    git_in(&lab.root, &["config", "user.email", "ana@example.com"]);
    git_in(&lab.root, &["add", "-A"]);
    git_in(
        &lab.root,
        &["commit", "-qm", "old", "--date=2001-01-01T00:00:00Z"],
    );
    lab.finish();
    let delta = lab.repo.take_agent_delta(lab.tab).unwrap().unwrap();
    assert!(delta.files.is_empty() && delta.commits.is_empty());
}
