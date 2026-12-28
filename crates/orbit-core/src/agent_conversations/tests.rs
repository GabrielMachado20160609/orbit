use super::*;
use chrono::Duration;
use serde_json::json;
use uuid::Uuid;

const A: &str = "11111111-2222-4333-8444-555555555555";
const B: &str = "019b4a10-0000-7000-8000-00000000000b";

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("orbit-conv-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, lines: &[Value]) -> PathBuf {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.raw(rel, text.as_bytes())
    }

    fn raw(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn terms(query: &str) -> Vec<String> {
    fold(query).split_whitespace().map(str::to_string).collect()
}

fn claude_user(text: Value, entrypoint: &str) -> Value {
    json!({"type":"user","isSidechain":false,"cwd":"/work/loja","gitBranch":"main",
        "entrypoint":entrypoint,"message":{"role":"user","content":text}})
}

fn claude_says(text: &str) -> Value {
    json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":text}]}})
}

#[test]
fn claude_conversation_has_folder_first_and_last_prompt() {
    let home = Home::new("claude");
    home.write(
        &format!("projects/-work-loja/{A}.jsonl"),
        &[
            json!({"type":"queue-operation","operation":"enqueue","content":"x"}),
            claude_user(json!("<command-name>/clear</command-name>"), "cli"),
            claude_user(
                json!([{"type":"text","text":"Corrija o  relatório\nde vendas"}]),
                "cli",
            ),
            claude_says("O relatório soma a coluna errada."),
            claude_user(
                json!([{"type":"tool_result","tool_use_id":"t","content":"saida"}]),
                "cli",
            ),
            claude_user(json!("agora rode os testes"), "cli"),
        ],
    );
    let got = list_claude(&home.0);
    assert_eq!(got.len(), 1);
    let c = &got[0];
    assert_eq!((c.agent, c.id.as_str()), (AgentKind::Claude, A));
    assert_eq!(c.cwd, PathBuf::from("/work/loja"));
    assert_eq!(c.title, "Corrija o relatório de vendas");
    assert_eq!(c.last_prompt.as_deref(), Some("agora rode os testes"));
    assert_eq!(c.branch.as_deref(), Some("main"));

    // Busca no texto, sem ligar para acento, inclusive no que o agente respondeu.
    let hit = find_text(c, &terms("COLUNA relatorio"), &|| false).unwrap();
    assert!(hit.contains("coluna errada"), "{hit}");
    assert_eq!(find_text(c, &terms("banana"), &|| false), None);
    // Saída de ferramenta não é conversa.
    assert_eq!(find_text(c, &terms("saida"), &|| false), None);
    assert_eq!(find_text(c, &terms("coluna"), &|| true), None);
}

#[test]
fn claude_name_wins_over_the_first_prompt() {
    let home = Home::new("claude-title");
    home.write(
        &format!("projects/p/{A}.jsonl"),
        &[
            claude_user(json!("oi"), "cli"),
            json!({"type":"ai-title","aiTitle":"Título gerado"}),
            json!({"type":"custom-title","customTitle":"entrega de março"}),
            json!({"type":"ai-title","aiTitle":"Outro gerado"}),
        ],
    );
    assert_eq!(list_claude(&home.0)[0].title, "entrega de março");
}

#[test]
fn claude_hides_what_was_not_a_conversation() {
    let home = Home::new("claude-hidden");
    // `claude -p` do Orquestrador, subagente, conversa sem pedido e linha que não é JSON.
    home.write(
        &format!("projects/p/{A}.jsonl"),
        &[claude_user(json!("planeje"), "sdk-cli")],
    );
    home.write(
        "projects/p/agent-abc.jsonl",
        &[claude_user(json!("sub"), "cli")],
    );
    home.write(
        &format!("projects/p/{B}.jsonl"),
        &[json!({"type":"mode","mode":"normal"})],
    );
    home.raw(
        "projects/p/22222222-2222-4333-8444-555555555555.jsonl",
        b"nada\n{\n",
    );
    assert!(list_claude(&home.0).is_empty());
}

fn codex_meta(id: &str, source: Value) -> Value {
    json!({"timestamp":"2026-12-20T10:00:00Z","type":"session_meta","payload":{"id":id,
        "timestamp":"2026-12-20T10:00:00Z","cwd":"/work/api","originator":"codex-tui",
        "cli_version":"0.140.0","source":source,"git":{"branch":"dev"}}})
}

fn codex_user(text: &str) -> Value {
    json!({"type":"event_msg","payload":{"type":"user_message","message":text,"images":[]}})
}

#[test]
fn codex_reads_both_event_formats_names_and_compressed_files() {
    let home = Home::new("codex");
    let day = "sessions/2026/12/20/rollout-2026-12-20T10-00-00-";
    home.write(
        &format!("{day}{A}.jsonl"),
        &[
            codex_meta(A, json!("cli")),
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"<environment_context>"}]}}),
            codex_user("<environment_context>x</environment_context>"),
            codex_user("Crie o endpoint de pedidos"),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"Pronto, usei Axum."}}),
        ],
    );
    // Formato novo (item_completed), guardado comprimido depois de uma semana.
    let packed: String = [
        codex_meta(B, json!("vscode")),
        json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage",
            "content":[{"type":"text","text":"Revise a migração do banco"}]}}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect();
    home.raw(
        &format!("{day}{B}.jsonl.zst"),
        &ruzstd::encoding::compress_to_vec(
            packed.as_bytes(),
            ruzstd::encoding::CompressionLevel::Fastest,
        ),
    );
    home.write(
        "session_index.jsonl",
        &[
            json!({"id":B,"thread_name":"velho","updated_at":"x"}),
            json!({"id":B,"thread_name":"migração","updated_at":"y"}),
        ],
    );
    let mut got = list_codex(&home.0);
    got.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].id, B);
    assert_eq!(got[0].title, "migração");
    assert!(find_text(&got[0], &terms("banco"), &|| false).is_some());
    assert_eq!(got[1].title, "Crie o endpoint de pedidos");
    assert_eq!(got[1].cwd, PathBuf::from("/work/api"));
    assert_eq!(got[1].branch.as_deref(), Some("dev"));
    assert!(find_text(&got[1], &terms("axum"), &|| false).is_some());

    let sources = Sources {
        codex: Some(home.0.clone()),
        ..Sources::default()
    };
    assert!(exists(&sources, AgentKind::Codex, A));
    assert!(exists(&sources, AgentKind::Codex, B));
    assert!(!exists(
        &sources,
        AgentKind::Codex,
        "33333333-2222-4333-8444-555555555555"
    ));
}

