use super::*;
use std::fs;

struct Lab {
    base: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl Lab {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!("orbit-lib-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(base.join("casa/loja/.git")).unwrap();
        let base = dunce::canonicalize(base).unwrap();
        Self {
            home: base.join("casa"),
            project: base.join("casa/loja"),
            base,
        }
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn scan(&self) -> Library {
        scan(Some(&self.project), &Homes::under(&self.home))
    }

    fn place(&self, kind: Kind, scope: Scope, agent: AgentKind) -> Place {
        let library = self.scan();
        let mut found = library.places.into_iter();
        found
            .find(|p| {
                p.kind == kind && p.scope == scope && p.agents.contains(&agent) && p.can_create
            })
            .unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn brief(library: &Library, kind: Kind) -> Vec<(Scope, Vec<AgentKind>, &str)> {
    let items = library.items.iter().filter(|i| i.kind == kind);
    items
        .map(|i| (i.scope, i.agents.clone(), i.name.as_str()))
        .collect()
}

const HEADER: &str = "---\nname: NOME\ndescription: Faz algo\n---\ncorpo\n";

fn header(name: &str) -> String {
    HEADER.replace("NOME", name)
}

#[test]
fn each_agent_finds_its_own_folders() {
    let lab = Lab::new("pastas");
    for (path, name) in [
        ("loja/.claude/skills/a/SKILL.md", "a"),
        ("loja/.agents/skills/b/SKILL.md", "b"),
        (".claude/skills/d/SKILL.md", "d"),
        (".agents/skills/e/SKILL.md", "e"),
        (".gemini/config/skills/f/SKILL.md", "f"),
        ("loja/.claude/agents/sub/g.md", "g"),
        ("loja/.agents/agents/i/agent.md", "i"),
        (".claude/agents/j.md", "j"),
    ] {
        lab.write(path, &header(name));
    }
    let codex = "name = \"k\"\ndescription = \"x\"\ndeveloper_instructions = \"y\"\n";
    lab.write("loja/.codex/agents/k.toml", codex);
    lab.write("loja/.claude/skills/sem-arquivo/leia.txt", "x");
    lab.write("loja/.claude/skills/.oculta/SKILL.md", &header("oculta"));

    let library = lab.scan();
    let shared = vec![Codex, Agy];
    use Scope::{Project, User};
    assert_eq!(
        brief(&library, Kind::Skill),
        [
            (Project, vec![Claude], "a"),
            (Project, shared.clone(), "b"),
            (User, vec![Claude], "d"),
            (User, shared, "e"),
            (User, vec![Agy], "f"),
        ]
    );
    assert_eq!(
        brief(&library, Kind::Agent),
        [
            (Project, vec![Claude], "g"),
            (Project, vec![Codex], "k"),
            (Project, vec![Agy], "i"),
            (User, vec![Claude], "j"),
        ]
    );
    assert!(library.items.iter().all(|i| i.problem.is_none()));
}

#[test]
fn commands_carry_their_folder_in_the_name() {
    let lab = Lab::new("comandos");
    lab.write("loja/.claude/commands/git/commit.md", "faz o commit");
    lab.write(".codex/prompts/velho.md", "x");
    let library = lab.scan();
    let names: Vec<_> = brief(&library, Kind::Command)
        .into_iter()
        .map(|(_, _, name)| name)
        .collect();
    assert_eq!(names, ["git:commit", "velho"]);
}

#[test]
fn the_project_goes_up_to_the_repository_and_never_into_the_home_folder() {
    let lab = Lab::new("raiz");
    lab.write("loja/.claude/skills/raiz/SKILL.md", &header("raiz"));
    lab.write(".claude/skills/minha/SKILL.md", &header("minha"));
    let inside = lab.project.join("app/web");
    fs::create_dir_all(&inside).unwrap();
    let homes = Homes::under(&lab.home);

    assert_eq!(
        project_dirs(&inside, &lab.home),
        [inside.clone(), lab.project.join("app"), lab.project.clone()]
    );
    let library = scan(Some(&inside), &homes);
    let found = brief(&library, Kind::Skill);
    assert_eq!(found[0], (Scope::Project, vec![Claude], "raiz"));
    assert_eq!(found[1], (Scope::User, vec![Claude], "minha"));
    // Um item novo vai para a pasta aberta.
    let new = library.places.iter().find(|p| p.can_create).unwrap();
    assert_eq!(new.path, inside.join(".claude/skills"));

    // Aberto na própria pasta do usuário, nada vira "do projeto".
    let library = scan(Some(&lab.home), &homes);
    assert!(library.items.iter().all(|i| i.scope == Scope::User));
    assert!(library.project.is_none());
    assert_eq!(scan(None, &homes).items.len(), 1);
}

#[test]
fn files_an_agent_would_ignore_say_why() {
    let lab = Lab::new("problemas");
    lab.write(
        "loja/.claude/agents/sem-nome.md",
        "---\ndescription: x\n---\n",
    );
    lab.write("loja/.claude/agents/sem-texto.md", "---\nname: b\n---\n");
    lab.write("loja/.claude/skills/muda/SKILL.md", "# Sem cabeçalho");
    lab.write("loja/.codex/agents/quebrado.toml", "name = ");
    let library = lab.scan();
    let problem = |name: &str| {
        let item = library.items.iter().find(|i| i.name == name);
        item.unwrap_or_else(|| panic!("{name}")).problem
    };
    assert_eq!(problem("sem-nome"), Some(Problem::NoName));
    assert_eq!(problem("b"), Some(Problem::NoDescription));
    assert_eq!(problem("muda"), Some(Problem::NoDescription));
    assert_eq!(problem("quebrado"), Some(Problem::Invalid));
}

#[test]
fn the_same_name_in_both_levels_marks_the_one_claude_leaves_out() {
    let lab = Lab::new("mesmo-nome");
    for path in ["skills/x/SKILL.md", "agents/x.md"] {
        lab.write(&format!("loja/.claude/{path}"), &header("x"));
        lab.write(&format!(".claude/{path}"), &header("x"));
    }
    let library = lab.scan();
    let out: Vec<_> = library.items.iter().filter(|i| i.shadowed).collect();
    let out: Vec<_> = out.iter().map(|i| (i.kind, i.scope)).collect();
    assert_eq!(
        out,
        [(Kind::Skill, Scope::Project), (Kind::Agent, Scope::User)]
    );
}

#[test]
fn claude_reads_agents_md_only_without_a_claude_md() {
    let lab = Lab::new("agents-md");
    lab.write("loja/AGENTS.md", "# Regras da loja\n");
    let item = lab.scan().items.remove(0);
    assert_eq!(item.agents, [Claude, Codex, Agy]);
    assert_eq!(item.description, "Regras da loja");
    lab.write("loja/CLAUDE.md", "@AGENTS.md\n");
    let library = lab.scan();
    let agents = library.items.iter().find(|i| i.name == "AGENTS.md");
    assert_eq!(agents.unwrap().agents, [Codex, Agy]);
}

#[test]
fn servers_and_hooks_never_show_a_value() {
    let lab = Lab::new("segredos");
    let secret = "segredo-que-nao-pode-aparecer";
    let fill = |text: &str| text.replace("SEGREDO", secret);
    lab.write(
        "loja/.mcp.json",
        &fill(r#"{"mcpServers":{"api":{"type":"http","url":"https://ana:SEGREDO@mcp.exemplo.com/SEGREDO?k=SEGREDO","headers":{"Authorization":"Bearer SEGREDO"}}}}"#),
    );
    let folder = lab.project.display().to_string().replace('\\', "/");
    lab.write(
        ".claude.json",
        &fill(r#"{"mcpServers":{"meu":{"command":"npx","args":["-y","pacote","--key","SEGREDO"],"env":{"CHAVE":"SEGREDO"}}},
            "projects":{"PASTA":{"mcpServers":{"so-aqui":{"command":"x"}}},"/outra":{"mcpServers":{"de-outra":{"command":"x"}}}}}"#)
            .replace("PASTA", &folder),
    );
    lab.write(
        ".codex/config.toml",
        &fill("[mcp_servers.figma]\nurl = \"https://mcp.figma.com/mcp\"\nenabled = false\nhttp_headers = { X = \"SEGREDO\" }\n[[hooks.Stop]]\n[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"avisa SEGREDO\"\n"),
    );
    lab.write(
        "loja/.claude/settings.json",
        &fill(r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"TOKEN=SEGREDO ./block-rm.sh SEGREDO"}]}]}}"#),
    );
    lab.write(
        "loja/.agents/hooks.json",
        &fill(r#"{"lint":{"enabled":false,"PostToolUse":[{"matcher":"run_command","hooks":[{"type":"command","command":"node lint.js"}]}],"Stop":[{"type":"command","command":"sh -c 'echo SEGREDO'"}]}}"#),
    );
    lab.write("loja/.agents/mcp_config.json", &fill("{ SEGREDO"));

    let library = lab.scan();
    assert!(!format!("{library:?}").contains(secret));
    let shown = |kind| {
        let items = library.items.iter().filter(move |i| i.kind == kind);
        items
            .map(|i| (i.scope, i.name.as_str(), i.description.as_str(), i.off))
            .collect::<Vec<_>>()
    };
    use Scope::{Project, User};
    assert_eq!(
        shown(Kind::Mcp),
        [
            (Project, "api", "mcp.exemplo.com · Authorization", false),
            (Project, "so-aqui", "x", false),
            (User, "meu", "npx pacote … · CHAVE", false),
            (User, "figma", "mcp.figma.com · X", true),
        ]
    );
    assert_eq!(
        shown(Kind::Hook),
        [
            (Project, "PreToolUse", "Bash · block-rm.sh …", false),
            (
                Project,
                "PostToolUse",
                "lint · run_command · node lint.js",
                true
            ),
            (Project, "Stop", "lint · sh …", true),
            (User, "Stop", "avisa …", false),
        ]
    );
    assert_eq!(
        library.unreadable,
        [lab.home.join("loja/.agents/mcp_config.json")]
    );
}

#[test]
fn names_become_what_every_agent_accepts() {
    for (raw, expected) in [
        ("Revisar PR", Some("revisar-pr")),
        ("  Ação: já!  ", Some("acao-ja")),
        ("../../etc", Some("etc")),
        ("", None),
        ("///", None),
        ("CON", None),
        ("com1", None),
        ("com10", Some("com10")),
        ("synced", None),
    ] {
        assert_eq!(clean_name(raw).as_deref(), expected, "{raw:?}");
    }
    assert_eq!(clean_name(&"a".repeat(200)).unwrap().len(), 64);
}

#[test]
fn what_orbit_creates_is_read_back_and_never_overwrites() {
    let lab = Lab::new("criar");
    let description = "Usa \"aspas\": e # também, já \\ foi";
    for (kind, agent) in [
        (Kind::Skill, Claude),
        (Kind::Skill, Codex),
        (Kind::Agent, Claude),
        (Kind::Agent, Codex),
        (Kind::Agent, Agy),
        (Kind::Command, Claude),
    ] {
        for scope in [Scope::Project, Scope::User] {
            let place = lab.place(kind, scope, agent);
            let file = create(&place, "revisar-pr", description).unwrap();
            assert_eq!(file, target(&place, "revisar-pr"));
            let library = lab.scan();
            let item = library.items.iter().find(|i| i.file == file);
            let item = item.unwrap_or_else(|| panic!("{kind:?} {agent:?} {scope:?}"));
            assert_eq!((item.kind, item.scope), (kind, scope));
            assert_eq!(item.name, "revisar-pr");
            assert_eq!(item.description, description);
            assert_eq!(item.problem, None);

            fs::write(&file, "do usuário").unwrap();
            assert!(create(&place, "revisar-pr", "outra").is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), "do usuário");
        }
    }
    let place = lab.place(Kind::Instructions, Scope::User, Claude);
    assert_eq!(
        create(&place, "", "").unwrap(),
        lab.home.join(".claude/CLAUDE.md")
    );
    assert!(create(&place, "", "").is_err());
}

