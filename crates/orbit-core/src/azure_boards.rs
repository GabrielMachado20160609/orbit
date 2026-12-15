//! Azure DevOps Boards: leitura do sprint atual e dos work items dele pela API REST.
//!
//! Aqui ficam só as partes puras (URLs, cabeçalho de autenticação e leitura do JSON), para que
//! sejam testadas sem rede. O token nunca passa por aqui como texto guardado: quem chama lê do
//! cofre de credenciais do sistema e o descarta depois da requisição.

use crate::i18n::{tr, trf};
use serde_json::Value;

const API_VERSION: &str = "7.1";
/// A API de work items aceita no máximo 200 ids por chamada.
pub const MAX_IDS_PER_CALL: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iteration {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Datas no formato `AAAA-MM-DD`, quando o sprint tem datas.
    pub start: Option<String>,
    pub finish: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItem {
    pub id: u64,
    pub title: String,
    pub state: String,
    pub kind: String,
    pub assigned_to: Option<String>,
}

/// Grupo de estado usado para ordenar e agrupar a lista do sprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateGroup {
    ToDo,
    Doing,
    Review,
    Done,
    Other,
}

impl StateGroup {
    /// Agrupa os estados dos processos padrão (Agile, Scrum, Basic, CMMI).
    pub fn of(state: &str) -> Self {
        match state.trim().to_ascii_lowercase().as_str() {
            "new" | "to do" | "proposed" | "approved" | "design" => Self::ToDo,
            "active" | "doing" | "in progress" | "committed" | "open" => Self::Doing,
            "resolved" | "in review" | "testing" => Self::Review,
            "closed" | "done" | "removed" | "completed" => Self::Done,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ToDo => "A fazer",
            Self::Doing => "Em andamento",
            Self::Review => "Em revisão",
            Self::Done => "Concluído",
            Self::Other => "Outros",
        }
    }
}

/// Codifica um segmento de caminho (nomes de projeto costumam ter espaços).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn base(org: &str, project: &str) -> String {
    format!(
        "https://dev.azure.com/{}/{}",
        encode_segment(org),
        encode_segment(project)
    )
}

pub fn current_iteration_url(org: &str, project: &str) -> String {
    format!(
        "{}/_apis/work/teamsettings/iterations?$timeframe=current&api-version={API_VERSION}",
        base(org, project)
    )
}

pub fn iteration_items_url(org: &str, project: &str, iteration_id: &str) -> String {
    format!(
        "{}/_apis/work/teamsettings/iterations/{}/workitems?api-version={API_VERSION}",
        base(org, project),
        encode_segment(iteration_id)
    )
}

pub fn work_items_url(org: &str, project: &str, ids: &[u64]) -> String {
    let ids: Vec<String> = ids.iter().map(u64::to_string).collect();
    format!(
        "{}/_apis/wit/workitems?ids={}&fields=System.Id,System.Title,System.State,System.WorkItemType,System.AssignedTo&api-version={API_VERSION}",
        base(org, project),
        ids.join(",")
    )
}

pub fn work_item_web_url(org: &str, project: &str, id: u64) -> String {
    format!("{}/_workitems/edit/{id}", base(org, project))
}

fn date_part(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    Some(s.get(..10).unwrap_or(s).to_string())
}

pub fn parse_current_iteration(body: &str) -> Result<Option<Iteration>, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| trf("Resposta inválida: {err}", &[("err", &e)]))?;
    let Some(first) = v
        .get("value")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return Ok(None);
    };
    let id = first
        .get("id")
        .and_then(Value::as_str)
        .ok_or(tr("Sprint sem id na resposta"))?
        .to_string();
    let attrs = first.get("attributes");
    Ok(Some(Iteration {
        id,
        name: first
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Sprint")
            .to_string(),
        path: first
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        start: date_part(attrs.and_then(|a| a.get("startDate"))),
        finish: date_part(attrs.and_then(|a| a.get("finishDate"))),
    }))
}

/// Ids dos itens do sprint, na ordem da resposta e sem repetição (pais e filhos aparecem).
pub fn parse_iteration_item_ids(body: &str) -> Result<Vec<u64>, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| trf("Resposta inválida: {err}", &[("err", &e)]))?;
    let mut ids = Vec::new();
    for rel in v
        .get("workItemRelations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for end in ["source", "target"] {
            if let Some(id) = rel
                .get(end)
                .and_then(|t| t.get("id"))
                .and_then(Value::as_u64)
            {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }
    Ok(ids)
}