#[test]
fn codex_hides_exec_and_subagents() {
    let home = Home::new("codex-hidden");
    for (i, source) in [json!("exec"), json!("mcp"), json!({"subagent":"review"})]
        .into_iter()
        .enumerate()
    {
        let id = format!("{i}1111111-2222-4333-8444-555555555555");
        home.write(
            &format!("sessions/2026/12/20/rollout-2026-12-20T10-00-00-{id}.jsonl"),
            &[codex_meta(&id, source), codex_user("oi")],
        );
    }
    assert!(list_codex(&home.0).is_empty());
}

#[test]
fn latest_codex_prompt_comes_with_its_time() {
    let home = Home::new("codex-latest");
    let user = |at: &str, text: &str| json!({"timestamp":at,"type":"event_msg","payload":{"type":"user_message","message":text}});
    home.write(
        &format!("sessions/2026/12/20/rollout-2026-12-20T10-00-00-{A}.jsonl"),
        &[
            codex_meta(A, json!("cli")),
            user("2026-12-20T10:01:00Z", "Primeiro"),
            user("2026-12-20T10:05:00.500Z", "Segundo"),
            json!({"timestamp":"2026-12-20T10:06:00Z","type":"event_msg",
                "payload":{"type":"agent_message","message":"Pronto"}}),
        ],
    );
    let sources = Sources {
        codex: Some(home.0.clone()),
        ..Sources::default()
    };
    let file = conversation_file(&sources, AgentKind::Codex, A).unwrap();
    let (text, at) = latest_prompt(AgentKind::Codex, &file).unwrap();
    assert_eq!(text, "Segundo");
    assert_eq!(at.to_rfc3339(), "2026-12-20T10:05:00.500+00:00");
    assert!(conversation_file(&sources, AgentKind::Claude, A).is_none());
}

#[test]
fn antigravity_lists_what_orbit_saw_and_still_exists() {
    let orbit = Home::new("agy-orbit");
    let agy = Home::new("agy");
    let seen = |id: &str, title: &str, minutes| SeenConversation {
        id: id.into(),
        cwd: "/work/loja".into(),
        title: title.into(),
        updated: Utc::now() - Duration::minutes(minutes),
    };
    remember_seen(&orbit.0, seen(A, "Primeira", 9)).unwrap();
    remember_seen(&orbit.0, seen(B, "Segunda", 5)).unwrap();
    remember_seen(&orbit.0, seen(A, "Primeira, renomeada", 1)).unwrap();
    remember_seen(&orbit.0, seen("sem-titulo", " ", 1)).unwrap();
    remember_seen(&orbit.0, seen("--dangerously", "malicioso", 1)).unwrap();
    let titles = |agy: Option<&Path>| -> Vec<String> {
        list_agy(&orbit.0, agy)
            .into_iter()
            .map(|c| c.title)
            .collect()
    };
    assert_eq!(titles(None), ["Primeira, renomeada", "Segunda"]);
    // Apagada na CLI some da lista.
    agy.raw(&format!("conversations/{B}.db"), b"x");
    assert_eq!(titles(Some(&agy.0)), ["Segunda"]);
}