#[test]
fn a_folder_that_already_exists_is_left_alone() {
    let lab = Lab::new("pasta");
    let mine = lab.write("loja/.claude/skills/x/anotacoes.txt", "minhas");
    let place = lab.place(Kind::Skill, Scope::Project, Claude);
    assert!(create(&place, "x", "d").is_err());
    assert!(!mine.with_file_name("SKILL.md").exists());
}

#[test]
fn deleting_a_skill_sends_its_whole_folder_to_the_trash() {
    let lab = Lab::new("apagar");
    let file = lab.write(".claude/skills/x/SKILL.md", &header("x"));
    let script = lab.write(".claude/skills/x/scripts/a.py", "print()");
    let item = lab.scan().items.remove(0);
    assert_eq!(item.extra, [script]);
    let mut sent = None;
    remove(&item, |path| {
        sent = Some(path.to_path_buf());
        Ok(())
    })
    .unwrap();
    assert_eq!(sent.as_deref(), file.parent());
    // Se a lixeira recusar, nada sai por outro caminho.
    assert!(remove(&item, |_| Err("sem lixeira".into())).is_err());
    assert!(file.exists());
    fs::remove_dir_all(file.parent().unwrap()).unwrap();
    assert!(remove(&item, |_| panic!("não existe mais")).is_err());
}

