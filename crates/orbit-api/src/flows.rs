//! Ferramentas que esperam: rodar um comando até o fim, abrir um terminal já com comando e
//! aguardar um texto, um agente ou o silêncio.
//!
//! Correm na thread do pedido, nunca na da interface. A espera é por aviso ([`events`]); a
//! interface só é consultada quando algo mudou, porque cada consulta redesenha a janela.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::events::{self, Event};
use crate::{catalog, ApiError, ApiResult};

const DEFAULT_TIMEOUT: u64 = 30;
/// Teto de uma espera. Quem precisa de mais chama `wait_for` de novo.
const MAX_TIMEOUT: u64 = 600;
/// Tempo para um terminal recém-aberto mostrar o prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(12);
/// O Enter de um `send_input` sai um instante depois do texto: até lá o prompt parece em uso.
const PROMPT_SETTLE: Duration = Duration::from_millis(1200);
/// Silêncio que conta como fim quando o shell não avisa o fim do comando.
const PLAIN_QUIET: Duration = Duration::from_millis(1500);
/// Depois de escrever para um agente, ele leva um instante para começar a responder.
const AGENT_SETTLE_MS: u64 = 2500;

/// A interface do Orbit, vista por uma ferramenta.
pub trait Ui {
    fn call(&self, tool: &str, arguments: Value) -> ApiResult;
}

/// Executa uma ferramenta do catálogo.
pub fn call(ui: &dyn Ui, tool: &str, arguments: Value) -> ApiResult {
    if catalog::find(tool).is_none() {
        return Err(ApiError::not_found(format!("Unknown tool '{tool}'.")));
    }
    let arguments = match arguments {
        Value::Null => json!({}),
        Value::Object(_) => arguments,
        _ => return Err(ApiError::invalid("'arguments' must be an object.")),
    };
    match tool {
        "run_command" => run_command(ui, &arguments),
        "create_terminal" => create_terminal(ui, arguments),
        "wait_for" => wait_for(ui, &arguments),
        _ => ui.call(tool, arguments),
    }
}

fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn required<'a>(args: &'a Value, name: &str) -> Result<&'a str, ApiError> {
    text(args, name).ok_or_else(|| ApiError::invalid(format!("Missing '{name}'.")))
}

fn timeout(args: &Value) -> Duration {
    let secs = args
        .get("timeout_seconds")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_TIMEOUT as f64)
        .clamp(1.0, MAX_TIMEOUT as f64);
    Duration::from_secs_f64(secs)
}

fn state(ui: &dyn Ui, terminal: &str) -> ApiResult {
    ui.call("terminal_state", json!({ "terminal": terminal }))
}