#[test]
fn ids_that_could_be_options_are_refused() {
    assert!(valid_id(A));
    assert!(valid_id("c0ffee_1"));
    for bad in ["", "-p", "--yolo", "a b", "a;b", "../x", "a\nb"] {
        assert!(!valid_id(bad), "{bad:?}");
        assert!(!exists(&Sources::default(), AgentKind::Agy, bad));
    }
}

#[test]
fn list_merges_agents_newest_first() {
    let home = Home::new("all");
    let path = home.write(
        &format!("claude/projects/p/{A}.jsonl"),
        &[claude_user(json!("antiga"), "cli")],
    );
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - std::time::Duration::from_secs(9_000))
        .unwrap();
    home.write(
        &format!("codex/sessions/2026/12/20/rollout-2026-12-20T10-00-00-{B}.jsonl"),
        &[codex_meta(B, json!("cli")), codex_user("nova")],
    );
    let got = list(&Sources {
        claude: Some(home.0.join("claude")),
        codex: Some(home.0.join("codex")),
        qwen: Some(home.0.join("nao-existe")),
        ..Sources::default()
    });
    let titles: Vec<&str> = got.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["nova", "antiga"]);
    assert!(search_key(&got[0]).contains("/work/api"));
}

#[test]
fn copilot_conversations_come_from_the_session_folders() {
    let home = Home::new("copilot");
    let file = home.write(
        &format!("copilot/session-state/{A}/events.jsonl"),
        &[
            json!({"type": "session.start", "data": {"sessionId": A,
                "context": {"cwd": "/work/loja", "branch": "main"}}}),
            json!({"type": "user.message", "data": {"content": "arrume o frete"},
                "timestamp": "2026-12-25T10:00:00.000Z"}),
            json!({"type": "assistant.message", "data": {"content": "Feito, era o CEP."}}),
            json!({"type": "user.message", "data": {"content": "agora os testes"},
                "timestamp": "2026-12-25T10:05:00.000Z"}),
        ],
    );
    // Aberta e fechada sem nenhum pedido.
    home.write(
        &format!("copilot/session-state/{B}/events.jsonl"),
        &[json!({"type": "session.start", "data": {"context": {"cwd": "/work/loja"}}})],
    );
    let sources = Sources {
        copilot: Some(home.0.join("copilot")),
        ..Sources::default()
    };
    let got = list(&sources);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].agent, AgentKind::Copilot);
    assert_eq!(got[0].id, A);
    assert_eq!(got[0].cwd, PathBuf::from("/work/loja"));
    assert_eq!(got[0].title, "arrume o frete");
    assert_eq!(got[0].last_prompt.as_deref(), Some("agora os testes"));
    assert_eq!(got[0].branch.as_deref(), Some("main"));
    assert!(find_text(&got[0], &terms("era o cep"), &|| false).is_some());
    let (text, _) = latest_prompt(AgentKind::Copilot, &file).unwrap();
    assert_eq!(text, "agora os testes");
    assert!(exists(&sources, AgentKind::Copilot, A));
    assert!(!exists(&sources, AgentKind::Copilot, "../fora"));
}

