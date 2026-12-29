//! Inglês: ocultar projetos (`app/hidden_projects.rs`).

pub const ENTRIES: &[(&str, &str)] = &[
    ("Ocultos", "Hidden"),
    ("Ocultar projeto", "Hide project"),
    ("Mostrar na lista", "Show in the list"),
    ("Ocultar projeto atual", "Hide current project"),
    ("Projeto oculto: {name}", "Hidden project: {name}"),
    (
        "Este é o único projeto à vista. Abra outro antes de ocultar este.",
        "This is the only project in sight. Open another one before hiding it.",
    ),
    (
        "{name} está oculto. Ele fica em Ocultos, no fim da lista de projetos.",
        "{name} is hidden. It is under Hidden, at the end of the project list.",
    ),
    (
        "{name} está oculto, mas ainda tem algo em andamento. Ele aparece em Ocultos até terminar.",
        "{name} is hidden, but something in it is still going on. It shows under Hidden until that ends.",
    ),
    (
        "{name} já estava no Orbit, oculto. Ele voltou para a lista.",
        "{name} was already in Orbit, hidden. It is back in the list.",
    ),
];