fn left(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

/// Espera o próximo aviso, no máximo até `deadline` e no máximo `step`.
fn next(rx: &Receiver<Event>, deadline: Instant, step: Duration) -> Result<Option<Event>, ()> {
    match rx.recv_timeout(left(deadline).min(step)) {
        Ok(event) => Ok(Some(event)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        // A API foi desligada.
        Err(RecvTimeoutError::Disconnected) => Err(()),
    }
}

fn turned_off() -> ApiError {
    ApiError::new("unavailable", "Orbit's API was turned off while waiting.")
}

/// Copia para `out` os campos de `from` que ainda não existem lá.
fn merge(out: &mut Map<String, Value>, from: Value) {
    if let Value::Object(map) = from {
        for (key, value) in map {
            out.entry(key).or_insert(value);
        }
    }
}

fn run_command(ui: &dyn Ui, args: &Value) -> ApiResult {
    let command = required(args, "command")?;
    let now = state(ui, required(args, "terminal")?)?;
    // Daqui em diante, o id canônico: é o que os avisos usam.
    let terminal = now["terminal"].as_str().unwrap_or_default().to_string();
    let rx = events::bus().subscribe(Some(&terminal));
    let started = Instant::now();
    let deadline = started + timeout(args);
    let prompt_deadline = started + PROMPT_TIMEOUT;

    let send = |plain: bool| {
        ui.call(
            "send_command",
            json!({ "terminal": terminal, "command": command, "without_prompt": plain }),
        )
    };
    // Terminal recém-aberto: o comando só vai quando o prompt aparece.
    let sent = loop {
        match send(false) {
            Err(err) if err.code == "no_prompt" => {
                if left(prompt_deadline).is_zero() || now["prompt_expected"] == json!(false) {
                    break send(true)?;
                }
                next(&rx, prompt_deadline, Duration::from_secs(1)).map_err(|()| turned_off())?;
            }
            Err(err) if err.code == "prompt_in_use" && started.elapsed() < PROMPT_SETTLE => {
                next(&rx, started + PROMPT_SETTLE, Duration::from_millis(300))
                    .map_err(|()| turned_off())?;
            }
            other => break other?,
        }
    };
    if sent["shell_integration"] == json!(false) {
        return run_plain(ui, &terminal, &rx, deadline);
    }

    let after = sent["last_command_id"].clone();
    let finished = |ui: &dyn Ui| -> Result<Option<Value>, ApiError> {
        let mut query = json!({ "terminal": terminal, "after": after });
        if let Some(max) = args.get("max_chars") {
            query["max_chars"] = max.clone();
        }
        match ui.call("read_command", query) {
            Ok(value) if value["status"] != json!("running") => Ok(Some(value)),
            Ok(_) => Ok(None),
            Err(err) if err.code == "not_found" => Ok(None),
            Err(err) => Err(err),
        }
    };
    loop {
        // De tempos em tempos confere mesmo sem aviso.
        let event = next(&rx, deadline, Duration::from_secs(5)).map_err(|()| turned_off())?;
        match event {
            Some(Event::CommandFinished { .. }) | None => {
                if let Some(done) = finished(ui)? {
                    return Ok(done);
                }
            }
            Some(Event::TerminalClosed { .. }) => {
                return Ok(json!({ "terminal": terminal, "status": "terminal_closed" }));
            }
            Some(Event::InputRequested { kind, .. }) => {
                // Pode ser um texto que só parece pergunta: dá um instante para o fim.
                if let Some(done) = settle(&rx, deadline, || finished(ui))? {
                    return Ok(done);
                }
                return still_running(ui, &terminal, &after, "waiting_for_input", Some(&kind));
            }
            Some(_) => {}
        }
        if left(deadline).is_zero() {
            if let Some(done) = finished(ui)? {
                return Ok(done);
            }
            return still_running(ui, &terminal, &after, "running", None);
        }
    }
}

fn settle(
    rx: &Receiver<Event>,
    deadline: Instant,
    finished: impl Fn() -> Result<Option<Value>, ApiError>,
) -> Result<Option<Value>, ApiError> {
    let until = deadline.min(Instant::now() + Duration::from_millis(400));
    while !left(until).is_zero() {
        next(rx, until, Duration::from_millis(200)).map_err(|()| turned_off())?;
    }
    finished()
}

fn still_running(
    ui: &dyn Ui,
    terminal: &str,
    after: &Value,
    status: &str,
    kind: Option<&str>,
) -> ApiResult {
    let mut out = Map::new();
    out.insert("status".into(), json!(status));
    if let Some(kind) = kind {
        out.insert("asks_for".into(), json!(kind));
        out.insert(
            "hint".into(),
            json!(if matches!(kind, "password" | "passphrase") {
                "The terminal asks for a password. Only the person can type it, in Orbit."
            } else {
                "The terminal asks a question. Answer with send_input."
            }),
        );
    } else {
        out.insert(
            "hint".into(),
            json!("Still running. Call wait_for with until=command_end, or read_terminal."),
        );
    }
    let query = json!({ "terminal": terminal, "after": after });
    if let Ok(partial) = ui.call("read_command", query) {
        merge(&mut out, partial);
    }
    if !out.contains_key("output") {
        merge(
            &mut out,
            ui.call(
                "read_terminal",
                json!({ "terminal": terminal, "lines": 40 }),
            )?,
        );
    }
    Ok(Value::Object(out))
}

/// Shell sem integração (como o `cmd.exe`): não há código de saída, então o fim é o silêncio.
fn run_plain(ui: &dyn Ui, terminal: &str, rx: &Receiver<Event>, deadline: Instant) -> ApiResult {
    let quiet = wait_quiet(rx, deadline, PLAIN_QUIET)?;
    let mut out = Map::new();
    out.insert("status".into(), json!("unknown"));
    out.insert("quiet".into(), json!(quiet));
    out.insert(
        "hint".into(),
        json!("This shell does not report when a command ends, so there is no exit code."),
    );
    merge(
        &mut out,
        ui.call(
            "read_terminal",
            json!({ "terminal": terminal, "lines": 80 }),
        )?,
    );
    Ok(Value::Object(out))
}

/// `true` se o terminal ficou `quiet` sem escrever nada antes do prazo.
fn wait_quiet(rx: &Receiver<Event>, deadline: Instant, quiet: Duration) -> Result<bool, ApiError> {
    let mut last = Instant::now();
    loop {
        if last.elapsed() >= quiet {
            return Ok(true);
        }
        if left(deadline).is_zero() {
            return Ok(false);
        }
        let step = quiet
            .saturating_sub(last.elapsed())
            .max(Duration::from_millis(20));
        match next(rx, deadline, step).map_err(|()| turned_off())? {
            Some(Event::Output { .. }) => last = Instant::now(),
            Some(Event::TerminalClosed { .. }) => return Ok(true),
            _ => {}
        }
    }
}

fn create_terminal(ui: &dyn Ui, mut args: Value) -> ApiResult {
    let command = args
        .as_object_mut()
        .and_then(|map| map.remove("command"))
        .filter(|c| c.as_str().is_some_and(|s| !s.trim().is_empty()));
    let run_args = args.clone();
    let mut created = ui.call("create_terminal", args)?;
    if let Some(command) = command {
        let mut run = json!({ "terminal": created["terminal"], "command": command });
        if let Some(secs) = run_args.get("timeout_seconds") {
            run["timeout_seconds"] = secs.clone();
        }
        // O terminal já existe: um comando recusado não pode esconder o id dele.
        // O retrato é de antes do comando.
        if let Some(map) = created.as_object_mut() {
            map.remove("phase");
            map.remove("prompt_expected");
        }
        created["command_result"] = match run_command(ui, &run) {
            Ok(result) => result,
            Err(err) => json!({ "error": err }),
        };
    }
    Ok(created)
}

fn wait_for(ui: &dyn Ui, args: &Value) -> ApiResult {
    let until = required(args, "until")?;
    let first = state(ui, required(args, "terminal")?)?;
    let terminal = first["terminal"].as_str().unwrap_or_default().to_string();
    let rx = events::bus().subscribe(Some(&terminal));
    let deadline = Instant::now() + timeout(args);
    let met = match until {
        "command_end" => wait_state(ui, &rx, &terminal, deadline, |s| {
            s["phase"] != json!("busy")
        })?,
        "agent_ready" => {
            if first["agent"].is_null() {
                return Err(ApiError::invalid("No agent runs in this terminal."));
            }
            wait_state(ui, &rx, &terminal, deadline, |s| {
                s["agent_status"] != json!("working")
                    && s["ms_since_api_input"]
                        .as_u64()
                        .is_none_or(|ms| ms >= AGENT_SETTLE_MS)
            })?
        }
        "quiet" => {
            let secs = args
                .get("quiet_seconds")
                .and_then(Value::as_f64)
                .unwrap_or(2.0)
                .clamp(0.2, 120.0);
            wait_quiet(&rx, deadline, Duration::from_secs_f64(secs))?
        }
        "text" => wait_text(ui, &rx, &terminal, deadline, required(args, "text")?)?,
        other => {
            return Err(ApiError::invalid(format!(
                "Unknown 'until': {other}. Use command_end, text, agent_ready or quiet."
            )));
        }
    };
    let mut out = Map::new();
    out.insert("met".into(), json!(met));
    // Num comando que acabou, o resultado dele vale mais que a tela.
    if until == "command_end" && met {
        if let Ok(done) = ui.call("read_command", json!({ "terminal": terminal })) {
            merge(&mut out, done);
            return Ok(Value::Object(out));
        }
    }
    match ui.call(
        "read_terminal",
        json!({ "terminal": terminal, "lines": 60 }),
    ) {
        Ok(screen) => merge(&mut out, screen),
        Err(err) if err.code == "not_found" => {
            out.insert("status".into(), json!("terminal_closed"));
        }
        Err(err) => return Err(err),
    }
    Ok(Value::Object(out))
}

fn wait_state(
    ui: &dyn Ui,
    rx: &Receiver<Event>,
    terminal: &str,
    deadline: Instant,
    done: impl Fn(&Value) -> bool,
) -> Result<bool, ApiError> {
    loop {
        match state(ui, terminal) {
            Ok(now) if done(&now) => return Ok(true),
            Ok(_) => {}
            // Fechou: não há mais o que esperar.
            Err(err) if err.code == "not_found" => return Ok(true),
            Err(err) => return Err(err),
        }
        // Só o texto novo não muda o estado; espera um aviso que mude, ou confere em 1 s.
        let check = deadline.min(Instant::now() + Duration::from_secs(1));
        loop {
            if left(deadline).is_zero() {
                return Ok(false);
            }
            match next(rx, check, Duration::from_secs(1)).map_err(|()| turned_off())? {
                Some(Event::Output { .. }) => {}
                _ => break,
            }
        }
    }
}

fn wait_text(
    ui: &dyn Ui,
    rx: &Receiver<Event>,
    terminal: &str,
    deadline: Instant,
    wanted: &str,
) -> Result<bool, ApiError> {
    loop {
        match ui.call(
            "read_terminal",
            json!({ "terminal": terminal, "lines": 300 }),
        ) {
            Ok(screen) => {
                if screen["output"]
                    .as_str()
                    .is_some_and(|t| t.contains(wanted))
                {
                    return Ok(true);
                }
            }
            Err(err) if err.code == "not_found" => return Ok(false),
            Err(err) => return Err(err),
        }
        // Espera sair algo novo e junta o que vier em seguida numa leitura só.
        loop {
            if left(deadline).is_zero() {
                return Ok(false);
            }
            let event = next(rx, deadline, Duration::from_secs(30)).map_err(|()| turned_off())?;
            if matches!(
                event,
                Some(Event::Output { .. } | Event::TerminalClosed { .. })
            ) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(150));
        while rx.try_recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Interface de mentira: responde por ferramenta e conta as chamadas.
    struct Fake<F: Fn(&str, &Value, usize) -> ApiResult> {
        answer: F,
        calls: Mutex<Vec<String>>,
    }

    impl<F: Fn(&str, &Value, usize) -> ApiResult> Fake<F> {
        fn new(answer: F) -> Self {
            Self {
                answer,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl<F: Fn(&str, &Value, usize) -> ApiResult> Ui for Fake<F> {
        fn call(&self, tool: &str, arguments: Value) -> ApiResult {
            let seen = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(tool.to_string());
                calls.iter().filter(|t| *t == tool).count()
            };
            (self.answer)(tool, &arguments, seen)
        }
    }

    fn finished(terminal: &str) -> Event {
        Event::CommandFinished {
            terminal: terminal.to_string(),
            command_id: "c2".into(),
            command: "x".into(),
            exit_code: Some(0),
            duration_ms: 1,
        }
    }

    #[test]
    fn run_command_waits_for_the_prompt_and_for_the_end() {
        let ui = Fake::new(|tool, args, seen| match tool {
            "terminal_state" => Ok(json!({ "terminal": "run-1", "phase": "starting" })),
            "send_command" if seen == 1 => Err(ApiError::new("no_prompt", "wait")),
            "send_command" => {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(80));
                    events::bus().publish(finished("run-1"));
                });
                Ok(json!({ "shell_integration": true, "last_command_id": "c1" }))
            }
            "read_command" => {
                assert_eq!(args["after"], json!("c1"));
                Ok(json!({ "status": "succeeded", "exit_code": 0, "output": "oi" }))
            }
            other => panic!("{other}"),
        });
        let out = call(
            &ui,
            "run_command",
            json!({ "terminal": "x", "command": "echo oi" }),
        )
        .unwrap();
        assert_eq!(out["exit_code"], json!(0));
    }

    #[test]
    fn run_command_gives_a_just_typed_line_time_to_leave_the_prompt() {
        let in_use = || Err(ApiError::new("prompt_in_use", "typed"));
        let ui = Fake::new(move |tool, _, seen| match tool {
            "terminal_state" => Ok(json!({ "terminal": "run-4", "phase": "ready" })),
            "send_command" if seen < 3 => in_use(),
            "send_command" => Ok(json!({ "shell_integration": true, "last_command_id": null })),
            "read_command" => Ok(json!({ "status": "succeeded", "exit_code": 0 })),
            other => panic!("{other}"),
        });
        let args = json!({ "terminal": "x", "command": "ls", "timeout_seconds": 1 });
        assert_eq!(
            call(&ui, "run_command", args.clone()).unwrap()["exit_code"],
            json!(0)
        );
        // Texto que fica é da pessoa: não mexe.
        let ui = Fake::new(move |tool, _, _| match tool {
            "terminal_state" => Ok(json!({ "terminal": "run-5", "phase": "ready" })),
            _ => in_use(),
        });
        assert_eq!(
            call(&ui, "run_command", args).unwrap_err().code,
            "prompt_in_use"
        );
    }

    #[test]
    fn run_command_says_when_it_is_still_running() {
        let ui = Fake::new(|tool, _, _| match tool {
            "terminal_state" => Ok(json!({ "terminal": "run-2", "phase": "ready" })),
            "send_command" => Ok(json!({ "shell_integration": true, "last_command_id": null })),
            "read_command" => Ok(json!({ "status": "running", "output": "parcial" })),
            other => panic!("{other}"),
        });
        let args = json!({ "terminal": "x", "command": "sleep 99", "timeout_seconds": 1 });
        let out = call(&ui, "run_command", args).unwrap();
        assert_eq!(out["status"], json!("running"));
        assert_eq!(out["output"], json!("parcial"));
    }

    #[test]
    fn run_command_stops_at_a_password_prompt() {
        let ui = Fake::new(|tool, _, _| match tool {
            "terminal_state" => Ok(json!({ "terminal": "run-3", "phase": "ready" })),
            "send_command" => {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    events::bus().publish(Event::InputRequested {
                        terminal: "run-3".into(),
                        kind: "password".into(),
                    });
                });
                Ok(json!({ "shell_integration": true, "last_command_id": null }))
            }
            "read_command" => Ok(json!({ "status": "running", "output": "[sudo] password:" })),
            other => panic!("{other}"),
        });
        let args = json!({ "terminal": "x", "command": "sudo ls" });
        let out = call(&ui, "run_command", args).unwrap();
        assert_eq!(out["status"], json!("waiting_for_input"));
        assert_eq!(out["asks_for"], json!("password"));
    }

    #[test]
    fn wait_for_text_reads_again_after_new_output() {
        let ui = Fake::new(|tool, _, seen| match tool {
            "terminal_state" => Ok(json!({ "terminal": "wait-1", "phase": "busy" })),
            "read_terminal" if seen == 1 => {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    events::bus().publish(Event::Output {
                        terminal: "wait-1".into(),
                    });
                });
                Ok(json!({ "output": "compilando" }))
            }
            "read_terminal" => Ok(json!({ "output": "compilando\npronto" })),
            other => panic!("{other}"),
        });
        let args = json!({ "terminal": "x", "until": "text", "text": "pronto" });
        let out = call(&ui, "wait_for", args).unwrap();
        assert_eq!(out["met"], json!(true));
    }

    #[test]
    fn a_refused_command_still_returns_the_new_terminal() {
        let ui = Fake::new(|tool, _, _| match tool {
            "create_terminal" => Ok(json!({ "terminal": "new-1" })),
            "terminal_state" => Ok(json!({ "terminal": "new-1", "phase": "ready" })),
            "send_command" => Err(ApiError::invalid("one line only")),
            other => panic!("{other}"),
        });
        let out = call(&ui, "create_terminal", json!({ "command": "a" })).unwrap();
        assert_eq!(out["terminal"], json!("new-1"));
        assert_eq!(
            out["command_result"]["error"]["code"],
            json!("invalid_arguments")
        );
    }

    #[test]
    fn unknown_and_internal_tools_are_refused() {
        let ui = Fake::new(|tool, _, _| panic!("{tool}"));
        for tool in ["send_command", "terminal_state", "rm", ""] {
            assert_eq!(call(&ui, tool, json!({})).unwrap_err().code, "not_found");
        }
        let err = call(&ui, "list_groups", json!([1])).unwrap_err();
        assert_eq!(err.code, "invalid_arguments");
    }
}
