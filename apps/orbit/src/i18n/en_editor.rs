//! Inglês: editor, visualizadores, buscas e prévias de links.

pub const ENTRIES: &[(&str, &str)] = &[
    ("0 resultados", "0 results"),
    ("Agora não", "Not now"),
    ("Confiar", "Trust"),
    (
        "Ligar a análise de código nesta pasta?",
        "Turn on code analysis in this folder?",
    ),
    (
        "O servidor de linguagem roda código do projeto (build.rs, macros). Confie só em pastas que você conhece.",
        "The language server runs the project's code (build.rs, macros). Only trust folders you know.",
    ),
    (
        "Abrir arquivo do workspace (ex: app.rs ou src/main.rs:42)...",
        "Open a workspace file (e.g. app.rs or src/main.rs:42)...",
    ),
    ("Arquivo não encontrado: {path}", "File not found: {path}"),
    ("Arquivo vazio...", "Empty file..."),
    (
        "Arquivos ignorados pelo .gitignore são omitidos. Use Ctrl+O para abrir do disco.",
        "Files ignored by .gitignore are left out. Use Ctrl+O to open from disk.",
    ),
    ("Buscar no arquivo...", "Find in file..."),
    (
        "Copiado como Markdown (sem mascarar)",
        "Copied as Markdown (unmasked)",
    ),
    (
        "Copiado como Markdown ({masked} segredo(s) mascarado(s))",
        "Copied as Markdown ({masked} secret(s) masked)",
    ),
    ("Copiado como Markdown", "Copied as Markdown"),
    ("Digite para buscar", "Type to search"),
    ("Disco...", "Disk..."),
    (
        "Enter: Próximo · Shift+Enter: Anterior · Esc: Fechar",
        "Enter: Next · Shift+Enter: Previous · Esc: Close",
    ),
    (
        "Indexando arquivos de {ws_name}...",
        "Indexing files in {ws_name}...",
    ),
    ("Nenhum arquivo encontrado", "No files found"),
    (
        "Nenhum link ou arquivo sob o cursor",
        "No link or file under the cursor",
    ),
    ("Substituir por...", "Replace with..."),
    ("Substituir tudo ({count})", "Replace all ({count})"),
    ("Substituir tudo", "Replace all"),
    ("Substituir", "Replace"),
    (
        "{count} linhas mais antigas foram compactadas",
        "{count} older lines were compacted",
    ),
    ("{shown} / {total} arquivos", "{shown} / {total} files"),
    (
        "Não foi possível rodar o comando: {err}",
        "Could not run the command: {err}",
    ),
    (
        "Saída do comando local `{command}` ({status}):\n",
        "Output of local command `{command}` ({status}):\n",
    ),
    (
        "[... {count} linhas anteriores omitidas]\n",
        "[... {count} earlier lines omitted]\n",
    ),
    ("encerrado", "ended"),
    ("executando", "running"),
    ("tempo esgotado", "timed out"),
    ("1 substituição", "1 replacement"),
    ("Abrir arquivo no Orbit", "Open file in Orbit"),
    (
        "Arquivo binário não suportado no editor: {path}",
        "Binary file not supported in the editor: {path}",
    ),
    (
        "Arquivo muito grande ({size} MiB; limite de {limit} MiB)",
        "File too large ({size} MiB; limit is {limit} MiB)",
    ),
    (
        "Arquivo não é UTF-8 válido: {path}",
        "File is not valid UTF-8: {path}",
    ),
    (
        "Buffer virtual: use Salvar como",
        "Virtual buffer: use Save as",
    ),
    ("Erro ao ler {path}: {err}", "Error reading {path}: {err}"),
    ("Erro ao salvar {path}: {err}", "Error saving {path}: {err}"),
    (
        "Não foi possível abrir {path}: {err}",
        "Could not open {path}: {err}",
    ),
    ("{count} substituições", "{count} replacements"),
    ("{path} é um diretório", "{path} is a directory"),
    ("Ajustado", "Fitted"),
    ("Ajustar", "Fit"),
    (
        "Arquivo com {size} MB; a prévia desenha SVG de até {limit} MB.",
        "File is {size} MB; the preview draws SVG up to {limit} MB.",
    ),
    ("Arquivo vazio", "Empty file"),
    (
        "A prévia desenha até {limit} diagramas por arquivo.",
        "The preview draws up to {limit} diagrams per file.",
    ),
    ("Desenhando o diagrama...", "Drawing the diagram..."),
    (
        "O diagrama demorou demais para ser desenhado.",
        "The diagram took too long to draw.",
    ),
    (
        "O diagrama passa de {limit} KB e não é desenhado na prévia.",
        "The diagram is over {limit} KB and is not drawn in the preview.",
    ),
    (
        "Os diagramas abertos já usam toda a memória reservada para a prévia.",
        "Open diagrams already use all the memory set aside for the preview.",
    ),
    (
        "Desligue a prévia para corrigir o arquivo.",
        "Turn off the preview to fix the file.",
    ),
    (
        "Erro interno ao desenhar o diagrama.",
        "Internal error while drawing the diagram.",
    ),
    (
        "Este tipo de diagrama ainda não é suportado na prévia.",
        "This diagram type is not supported in the preview yet.",
    ),
    (
        "O estilo deste diagrama não é suportado na prévia.",
        "This diagram's custom style is not supported in the preview.",
    ),
    ("Expandir tudo", "Expand all"),
    ("Fundo claro", "Light background"),
    ("Fundo escuro", "Dark background"),
    ("JSON inválido", "Invalid JSON"),
    (
        "Linha {line}, coluna {column}: {err}",
        "Line {line}, column {column}: {err}",
    ),
    ("Não foi possível desenhar o diagrama", "Could not draw the diagram"),
    ("Não foi possível desenhar o SVG", "Could not draw the SVG"),
    (
        "O desenho do diagrama foi interrompido.",
        "Drawing the diagram was interrupted.",
    ),
    (
        "O tipo de diagrama \"{kind}\" ainda não é suportado na prévia.",
        "The \"{kind}\" diagram type is not supported in the preview yet.",
    ),
    (
        "O SVG não tem largura e altura válidas.",
        "The SVG has no valid width and height.",
    ),
    ("O arquivo está vazio.", "The file is empty."),
    (
        "O arquivo não é texto UTF-8.",
        "The file is not UTF-8 text.",
    ),
    ("Recolher", "Collapse"),
    ("XML inválido: {inner}", "Invalid XML: {inner}"),
    (
        "mais {count} colunas não mostradas",
        "{count} more columns not shown",
    ),
    (
        "mais {count} linhas não mostradas",
        "{count} more rows not shown",
    ),
    (
        "mais {count} linhas; recolha nós para ver o resto",
        "{count} more lines; collapse nodes to see the rest",
    ),
    ("{n} itens", "{n} items"),
    ("{total} linhas visíveis", "{total} visible lines"),
    ("Arquivos · buscando...", "Files · searching..."),
    ("Arquivos · {count}", "Files · {count}"),
    ("Arquivos · {count}+", "Files · {count}+"),
    (
        "Arquivos, notas dos vaults e comandos e saídas dos blocos deste workspace.",
        "Files, vault notes, and block commands and outputs in this workspace.",
    ),
    ("Blocos · {count}", "Blocks · {count}"),
    (
        "Buscar em arquivos, notas e blocos do workspace...",
        "Search files, notes and blocks in the workspace...",
    ),
    ("Notas · {count}", "Notes · {count}"),
    (
        "Tente outras palavras. Arquivos ignorados pelo .gitignore ficam de fora.",
        "Try other words. Files ignored by .gitignore are left out.",
    ),
    (
        "Buscar no histórico de comandos...",
        "Search command history...",
    ),
    (
        "Nenhum comando neste workspace ainda",
        "No commands in this workspace yet",
    ),
    (
        "Os comandos aparecem aqui depois de rodar num terminal com blocos.",
        "Commands show up here after they run in a terminal with blocks.",
    ),
    ("agora", "now"),
    ("há {n} dias", "{n} days ago"),
    ("há {n} h", "{n} h ago"),
    ("há {n} min", "{n} min ago"),
    ("ontem", "yesterday"),
    (
        "{workspace} · {count} comandos",
        "{workspace} · {count} commands",
    ),
    (
        "Não foi possível abrir {name}: {err}",
        "Could not open {name}: {err}",
    ),
    (
        "{name} não é uma imagem PNG, JPEG ou WebP válida",
        "{name} is not a valid PNG, JPEG or WebP image",
    ),
    (
        "{name} tem {size} e passa do limite de {limit} para o visualizador",
        "{name} is {size}, over the viewer limit of {limit}",
    ),
    (
        "A leitura da página foi interrompida",
        "Reading the page was interrupted",
    ),
    (
        "A página demorou demais para responder",
        "The page took too long to respond",
    ),
    (
        "A página não tem texto para mostrar",
        "The page has no text to show",
    ),
    (
        "A página respondeu com o código {code}",
        "The page responded with code {code}",
    ),
    (
        "Abrir no navegador integrado",
        "Open in the built-in browser",
    ),
    ("Abrir no navegador", "Open in browser"),
    ("Carregando a prévia...", "Loading the preview..."),
    (
        "Ela pode depender de scripts. Abra no navegador para ver o conteúdo.",
        "It may rely on scripts. Open it in the browser to see the content.",
    ),
    (
        "Este tipo de conteúdo não tem prévia ({mime})",
        "This content type has no preview ({mime})",
    ),
    (
        "Falha ao preparar a conexão: {err}",
        "Could not set up the connection: {err}",
    ),
    (
        "Link suspeito: a prévia não foi carregada",
        "Suspicious link: the preview was not loaded",
    ),
    ("Navegador do sistema", "System browser"),
    (
        "Não foi possível carregar a prévia",
        "Could not load the preview",
    ),
    (
        "Não foi possível conectar à página",
        "Could not connect to the page",
    ),
    ("Sem prévia para este link", "No preview for this link"),
    (
        "Só links http e https têm prévia",
        "Only http and https links have a preview",
    ),
    ("Carregando página {page}…", "Loading page {page}…"),
    ("Falha ao renderizar a página", "Could not render the page"),
    ("PDF inválido", "Invalid PDF"),
    (
        "PDF muito grande ({size} MiB; limite de {limit} MiB)",
        "PDF too large ({size} MiB; limit is {limit} MiB)",
    ),
    (
        "PDF protegido por senha não é suportado",
        "Password-protected PDFs are not supported",
    ),
    ("Página não encontrada", "Page not found"),
    ("Página vazia", "Empty page"),
    ("Página {page} de {total}", "Page {page} of {total}"),
    ("Sem páginas", "No pages"),
    ("Somente leitura", "Read-only"),
    (
        "Recarregado: o arquivo mudou fora do Orbit",
        "Reloaded: the file changed outside Orbit",
    ),
    (
        "{name} mudou fora do Orbit depois de aberto. Salve de novo para substituir a versão do disco.",
        "{name} changed outside Orbit after it was opened. Save again to replace the version on disk.",
    ),
    ("Apagado do disco", "Deleted from disk"),
    ("Salvar cria o arquivo de novo", "Saving creates the file again"),
    (
        "{name} mudou fora do Orbit, e você tem alterações não salvas aqui.",
        "{name} changed outside Orbit, and you have unsaved changes here.",
    ),
    (
        "{name} mudou fora do Orbit e tem alterações suas não salvas. Abra a aba para escolher.",
        "{name} changed outside Orbit and has unsaved changes of yours. Open the tab to choose.",
    ),
    (
        "{name} (no disco)",
        "{name} (on disk)",
    ),
    (
        "Nada foi perdido. Escolha com qual versão continuar.",
        "Nothing was lost. Choose which version to keep going with.",
    ),
    (
        "Salve de novo para substituir a versão do disco.",
        "Save again to replace the version on disk.",
    ),
    (
        "As duas versões mudaram as mesmas linhas. Escolha uma delas.",
        "Both versions changed the same lines. Choose one of them.",
    ),
    (
        "Não foi possível juntar as duas agora. Escolha uma delas.",
        "The two could not be merged right now. Choose one of them.",
    ),
    (
        "As duas versões foram juntadas. Confira e salve.",
        "The two versions were merged. Check it and save.",
    ),
    (
        "Ver a do disco",
        "View the disk one",
    ),
    (
        "Usar a do disco",
        "Use the disk one",
    ),
    (
        "Manter a minha",
        "Keep mine",
    ),
    (
        "Juntar as duas",
        "Merge both",
    ),
    (
        "Corrigir diagnósticos do arquivo com agente",
        "Fix file diagnostics with agent",
    ),
    (
        "Revisar arquivo atual com agente",
        "Review current file with agent",
    ),
    (
        "Gerar testes para o arquivo atual",
        "Generate tests for current file",
    ),
    (
        "Revisar mudanças Git com agente",
        "Review Git changes with agent",
    ),
    (
        "Gerar testes para o diff Git",
        "Generate tests for Git diff",
    ),
    ("Revisar arquivo com agente", "Review file with agent"),
    (
        "Gerar testes para este arquivo",
        "Generate tests for this file",
    ),
    ("Gerar testes", "Generate tests"),
    (
        "Revisar mudanças do escopo atual com agente",
        "Review changes in current scope with agent",
    ),
    (
        "Gerar testes para o diff atual com agente",
        "Generate tests for current diff with agent",
    ),
    ("Aviso", "Warning"),
    ("Informação", "Info"),
    ("Dica", "Hint"),
    (
        "Corrija os diagnósticos de LSP em `{path}` preservando o comportamento esperado e valide com os checks/testes do projeto:",
        "Fix the LSP diagnostics in `{path}` while preserving expected behavior and validate with the project's checks/tests:",
    ),
    (
        "... e mais {n} diagnósticos no mesmo arquivo.",
        "... and {n} more diagnostics in the same file.",
    ),
    (
        "Revise as mudanças Git no escopo \"{scope}\". Foque em bugs reais, regressões, segurança e edge cases, apontando arquivo e linha:",
        "Review the Git changes in scope \"{scope}\". Focus on real bugs, regressions, security, and edge cases, citing file and line:",
    ),
    ("... e mais {n} arquivos.", "... and {n} more files."),
    (
        "Gere testes automatizados cobrindo o diff Git no escopo \"{scope}\", seguindo os padrões de teste existentes no projeto e executando-os ao final:",
        "Generate automated tests covering the Git diff in scope \"{scope}\", following the project's existing test patterns and running them at the end:",
    ),
    (
        "Revise o arquivo `{path}` focando em bugs, segurança, edge cases e clareza, citando as linhas relevantes.",
        "Review `{path}` focusing on bugs, security, edge cases, and clarity, citing relevant lines.",
    ),
    (
        "Gere testes automatizados para o arquivo `{path}` cobrindo casos principais e edge cases, seguindo os padrões do projeto e rodando os testes ao final.",
        "Generate automated tests for `{path}` covering main cases and edge cases, following the project's patterns and running the tests at the end.",
    ),
];