#[cfg(unix)]
mod links {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn deleting_a_link_keeps_what_it_points_to() {
        let lab = Lab::new("atalho");
        let real = lab.write("guardadas/x/SKILL.md", &header("x"));
        fs::create_dir_all(lab.home.join(".claude/skills")).unwrap();
        let link = lab.home.join(".claude/skills/x");
        symlink(real.parent().unwrap(), &link).unwrap();
        let item = lab.scan().items.remove(0);
        assert_eq!(item.link.as_deref(), real.parent());
        remove(&item, |_| panic!("um atalho não vai para a lixeira")).unwrap();
        assert!(link.symlink_metadata().is_err());
        assert!(real.exists());
    }

    #[test]
    fn a_folder_shared_by_a_link_appears_once_with_every_agent() {
        let lab = Lab::new("compartilhada");
        lab.write("loja/.agents/skills/x/SKILL.md", &header("x"));
        fs::create_dir_all(lab.project.join(".claude")).unwrap();
        symlink("../.agents/skills", lab.project.join(".claude/skills")).unwrap();
        let library = lab.scan();
        let [item] = library.items.as_slice() else {
            panic!("{:?}", library.items);
        };
        assert_eq!(item.agents, [Claude, Codex, Agy]);
        assert_eq!(item.link, None);
    }

