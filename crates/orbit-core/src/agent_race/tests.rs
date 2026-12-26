use super::*;
use std::process::Command;

struct Lab {
    dir: PathBuf,
    root: PathBuf,
    races: Races,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn lab(name: &str) -> Lab {
    let dir = std::env::temp_dir().join(format!("orbit-race-{name}-{}", Uuid::new_v4()));
    let root = dir.join("Loja do João");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let dir = dunce::canonicalize(&dir).unwrap();
    let root = dir.join("Loja do João");
    git_in(&root, &["init", "-q", "-b", "main"]);
    // O git do Windows costuma vir com isto ligado, e os testes escrevem com LF.
    git_in(&root, &["config", "core.autocrlf", "false"]);
    std::fs::write(root.join(".gitignore"), ".env\ndist/\n").unwrap();
    std::fs::write(root.join("src/a.txt"), "um\ndois\ntrês\nquatro\n").unwrap();
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-qm", "um"]);
    std::fs::write(root.join(".env"), "CHAVE=1\n").unwrap();
    let races = Races::new(&dir.join("config"));
    Lab { dir, root, races }
}

fn two(lab: &Lab) -> Race {
    let agents = [AgentKind::Claude, AgentKind::Claude];
    let made = lab
        .races
        .create(&lab.root.join("src"), &agents, " a tarefa ", ".env");
    let (race, copied) = made.unwrap();
    assert_eq!(copied, 1);
    race
}

fn worktrees(root: &Path) -> usize {
    git_in(root, &["worktree", "list"]).lines().count()
}

#[test]
fn each_agent_gets_a_worktree_and_results_are_compared() {
    let lab = lab("compara");
    let race = two(&lab);
    assert_eq!(race.task, "a tarefa");
    assert_eq!(race.root, lab.root);
    let [one, other] = &race.runners[..] else {
        panic!("dois agentes")
    };
    assert_ne!(one.isolation.worktree, other.isolation.worktree);
    assert!(one.start_dir.ends_with("src") && one.isolation.worktree.join(".env").exists());
    assert_eq!(
        (race.name(one.id), race.name(other.id)),
        ("claude 1".into(), "claude 2".into())
    );
    std::fs::write(one.start_dir.join("a.txt"), "um\nDOIS\ntrês\nquatro\n").unwrap();
    std::fs::write(other.start_dir.join("b.txt"), "b\n").unwrap();
    let (race, standings) = lab.races.refresh(race.id).unwrap();
    let seen: Vec<_> = standings
        .iter()
        .map(|s| (s.files[0].path.as_str(), s.added(), s.removed()))
        .collect();
    // O .env foi junto e não conta como mudança do agente.
    assert_eq!(seen, [("src/a.txt", 1, 1), ("src/b.txt", 1, 0)]);
    assert!(standings.iter().all(|s| s.files.len() == 1));
    let diff = lab.races.file_diff(&race, one.id, "src/a.txt").unwrap();
    assert_eq!((diff.added(), diff.removed()), (1, 1));
    // O projeto não mudou.
    assert_eq!(git_in(&lab.root, &["status", "--porcelain"]), "");
}

#[test]
fn picking_one_and_dropping_all_keeps_every_result() {
    let lab = lab("escolhe");
    let race = two(&lab);
    let (one, other) = (race.runners[0].clone(), race.runners[1].clone());
    std::fs::write(one.start_dir.join("a.txt"), "um\nDOIS\ntrês\nquatro\n").unwrap();
    std::fs::write(other.start_dir.join("b.txt"), "b\n").unwrap();
    git_in(&other.isolation.worktree, &["add", "."]);
    git_in(&other.isolation.worktree, &["commit", "-qm", "do agente"]);
    // A pessoa mexeu no mesmo arquivo, em outra linha.
    let mine = "um\ndois\ntrês\nminha\n";
    std::fs::write(lab.root.join("src/a.txt"), mine).unwrap();

    // Sem commits, a branch sai junto; com commits, fica.
    let dropped = lab.races.drop_runner(race.id, one.id).unwrap();
    assert_eq!(dropped.kept_branch, None);
    let dropped = lab.races.drop_runner(race.id, other.id).unwrap();
    assert_eq!(dropped.kept_branch, Some(other.isolation.branch.clone()));
    assert!(!one.isolation.worktree.exists() && !other.isolation.worktree.exists());
    assert_eq!(worktrees(&lab.root), 1);
    let branches = git_in(&lab.root, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches.trim(), format!("main\n{}", other.isolation.branch));
    // Fechar de novo não é erro.
    let again = lab.races.drop_runner(race.id, one.id).unwrap();
    assert_eq!(again, Dropped::default());

    // Os dois resultados ainda podem vir, e cada um pode ser desfeito.
    let plan = lab.races.plan(race.id, one.id).unwrap();
    assert!(plan.carry);
    let report = lab.races.bring(race.id, one.id, &plan).unwrap();
    assert_eq!(report.done, 1);
    let read = |p: &str| std::fs::read_to_string(lab.root.join(p)).unwrap();
    assert_eq!(read("src/a.txt"), "um\nDOIS\ntrês\nminha\n");
    let plan = lab.races.plan(race.id, other.id).unwrap();
    lab.races.bring(race.id, other.id, &plan).unwrap();
    assert_eq!(read("src/b.txt"), "b\n");
    let race = &lab.races.list(&lab.root)[0];
    assert_eq!(race.chosen, Some(other.id));
    let undo = UndoRepo::open(&request_undo::undo_dir(&lab.races.config_dir), &lab.root).unwrap();
    assert_eq!(undo.list().unwrap().len(), 2);
}

#[test]
fn line_endings_of_the_new_worktree_do_not_get_in_the_way() {
    let lab = lab("quebras");
    // O arquivo está com LF na pasta e o git do projeto escreve CRLF ao criar a worktree.
    git_in(&lab.root, &["config", "core.autocrlf", "true"]);
    let race = two(&lab);
    let (one, other) = (&race.runners[0], &race.runners[1]);
    let file = one.start_dir.join("a.txt");
    let there = std::fs::read_to_string(&file).unwrap();
    assert!(there.contains("um\r\n"));
    std::fs::write(&file, there.replace("dois", "DOIS")).unwrap();
    let plan = lab.races.plan(race.id, one.id).unwrap();
    lab.races.bring(race.id, one.id, &plan).unwrap();
    let read = || std::fs::read_to_string(lab.root.join("src/a.txt")).unwrap();
    assert_eq!(read(), "um\nDOIS\ntrês\nquatro\n");
    // E junta com uma mudança da pessoa em outra linha.
    std::fs::write(other.start_dir.join("a.txt"), there.replace("quatro", "4")).unwrap();
    let plan = lab.races.plan(race.id, other.id).unwrap();
    lab.races.bring(race.id, other.id, &plan).unwrap();
    assert_eq!(read(), "um\nDOIS\ntrês\n4\n");
}

#[test]
fn a_worktree_removed_outside_keeps_its_last_result() {
    let lab = lab("por-fora");
    let race = two(&lab);
    let one = &race.runners[0];
    std::fs::write(one.start_dir.join("b.txt"), "b\n").unwrap();
    lab.races.refresh(race.id).unwrap();
    std::fs::remove_dir_all(&one.isolation.worktree).unwrap();
    let (race, standings) = lab.races.refresh(race.id).unwrap();
    assert!(race.runners[0].removed && !race.runners[1].removed);
    assert_eq!(standings[0].files.len(), 1);
}

#[test]
fn a_failed_start_leaves_nothing_behind() {
    let lab = lab("falha");
    let none = lab.races.create(&lab.root, &[AgentKind::Claude], "t", "");
    assert!(none.is_err());
    // A pasta das fotos não pode ser criada: as worktrees já feitas saem.
    std::fs::write(&lab.races.config_dir, "um arquivo").unwrap();
    let agents = [AgentKind::Claude, AgentKind::Codex];
    assert!(lab.races.create(&lab.root, &agents, "t", "").is_err());
    assert_eq!(worktrees(&lab.root), 1);
    let branches = git_in(&lab.root, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches.trim(), "main");
}

#[test]
fn old_races_leave_only_after_their_worktrees() {
    let lab = lab("velhas");
    let race = two(&lab);
    let old = Utc::now() - Duration::days(KEEP_DAYS + 1);
    lab.races.update(race.id, |r| r.created = old).unwrap();
    assert_eq!(lab.races.list(&lab.root).len(), 1);
    for runner in &race.runners {
        lab.races.drop_runner(race.id, runner.id).unwrap();
    }
    assert!(lab.races.list(&lab.root).is_empty());
}

/// No Windows, um programa na pasta impede que ela saia: nada pode ser apagado pela metade.
#[cfg(windows)]
#[test]
fn a_program_inside_the_worktree_keeps_it_whole() {
    let lab = lab("em-uso");
    let race = two(&lab);
    let one = &race.runners[0];
    let mut inside = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(&one.isolation.worktree)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let kept = lab.races.drop_runner(race.id, one.id);
    assert!(kept.is_err(), "{kept:?}");
    assert!(one.start_dir.join("a.txt").exists());
    assert!(one.isolation.worktree.join(".env").exists());
    assert_eq!(worktrees(&lab.root), 3);
    inside.kill().unwrap();
    inside.wait().unwrap();
    lab.races.drop_runner(race.id, one.id).unwrap();
    assert!(!one.isolation.worktree.exists());
}

#[test]
fn a_saved_race_with_a_removed_agent_still_loads() {
    let json = r#"{"id":"00000000-0000-0000-0000-000000000001","task":"t",
        "created":"2026-12-26T00:00:00Z","root":"/tmp","runners":[{"agent":"Gemini"}]}"#;
    let race: Race = serde_json::from_str(json).unwrap();
    assert!(race.runners.is_empty());
}