#[test]
fn qwen_conversations_come_from_projects_chats_and_skip_ledgers() {
    let home = Home::new("qwen");
    let file = home.write(
        &format!("qwen/projects/-work-loja/chats/{A}.jsonl"),
        &[
            json!({"sessionId": A, "type": "user", "cwd": "/work/loja", "gitBranch": "feat/qwen",
                "timestamp": "2026-12-25T10:00:00.000Z",
                "message": {"role": "user", "parts": [{"text": "arrume o carrinho"}]}}),
            json!({"sessionId": A, "type": "user", "subtype": "agent_mention", "cwd": "/work/loja",
                "timestamp": "2026-12-25T10:00:05.000Z",
                "message": {"role": "user", "parts": [{"text": "mensagem interna"}]}}),
            json!({"sessionId": A, "type": "assistant", "cwd": "/work/loja",
            "message": {"role": "model", "parts": [
                {"text": "raciocínio interno", "thought": true},
                {"text": "Ajustei o total do pedido."}
            ]}}),
            json!({"sessionId": A, "type": "system", "subtype": "custom_title", "cwd": "/work/loja",
                "systemPayload": {"customTitle": "Título automático", "titleSource": "auto"}}),
            json!({"sessionId": A, "type": "system", "subtype": "custom_title", "cwd": "/work/loja",
                "systemPayload": {"customTitle": "Carrinho corrigido", "titleSource": "manual"}}),
            json!({"sessionId": A, "type": "user", "cwd": "/work/loja",
                "timestamp": "2026-12-25T10:05:00.000Z",
                "message": {"role": "user", "parts": [{"text": "rode os testes"}]}}),
        ],
    );
    // Sidecar ledger deve ser ignorado.
    home.write(
        &format!("qwen/projects/-work-loja/chats/{A}.ledger.jsonl"),
        &[json!({"sessionId": A, "type": "user", "cwd": "/work/loja",
            "message": {"role": "user", "parts": [{"text": "ledger"}]}})],
    );
    // Subagente com `parent_session` fica de fora da lista.
    home.write(
        &format!("qwen/projects/-work-loja/chats/{B}.jsonl"),
        &[
            json!({"sessionId": B, "type": "system", "subtype": "parent_session", "cwd": "/work/loja",
                "systemPayload": {"parentSessionId": A}}),
            json!({"sessionId": B, "type": "user", "cwd": "/work/loja",
                "message": {"role": "user", "parts": [{"text": "subtarefa"}]}}),
        ],
    );
    // Sessão só com título e sem nenhum pedido não entra.
    home.write(
        "qwen/projects/-work-loja/chats/33333333-2222-4333-8444-555555555555.jsonl",
        &[
            json!({"sessionId": "33333333-2222-4333-8444-555555555555", "type": "system",
            "subtype": "custom_title", "cwd": "/work/loja",
            "systemPayload": {"customTitle": "Vazia"}}),
        ],
    );
    let sources = Sources {
        qwen: Some(home.0.join("qwen")),
        ..Sources::default()
    };
    let got = list(&sources);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].agent, AgentKind::Qwen);
    assert_eq!(got[0].id, A);
    assert_eq!(got[0].cwd, PathBuf::from("/work/loja"));
    assert_eq!(got[0].title, "Carrinho corrigido");
    assert_eq!(got[0].last_prompt.as_deref(), Some("rode os testes"));
    assert_eq!(got[0].branch.as_deref(), Some("feat/qwen"));
    assert!(find_text(&got[0], &terms("total do pedido"), &|| false).is_some());
    assert!(find_text(&got[0], &terms("raciocinio interno"), &|| false).is_none());
    let (text, _) = latest_prompt(AgentKind::Qwen, &file).unwrap();
    assert_eq!(text, "rode os testes");
    assert!(exists(&sources, AgentKind::Qwen, A));
    assert!(!exists(&sources, AgentKind::Qwen, "../fora"));
}

#[test]
fn folder_comparison_respects_names() {
    let home = Home::new("dirs");
    for d in ["loja/src", "loja2"] {
        fs::create_dir_all(home.0.join(d)).unwrap();
    }
    let loja = home.0.join("loja");
    assert!(is_within(&loja.join("src"), &loja));
    assert!(is_within(&loja, &home.0.join("loja/")));
    assert!(!is_within(&home.0.join("loja2"), &loja));
}

#[test]
fn snippets_and_titles_are_cut_on_characters() {
    let long = "ação ".repeat(100);
    let title = one_line(&long, 20);
    assert_eq!(title.chars().count(), 21);
    assert!(title.ends_with('…'));
    let text = format!("{long} o ponto é aqui {long}");
    let got = snippet(&text, &terms("PONTO")).unwrap();
    assert!(
        got.starts_with('…') && got.contains("ponto é aqui"),
        "{got}"
    );
}

#[test]
fn a_secret_across_the_title_limit_does_not_reach_the_handover() {
    let orbit = Home::new("title-secret");
    let head = "postgres://admin:TitleSecretPassw0rd";
    // The limit falls right before the `@`.
    let filler = "a ".repeat((TITLE_CHARS - head.len()) / 2);
    remember_seen(
        &orbit.0,
        SeenConversation {
            id: A.into(),
            cwd: orbit.0.clone(),
            title: format!("{filler}{head}@db.internal/app"),
            updated: Utc::now(),
        },
    )
    .unwrap();
    let listed = list(&Sources {
        orbit: Some(orbit.0.clone()),
        ..Sources::default()
    });
    let text = crate::context_guard::Handover {
        goal: Some(listed[0].title.clone()),
        ..Default::default()
    }
    .render();
    assert!(text.contains("postgres://admin:"), "{text}");
    assert!(!text.contains("TitleSecret"), "{text}");
}
