//! Textos restantes da interface (janelas, colar, atualização, pedidos ao agente) em inglês.

pub const ENTRIES: &[(&str, &str)] = &[
    (
        "Os arquivos assinados são de outra versão; instalação cancelada",
        "The signed files belong to another version; installation canceled",
    ),
    (
        "Não foi possível instalar a atualização; baixe a nova versão manualmente",
        "Could not install the update; download the new version manually",
    ),
    (
        "Assinatura da atualização inválida; instalação cancelada",
        "Invalid update signature; installation canceled",
    ),
    (
        "Atualização sem assinatura publicada; baixe manualmente",
        "No signed update published; download it manually",
    ),
    (
        "Checksum da atualização não confere; instalação cancelada",
        "Update checksum mismatch; installation canceled",
    ),
    (
        "Tudo salvo, sem agentes ativos",
        "All saved, no active agents",
    ),
    ("{n} dias", "{n} days"),
    (
        "Só abas de terminal podem ir para outra janela por enquanto.",
        "Only terminal tabs can move to another window for now.",
    ),
    ("Devolver à janela principal", "Return to the main window"),
    ("Esta aba foi encerrada.", "This tab was closed."),
    (
        "Esta aba está em outra janela",
        "This tab is in another window",
    ),
    (
        "O terminal continua rodando lá. Traga a aba de volta para usá-la aqui.",
        "The terminal keeps running there. Bring the tab back to use it here.",
    ),
    ("Ir para a janela", "Go to window"),
    ("Trazer de volta", "Bring back"),
    (
        "Só abas de terminal desta janela podem flutuar.",
        "Only terminal tabs in this window can float.",
    ),
    ("Esconder painel", "Hide pane"),
    ("Mostrar painel", "Show pane"),
    ("Encaixar aqui", "Dock here"),
    (
        "Esta aba está no painel flutuante",
        "This tab is in the floating pane",
    ),
    (
        "O terminal continua rodando no painel.",
        "The terminal keeps running in the pane.",
    ),
    ("1 linha", "1 line"),
    ("{lines} linhas", "{lines} lines"),
    ("Colar no terminal?", "Paste into the terminal?"),
    ("+1 linha", "+1 line"),
    ("+{hidden} linhas", "+{hidden} lines"),
    ("Colar em uma linha", "Paste as one line"),
    (
        "Cada quebra de linha pode executar um comando assim que for colada.",
        "Each line break may run a command as soon as it is pasted.",
    ),
    ("Comando", "Command"),
    ("Enter avança. Esc fecha.", "Enter moves on. Esc closes."),
    ("Inserir no terminal", "Insert into terminal"),
    (
        "Instalado pelo winget: feche o Orbit e rode o comando copiado num terminal",
        "Installed with winget: close Orbit and run the copied command in a terminal",
    ),
    (
        "Instalado por pacote: feche o Orbit e rode o comando dnf copiado num terminal",
        "Installed from a package: close Orbit and run the copied dnf command in a terminal",
    ),
    (
        "Falha de rede ao baixar a atualização",
        "Network error while downloading the update",
    ),
    (
        "Não foi possível gravar o arquivo temporário",
        "Could not write the temporary file",
    ),
    (
        "Sem permissão para gravar em {path}; baixe a nova versão manualmente",
        "No permission to write to {path}; download the new version manually",
    ),
    (
        "Não foi possível reiniciar o Orbit",
        "Could not restart Orbit",
    ),
    (
        "Atualização automática indisponível nesta plataforma",
        "Automatic update is unavailable on this platform",
    ),
    (
        "Atualização automática disponível apenas no Windows",
        "Automatic update is only available on Windows",
    ),
    (
        "Não foi possível preparar o script de atualização",
        "Could not prepare the update script",
    ),
    (
        "Não foi possível iniciar o script de atualização",
        "Could not start the update script",
    ),
    (
        "O comando abaixo falhou no terminal",
        "The command below failed in the terminal",
    ),
    (" (sem código de saída)", " (no exit code)"),
    (" na pasta {cwd}", " in the folder {cwd}"),
    (
        ". Encontre a causa e corrija; se a correção for só o comando, me diga o comando certo.",
        ". Find the cause and fix it; if the fix is just the command, tell me the right command.",
    ),
    ("Comando:", "Command:"),
    (
        "O comando não produziu saída.",
        "The command produced no output.",
    ),
    (
        " (últimas linhas; {omitted} linhas anteriores omitidas)",
        " (last lines; {omitted} earlier lines omitted)",
    ),
    ("duração: {duration}", "duration: {duration}"),
    ("saída: {code}", "exit: {code}"),
    ("agente aguardando", "agent waiting"),
    ("agentes aguardando", "agents waiting"),
    ("agente rodando", "agent running"),
    ("agentes rodando", "agents running"),
    ("arquivo não salvo", "unsaved file"),
    ("arquivos não salvos", "unsaved files"),
    (
        "Abra um projeto para vincular conteúdo de vaults.",
        "Open a project to link vault content.",
    ),
    (
        "As configurações do projeto ainda estão carregando. Tente de novo.",
        "Project settings are still loading. Try again.",
    ),
    (
        "Este item não pode ser vinculado.",
        "This item cannot be linked.",
    ),
    (
        "Links de vault salvos. Reinicie as sessões de agente em execução para aplicar.",
        "Vault links saved. Restart running agent sessions to apply them.",
    ),
    (
        "Este repositório pede para compartilhar estas notas com ferramentas de IA:",
        "This repository asks to share these notes with AI tools:",
    ),
    ("Aprovar neste computador", "Approve on this computer"),
    (
        "Escolha qual vault usar para",
        "Choose which vault to use for",
    ),
    ("Não encontrado", "Not found"),
    ("Ambíguo", "Ambiguous"),
    ("Incluído", "Included"),
    ("Vinculado (repositório)", "Linked (repository)"),
    ("Vinculado", "Linked"),
    ("Desvincular", "Unlink"),
    ("Vincular aqui", "Link here"),
    ("Vincular no repo", "Link in repo"),
    ("Cofre", "Vault"),
    ("Pasta", "Folder"),
    ("No repositório", "In the repository"),
    ("Somente neste computador", "Only on this computer"),
    ("Mover para o repositório", "Move to repository"),
    (
        "Execuções sem restrição podem contornar as regras somente leitura dos vaults.",
        "Unrestricted runs can bypass read-only vault rules.",
    ),
];