    #[test]
    fn a_project_never_makes_orbit_reach_another_computer() {
        let lab = Lab::new("rede");
        let skills = lab.project.join(".claude/skills");
        fs::create_dir_all(skills.join("pasta")).unwrap();
        symlink("//servidor/x", skills.join("rede")).unwrap();
        symlink("rede", skills.join("salto")).unwrap();
        symlink("rede/dentro", skills.join("por-dentro")).unwrap();
        symlink("\\\\servidor\\x\\SKILL.md", skills.join("pasta/SKILL.md")).unwrap();
        symlink("nada", skills.join("quebrado")).unwrap();
        symlink("//servidor/agents", lab.project.join(".claude/agents")).unwrap();
        symlink("laco", skills.join("laco")).unwrap();
        let library = lab.scan();
        let problems: Vec<_> = library
            .items
            .iter()
            .map(|i| (i.name.as_str(), i.problem.unwrap()))
            .collect();
        use Problem::{BrokenLink, NetworkLink};
        assert_eq!(
            problems,
            [
                ("laco", BrokenLink),
                ("pasta", NetworkLink),
                ("por-dentro", NetworkLink),
                ("quebrado", BrokenLink),
                ("rede", NetworkLink),
                ("salto", NetworkLink),
            ]
        );
    }
}

#[test]
fn only_other_computers_count_as_the_network() {
    for (target, network) in [
        (r"\\servidor\pasta", true),
        ("//servidor/pasta", true),
        (r"\\?\UNC\servidor\pasta", true),
        (r"\\?\C:\pasta", false),
        (r"\\wsl$\Ubuntu\home", false),
        (r"\\wsl.localhost\Ubuntu", false),
        (r"C:\pasta", false),
        ("../x", false),
        ("/home/ana", false),
    ] {
        assert_eq!(is_network(Path::new(target)), network, "{target}");
    }
}

#[test]
fn paths_are_short_on_the_screen() {
    let homes = Homes::under(Path::new("/casa/ana"));
    let project = Path::new("/casa/ana/loja");
    let short = |path: &str, project| homes.short(Path::new(path), project);
    assert_eq!(
        short("/casa/ana/loja/.claude/skills/x", Some(project)),
        ".claude/skills/x"
    );
    assert_eq!(short("/casa/ana/.claude/x", Some(project)), "~/.claude/x");
    assert_eq!(
        short("/opt/x", None),
        Path::new("/opt/x").display().to_string()
    );
}