pub fn parse_work_items(body: &str) -> Result<Vec<WorkItem>, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|e| trf("Resposta inválida: {err}", &[("err", &e)]))?;
    let mut items = Vec::new();
    for item in v
        .get("value")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = item.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let fields = item.get("fields");
        let field = |name: &str| {
            fields
                .and_then(|f| f.get(name))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let assigned_to = fields
            .and_then(|f| f.get("System.AssignedTo"))
            .and_then(|a| {
                a.get("displayName")
                    .and_then(Value::as_str)
                    .or_else(|| a.as_str())
                    .map(str::to_string)
            });
        items.push(WorkItem {
            id,
            title: field("System.Title").unwrap_or_default(),
            state: field("System.State").unwrap_or_default(),
            kind: field("System.WorkItemType").unwrap_or_default(),
            assigned_to,
        });
    }
    Ok(items)
}

/// Ordena por grupo de estado e, dentro dele, pela ordem original do sprint.
pub fn sort_for_board(items: &mut [WorkItem], order: &[u64]) {
    let pos = |id: u64| order.iter().position(|x| *x == id).unwrap_or(usize::MAX);
    items.sort_by_key(|it| (StateGroup::of(&it.state), pos(it.id)));
}

/// Mensagem, no idioma da interface, para um status HTTP de erro.
pub fn http_error_message(status: u16) -> String {
    match status {
        401 => tr("O token foi recusado (401). Gere um PAT com permissão de leitura em Work Items e salve de novo.").to_string(),
        403 => tr("Sem permissão para ler este projeto (403). Confira o escopo do PAT.").to_string(),
        404 => tr("Organização ou projeto não encontrado (404). Confira em Links do projeto.").to_string(),
        429 => tr("O Azure DevOps limitou as requisições (429). Tente de novo em instantes.").to_string(),
        s => trf("O Azure DevOps respondeu com erro {status}.", &[("status", &s)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_encode_names() {
        assert_eq!(
            current_iteration_url("acme", "Meu Projeto"),
            "https://dev.azure.com/acme/Meu%20Projeto/_apis/work/teamsettings/iterations?$timeframe=current&api-version=7.1"
        );
        assert!(work_items_url("acme", "p", &[3, 9]).contains("ids=3,9&fields="));
        assert_eq!(
            work_item_web_url("acme", "São", 42),
            "https://dev.azure.com/acme/S%C3%A3o/_workitems/edit/42"
        );
    }

    #[test]
    fn parses_iteration_and_its_items() {
        let it = parse_current_iteration(
            r#"{"count":1,"value":[{"id":"a1-b2","name":"Sprint 42","path":"P\\Sprint 42",
            "attributes":{"startDate":"2026-12-01T00:00:00Z","finishDate":"2026-12-14T00:00:00Z","timeFrame":"current"}}]}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(it.id, "a1-b2");
        assert_eq!(it.start.as_deref(), Some("2026-12-01"));
        assert_eq!(it.finish.as_deref(), Some("2026-12-14"));
        assert_eq!(
            parse_current_iteration(r#"{"count":0,"value":[]}"#).unwrap(),
            None
        );
        assert!(parse_current_iteration("not json").is_err());

        let ids = parse_iteration_item_ids(
            r#"{"workItemRelations":[
                {"rel":null,"source":null,"target":{"id":10}},
                {"rel":"System.LinkTypes.Hierarchy-Forward","source":{"id":10},"target":{"id":11}},
                {"rel":null,"source":null,"target":{"id":12}}]}"#,
        )
        .unwrap();
        assert_eq!(ids, vec![10, 11, 12]);
    }

    #[test]
    fn parses_and_sorts_work_items() {
        let mut items = parse_work_items(
            r#"{"count":3,"value":[
              {"id":10,"fields":{"System.Title":"Login","System.State":"Closed","System.WorkItemType":"User Story"}},
              {"id":11,"fields":{"System.Title":"Corrigir","System.State":"Active","System.WorkItemType":"Bug",
                 "System.AssignedTo":{"displayName":"Ana Lima","uniqueName":"ana@x"}}},
              {"id":12,"fields":{"System.Title":"Doc","System.State":"New","System.WorkItemType":"Task"}},
              {"fields":{}}]}"#,
        )
        .unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[1].assigned_to.as_deref(), Some("Ana Lima"));
        sort_for_board(&mut items, &[10, 11, 12]);
        let order: Vec<u64> = items.iter().map(|i| i.id).collect();
        assert_eq!(order, vec![12, 11, 10]);
        assert_eq!(StateGroup::of("In Progress"), StateGroup::Doing);
        assert_eq!(StateGroup::of("Bloqueado"), StateGroup::Other);
        assert!(http_error_message(401).contains("401"));
    }
}
