# Changelog

All notable changes to **Orbit** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Flow over Remote** (protocol only, no new screen yet): paired devices can follow one view of what needs you, the Orchestrator runs, the open agents and the queue, updated at most once per second. The desktop also reports the context, prompt cache and cost of each agent. Older clients and hosts keep working, and share links never receive it.

## [0.105.0] - 2026-12-28

### Added
- **Continue clean** (`Ctrl+K`, or the context card): opens a new tab of the same agent, in the same folder and with the same model, that starts from a short handover with the goal, files touched, key decisions, remaining steps and Git state. Works with Claude Code, Codex, Antigravity, Copilot, OpenCode and Qwen Code. The previous tab stays open.
- **Prompt cache in the status bar**: Claude tabs show how long the cache still lasts (`cache 42m`) and when it is cold. Orbit never sends anything to keep it alive.

### Changed
- **Compact agent context** only runs while the agent is idle. With the agent working, asking something or holding unsent text, Orbit says why instead of typing the command.
- **Context notice**: now a card on the agent's tab, shown at 60% of the context window (or 250k tokens on larger windows) and again at 80%. *Settings > Agents > Costs and usage* changes the first level.
- **English defaults and documentation**: automatic language detection now falls back to English when the system locale cannot be determined (Portuguese locales and explicit Portuguese selection are unchanged), internal planner, advisor and block AI prompts are written in English while replying in the task or interface language, and project documentation and packaging READMEs are standardized in English.

### Fixed
- **Claude cost estimate**: cache writes kept for 1 hour are priced at 2 times the input, not 1.25. The estimate is used when the Orbit status line is off or blocked, and was too low for those sessions.

## [0.104.0] - 2026-12-28

Update the relay (`orbit-relay`) as well to see Desktop, Server, and Relay versions with update checks in the web app.

### Added
- **Versions in the Relay web app**: Settings lists the Desktop, Server and Relay versions and whether each one is up to date, has an update (with a link to the release) or is unknown.
- **Relay version endpoint**: `GET /api/version` reports the relay version and whether a newer release exists, checking GitHub at most once every 30 minutes (`?refresh=1` allows one check per minute). `ORBIT_RELAY_UPDATE_URL` changes the address and `ORBIT_RELAY_DISABLE_UPDATE_CHECK=1` turns the check off.
- **Host version in Remote**: desktop and server now send their version and kind to paired devices.
- **Orchestrator steps build on each other**: Orbit commits what a code step changed on the step's own branch, and a dependent step starts from that commit. With several code dependencies, their commits are merged first; a conflict puts the step in **Needs attention** with the list of files, and it can run again once solved. A review runs in a detached worktree at the reviewed commit.
- **Step outcomes**: each step hands over a short result (summary, verdict, changed files, tests, commit) to the steps that depend on it, as delimited data and never as raw logs. Outcomes are saved in the run history; older runs still open.

### Changed
- **Orchestrator permissions**: steps that change code may edit files, and planning, advice, reviews and other read-only steps may not, with explicit flags for Claude Code, Codex, Antigravity, Copilot, OpenCode and Qwen Code.
- **Orchestrator isolation**: a step whose git worktree cannot be created now fails with the reason instead of running in the project folder. Outside a git repository, code steps run only in plans with a single step.
- The orchestrator runner moved to `orbit-host`, without a user interface, so that `orbit-server` can drive it too.
- **Faster startup**: the window appears before the tabs are reopened. Terminals then come back one at a time, starting with the tab on screen; agent detection, Git, notes, Orchestrator history, icons and snippets are loaded in the background. `ORBIT_STARTUP_TRACE=1` prints the timing of each phase in the terminal.

### Security
- **Orchestrator commits**: local files copied into the worktree (such as `.env`) stay out of the commit, and a credential file or a detected secret blocks it.

### Fixed
- **Orchestrator**: a task sent from the phone to a project that no longer exists is rejected instead of running in the folder of the project on screen.
- **Agent notes**: a reopened agent receives the notes linked to its own project, not those of the project on screen.

## [0.103.0] - 2026-12-26

Atualize também o relay (`orbit-relay`) para receber o novo terminal em cores reais e o fluxo **Conversa | Terminal** para todos os agentes no celular e na versão web.

### Added
- **Terminal mobile em cores reais (`orbit-relay`)**: suporte completo a ANSI 16 cores (+ bright), 256 cores, TrueColor 24-bit e estilos de texto (`bold`, `dim`, `italic`, `underline`, `strikethrough`, `inverse`, `hidden`), com escape seguro contra XSS e modo `screen` como padrão.
- **Fluxo Conversa | Terminal universal (`orbit-relay`)**: fallback automático a partir da saída do terminal para provedores sem histórico estruturado em disco (Antigravity `agy`, Copilot, OpenCode e agentes customizados), mantendo prioridade para transcripts nativos.
- **Barra de status e atalhos no terminal desktop (`orbit-relay`)**: dimensões ao vivo (`cols×rows`), controles `A-`/`A+`, Snippets, Limpar e `^C`, atalhos `Ctrl+Shift+C/V` e zoom `Ctrl+/-/0`, além do ícone do agente nas abas.

### Fixed
- **Reajuste de linhas no celular (`orbit-relay`)**: medição de largura considerando caracteres de desenho de linha (`─`) com margem de segurança, invalidação de `phoneFit` ao mudar fonte/modo/rotação/webfont e `white-space: pre` no modo `screen` ajustado para evitar quebras órfãs de divisórias `────`.

## [0.102.0] - 2026-12-26

Para ver os ícones oficiais de Copilot, OpenCode e Qwen Code no celular, atualize também o relay (`orbit-relay`).

### Added
- **Ícones oficiais dos provedores**: GitHub Copilot, OpenCode e Qwen Code agora exibem seus ícones oficiais no aplicativo, no site e no PWA do `orbit-relay`, adaptados aos temas claro e escuro.

### Fixed
- **Comparação de agentes**: corridas salvas com o Gemini CLI já não impedem o carregamento das demais.

## [0.101.0] - 2026-12-26

Para ver o novo ícone oficial e a lista atualizada de agentes no celular, atualize também o relay (`orbit-relay`).

### Changed
- **Ícone oficial unificado**: o ícone oficial do Orbit agora é usado de forma consistente no aplicativo, no `README.md`, no site (`favicon.svg`) e no PWA do `orbit-relay`.

### Removed
- **Gemini CLI**: removido do aplicativo, `orbit-server`, PWA e site (incluindo o mapa orbital). Configurações e estados antigos que referenciem o Gemini continuam abrindo sem erro.

## [0.100.0] - 2026-12-26

### Changed
- **Órbita** com visual novo: planetas em esfera com faixas, atmosfera e brilho, órbitas com profundidade, céu de estrelas no lugar da grade de pontos, agentes com brilho e um anel pulsando em quem espera você. A posição de cada projeto e agente não muda.
- **Dividir terminal** alterna sozinho entre lado a lado e empilhado. `Ctrl+Shift+D` e `Ctrl+Shift+E` fazem a mesma coisa.

### Added
- **Build de macOS (Apple Silicon / `arm64`)**: pacote `orbit-macos-arm64.tar.gz` incluído no CI e nas releases (assinado em `SHA256SUMS`; abre links no navegador do sistema, sem navegador embutido).
- **Apoiar o projeto**: opção em *Configurações > Sobre*, badge e `.github/FUNDING.yml` apontando para o GitHub Sponsors.
- **Ícone do projeto**: botão direito no projeto na barra lateral, ou *Ícone do projeto* na paleta, para usar um ícone do Orbit ou uma imagem (PNG, JPEG, WebP).
- **Ícone do provedor de IA** nos terminais, na barra lateral e nas abas, também para `claude-personal` e agentes personalizados.
- **Reordenar abas**: arraste uma aba sobre outra, na barra superior ou na vertical; uma linha mostra onde ela vai cair. A ordem é mantida ao reabrir o Orbit.
- **Variáveis de ambiente por projeto**: em *Configurações > Agentes > Variáveis de ambiente*, cada projeto pode usar o perfil ativo, um perfil próprio ou nenhum. Vale para terminais, agentes, Orquestrador e IA dos blocos; se o perfil define `CLAUDE_CONFIG_DIR`, o uso, o fluxo e a retomada das abas do Claude leem essa pasta.
- **Padrões do Claude em agentes personalizados**: um comando como `claude-personal` pode ser marcado com *É o Claude Code* e abrir com o modelo, o advisor e as permissões configurados.

### Fixed
- **Acentos no terminal (Windows)**: teclas mortas não mandam mais o acento antes da letra (`avi~ão` agora sai `avião`), e `~` + espaço digita `~`.
- **PowerShell (Windows)**: abrir um terminal não enche mais a tela de blocos com comandos antigos nem faz o título da aba piscar. Com PSReadLine 2.2 ou anterior, a integração tratava cada linha do arquivo de histórico como um comando executado.

## [0.99.0] - 2026-12-26

Para ver o Qwen Code com nome e visão Conversa no celular, atualize também o relay (`orbit-relay`).

### Added
- **Qwen Code CLI (`qwen`)**: detecção automática, iniciador de agentes (`Ctrl+Shift+A`), paleta de comandos, modelo (`--model`), orquestrador headless (`-p`), retomada de sessão (`--session-id` / `--resume`), busca de conversas antigas (`~/.qwen/projects/*/chats/*.jsonl`), visão Conversa no celular, `orbit-server` e PWA mobile (ícone neutro).

### Changed
- Site: Qwen Code adicionado à lista de agentes, mapa orbital (7 planetas enquadrados inclusive em "Know who needs you") e perguntas frequentes, além das novidades de blocos com IA, autonomia, SSH, diagnóstico/revisão/testes e ditado por voz.

### Known Limitations
- O Orbit não injeta hooks por aba no Qwen Code via linha de comando nem altera `~/.qwen/settings.json`; por isso o estado das abas segue lido pela tela (como Codex, Gemini e Antigravity), e trocar de conversa dentro de uma aba aberta (`/clear`, `/new`, `/reset`, `/resume`) não atualiza o id seguido ao reabrir ou na visão Conversa do celular. Custo/uso e Skills e agentes ainda não leem o Qwen Code.

## [0.98.0] - 2026-12-26

### Added
- **Níveis de autonomia dos agentes**: perguntar tudo (padrão), só leitura segura, regras próprias ou totalmente automático, com histórico de auto-aprovadas na caixa de entrada dos agentes. Perguntas, aprovação de plano e pedidos para sair do sandbox sempre exigem confirmação.
- **SSH com blocos automáticos**: opção por servidor ou global em Configurações > Terminal > Conexões SSH para ativar os blocos no shell remoto depois do login, sem guardar senhas.
- **Corrigir diagnósticos com agente**: botão no popup de diagnósticos do editor e comando na paleta.
- **Revisar e gerar testes**: ações no painel e na área de Git, na paleta e no menu do Explorador.
- **Ditado por voz**: cartão em Configurações > Terminal, disponível em qualquer terminal, agente e no Compositor, sem Enter automático.

## [0.97.0] - 2026-12-25

### Added
- **Explicar comando com IA**: digite `#? <comando>` no prompt (com IA no prompt ligada) ou abra `Ctrl+K` > "Explicar comando com IA" para ver o que o comando e suas flags fazem e os possíveis riscos, sem executar nada.
- **Analisar saída do bloco com IA**: ação na barra do bloco e na paleta (`Ctrl+K` > "Analisar saída do bloco com IA") para resumir a saída de qualquer bloco (com sucesso ou erro), destacar alertas e sugerir o próximo passo, com opção de continuar em uma aba de agente.
- **`orbit ask` no terminal (pipes)**: subcomando CLI `orbit ask [--format text|markdown|json] [--provider ...] [--no-stdin] "<pergunta>"` que lê a entrada do pipe, mascara segredos antes de enviar à CLI local de IA (sem abrir janela nem executar ferramentas) e imprime a resposta.
- **Correção proativa no prompt**: sugere correções de alta confiança para erros de digitação de comandos (como `gti status` -> `git status`) antes mesmo do Enter, aceitas com a seta para a direita, além da correção após "command not found".

### Changed
- Site: GitHub Copilot CLI e OpenCode adicionados à lista de agentes, mapa orbital e perguntas frequentes.

## [0.96.0] - 2026-12-25

Para ver os dois agentes novos com nome no celular, atualize também o relay (`orbit-relay`).

### Added
- GitHub Copilot CLI e OpenCode no iniciador de agentes, na paleta, na fila, no orquestrador, no `orbit-server` e no celular, com ícone neutro.
- Estado das abas dos dois: trabalhando, pedindo permissão, com pergunta ou terminou. A resposta é no terminal da aba. Vale para o Copilot 1.0.51 em diante e o OpenCode 1.19.6 em diante (linha 1) ou 2.6.7 em diante (linha 2); nas outras versões o estado é lido pela tela. Detalhes em [docs/REMOTE.md](docs/REMOTE.md#pedidos-dos-agentes).
- As abas dos dois voltam para a conversa em que estavam. As conversas do Copilot também entram na busca de conversas anteriores.

### Changed
- Configurações > Agentes > Custos e uso: "Pedidos do Claude Code" agora se chama "Pedidos dos agentes", porque também liga e desliga os avisos do Copilot e do OpenCode.

### Known Limitations
- Copilot e OpenCode ainda não têm cartão para responder pedidos, conversa em mensagens no celular, custo e uso, nem entram em Skills e agentes. As conversas antigas do OpenCode não são listadas.
- Modelo e esforço podem ser escolhidos no Copilot, mas não no OpenCode, que usa o da configuração dele.

## [0.95.0] - 2026-12-25

### Added
- `orbit-server check-config`: valida o arquivo de configuração sem iniciar o servidor.
- `orbit-server log --follow` (ou `-f`): continua imprimindo as linhas novas do log.
- `--help` próprio para cada comando do `orbit-server`. Detalhes em [docs/SERVER.md](docs/SERVER.md).

### Changed
- Dependências atualizadas (vte 0.15, tokio 1.55, tokio-tungstenite 0.30 e correções menores).

## [0.94.0] - 2026-12-25

### Added
- `orbit-server status --json`: estado do servidor em JSON (`schema_version` 1), sem segredos, para scripts e monitoramento.
- `packaging/uninstall-server.sh`: desinstala o `orbit-server`; com `--purge` remove também configuração e estado. Detalhes em [docs/SERVER.md](docs/SERVER.md).

## [0.93.1] - 2026-12-25

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Fixed
- Celular e web: botões só com ícone ou glifo e indicadores de status ganharam rótulos para leitores de tela.

### Changed
- Documentação: guia de contribuição, política de segurança, índice de `docs/` e seção de problemas comuns do servidor.
- Mais testes no relay, no servidor, no cliente remoto e no terminal.

## [0.93.0] - 2026-12-24

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Changed
- Celular: mensagens do agente na visão Conversa passam a renderizar listas numeradas, tabelas (com rolagem horizontal própria) e links `http`/`https` de forma segura.

### Fixed
- Celular: após enviar `/clear` seguido de outra mensagem na visão Conversa, o balão pendente de `/clear` desaparece assim que a nova mensagem entra no histórico.

## [0.92.0] - 2026-12-24

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Added
- **Conversa no celular**: nas abas de agente, o celular abre a conversa como mensagens, com o que o agente fez resumido em uma linha e o pedido de permissão logo abaixo. O terminal fica a um toque. Vale para Claude Code, Codex e Gemini. Detalhes em [docs/REMOTE.md](docs/REMOTE.md#conversa-com-o-agente-no-celular).

### Changed
- Celular: o campo de mensagem de um agente cresce com o texto, e Enter no teclado do aparelho quebra a linha; o botão envia.

### Fixed
- Celular: tocar na saída do terminal não abre a aba de novo.
- Editar a imagem de fundo no `config.toml` com o Orbit aberto passa a valer na hora, sem reiniciar (correção de @GabrielMachado20160609).

## [0.91.0] - 2026-12-24

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Added
- **Terminal do tamanho do celular**: ao abrir uma aba no celular, o terminal passa a ter as colunas e linhas da tela dele, e volta ao tamanho do computador quando você sai ou volta a usar a aba no computador. Detalhes em [docs/REMOTE.md](docs/REMOTE.md#tamanho-do-terminal-no-celular).
- O log de início do `orbit-server` e o registro `start` do log de acesso mostram a versão do servidor.

### Changed
- Celular: Esc, Tab, as setas e Enter ficam sempre à vista acima do campo de mensagem; as outras teclas vêm ao deslizar a fileira.

## [0.90.0] - 2026-12-24

### Added
- **Instalador do Orbit Server para Linux**: `sudo bash packaging/install-server.sh` baixa o binário (`x86_64` ou `arm64`), confere a assinatura e o SHA-256, cria o usuário, a configuração de exemplo e a unidade systemd. Detalhes em [docs/SERVER.md](docs/SERVER.md).

### Fixed
- No Windows, os cartões do terminal ficam no lugar certo depois de mudar o tamanho da janela.

## [0.89.0] - 2026-12-23

### Added
- **Cartões na saída**: testes (`cargo test`, pytest, Jest e Vitest) aparecem com quantos passaram e falharam, o arquivo de cada falha, e botões para mandar as falhas ao agente ou rodar só o que falhou; respostas JSON viram tabela. Detalhes em [docs/OUTPUT-CARDS.md](docs/OUTPUT-CARDS.md).
- **Enquanto você estava fora**: um resumo na volta com quem espera você, o que terminou e o gasto. Detalhes em [docs/AWAY-SUMMARY.md](docs/AWAY-SUMMARY.md).

## [0.88.0] - 2026-12-23

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Added
- **Órbita**: uma aba com os agentes de todos os projetos abertos, em um mapa e em cartões para responder pedidos, ver o que cada um faz e mandar um novo pedido (`Ctrl+Shift+Y`). Detalhes em [docs/AGENT-MAP.md](docs/AGENT-MAP.md).
- **Conversas antigas no celular**: procurar e continuar conversas do Claude Code, Codex, Gemini e Antigravity, no computador ou no Orbit Server.
- **Modelo e worktree no celular**: escolher o modelo ao abrir um agente e, no computador, abrir em uma worktree própria.

## [0.87.0] - 2026-12-23

Para as novidades do celular, atualize também o relay (`orbit-relay`).

### Added
- **Skills e agentes**: uma tela com o que o Claude Code, Codex, Gemini e Antigravity leem do projeto e da sua pasta de usuário, para criar, editar no Orbit e mandar para a lixeira. Servidores MCP e hooks aparecem sem nenhum valor. Detalhes em [docs/LIBRARY.md](docs/LIBRARY.md).
- **Skills no celular**: listar, ler, criar, editar e apagar, do computador ou do Orbit Server.
- Celular: fechar um terminal do computador e teclas Shift Tab, esquerda e direita.
- **Lateral por projeto**: quantos agentes esperam você, terminaram ou estão rodando.

### Changed
- Pedidos de Read, Glob e Grep mostram o arquivo ou a busca numa linha.
- Saída só é recolhida quando esconde três linhas ou mais.

### Fixed
- Blocos de comando, imagens e busca acompanham o texto quando o terminal muda de tamanho, sem perder o histórico.
- Textos de uma linha terminam em reticências em vez de quebrar letra a letra.
- Celular: o agente aberto com um pedido agora começa sozinho, e uma nota que mudou não é gravada por cima.
- Compartilhar aba por link volta a copiar o link.
- Linux: a lista de processos não conta cada thread como um processo.

## [0.86.0] - 2026-12-23

### Added
- **Menu no Explorador**: novo arquivo ou pasta, abrir no editor externo ou no sistema, mencionar no pedido ao agente e mover para a lixeira.
- **Arquivo mudado fora do Orbit**: com alterações não salvas, o Orbit avisa e deixa ver a versão do disco, escolher uma das duas ou juntar as duas.
- **Abas de agente com o assunto da conversa**, também no celular, e atalho para o próximo agente que espera você (`Ctrl+Shift+J`). Quem terminou aparece separado de quem precisa de você.
- **Novidades** depois de atualizar, também pela paleta.
- Ícones oficiais do Claude, Codex, Gemini CLI e Antigravity; página própria de Notificações nas configurações.
- Selecionar e copiar mais do que cabe na tela do terminal, e mouse repassado ao programa que o pede.
- Celular: aviso quando a conexão cai, com a hora dos dados na tela.

### Changed
- Cartões de pedido recolhidos numa linha.
- Binários menores.

### Fixed
- Editor: desfazer e refazer, rolagem, foco do teclado e avisos fora do texto.
- Botões da janela e busca sempre na tela, mesmo com muitas abas.
- Sem placa de vídeo: texto inteiro e números de linha certos.
- Windows: número da linha do cursor legível.
- Configurações: cada página abre no começo e a busca acha todas as opções.

## [0.85.0] - 2026-12-23

Para as novidades do celular, atualize também o relay (`orbit-relay`), porque é ele que entrega o app. Quem usa o Orbit Server segue "Atualizar um servidor já instalado", em [docs/SERVER.md](docs/SERVER.md).

### Added

**Agentes**
- **Responder aos pedidos do Claude Code**: quando ele pede permissão, faz uma pergunta ou quer aprovação de um plano, o pedido aparece inteiro num cartão, na lista de agentes e no celular pareado, com botões para responder. A primeira resposta vale em todos os lugares, e o diálogo do terminal continua funcionando. Pede o Claude Code 2.1.80 ou mais novo; os outros agentes seguem só com o aviso de que esperam você.
- **Fila de pedidos**: escreva o que vem depois e cada agente livre pega o próximo. A fila espera permissões, perguntas e o texto que você ainda não enviou, e pausa se um pedido para no meio. Se o Claude Code chega ao limite de uso, ela continua sozinha quando ele volta. Detalhes em [docs/QUEUE.md](docs/QUEUE.md).
- **Desfazer um pedido**: volta os arquivos ao que eram antes de um pedido a um agente, inclusive o que ele mudou por comando. O que você mudou depois fica, o histórico do Git não muda e dá para desfazer o desfazer. As cópias ficam só no computador, por 7 dias. Detalhes em [docs/UNDO.md](docs/UNDO.md).
- **A mesma tarefa em vários agentes**: de 2 a 5 agentes recebem o mesmo pedido, cada um na própria worktree, e você compara os resultados e traz um para o projeto. O Orbit confirma antes, porque cada agente gasta por conta própria. Detalhes em [docs/SAME-TASK.md](docs/SAME-TASK.md).
- **Conversas antigas**: busca as conversas do Claude Code, Codex, Gemini e Antigravity deste computador e continua uma delas numa aba. Codex, Gemini e Antigravity também voltam à conversa ao reabrir o Orbit. Detalhes em [docs/CONVERSATIONS.md](docs/CONVERSATIONS.md).
- **Aviso de gasto**: com um valor em *Configurações > Agentes > Custos e uso*, cada aba avisa ao chegar a 80% dele e quando passa, com um botão para interromper o agente. Na assinatura, o aviso diz que o valor é o equivalente na API. Detalhes em [docs/COSTS.md](docs/COSTS.md).

**Git e worktrees**
- **Comentar linhas do diff**: clique no número de uma linha, escreva o que mudar e mande todos os comentários a um agente numa mensagem só. Detalhes em [docs/REVIEW.md](docs/REVIEW.md).
- **Worktrees prontas para usar**: uma worktree nova recebe o `.env` e os outros arquivos locais que o Git ignora, e roda o comando de preparo que você escolher para o projeto. Vale também para o Orquestrador e para os agentes que você cadastrou. Detalhes em [docs/WORKTREES.md](docs/WORKTREES.md).
- **Worktrees do projeto**: commits, PR e testes de cada worktree numa tela, com botões para pedir o commit, criar o PR, pedir a correção e limpar a pasta e a branch sem perder commits.
- **Aviso dos testes de um PR**: o Orbit conta quando terminam e, se falharam, pede a correção ao agente com um clique. Usa o `gh`; para desligar, *Configurações > Terminal > Notificações > Notificar testes de PR*.
- **Fila e worktrees na API local e no MCP**: oito ferramentas novas, e `start_agent` aceita a pasta em que o agente abre. Detalhes em [docs/API.md](docs/API.md).

**Celular e navegador**
- **Avisos que dizem o motivo**: o celular mostra qual agente parou e o que ele precisa, e o toque abre a aba. O texto vai cifrado, direto do computador, e a inscrição não se perde quando o relay reinicia.
- **Fila, comentários no diff e worktrees no celular**: acompanhe e pause a fila, ponha pedidos, comente linhas de um diff e peça a correção dos testes de um PR.
- **Fotos e arquivos**: anexe do celular, ou solte e cole na tela larga do navegador. O envio é cifrado e continua de onde parou se a conexão cair.
- **App em inglês**: segue o idioma do navegador, e *Ajustes > Idioma* fixa um dos dois.

**Orbit Server**
- **Fila de pedidos no servidor**: os agentes seguem os pedidos com o seu computador desligado. Depois de um reinício ela volta pausada; `resume_queue_after_restart = true` faz ela seguir sozinha. Um pedido que parou no meio fica à vista e nunca sai de novo sozinho.
- O guia ganhou os passos para atualizar um servidor já instalado e para voltar à versão anterior.

### Changed
- **Windows sem placa de vídeo** (acesso remoto, máquina virtual): a tecla aparece no mesmo tempo que no PowerShell aberto direto, em vez de 160 a 290 ms depois.
- **Orbit Server**: o serviço do `systemd` define `CLAUDE_CONFIG_DIR`, para o Claude Code guardar as respostas dele, e abre mesmo sem as pastas do Codex e do Gemini.
- Opus 5.6 e Sonnet 5.6 entram na tabela de preços usada na estimativa de custo.

### Fixed

**Windows**
- O terminal não trava mais por 0,2 a 0,4 s na primeira vez que aparece um ícone ou emoji.
- O Orbit percebe quando o shell ou o agente de uma aba termina.
- A atualização do Orbit portátil funciona numa pasta com acento no caminho.
- Criar nota pelo celular ou pela API não responde mais "Caminho fora do vault".

**Git e editor**
- Preparar trechos e linhas funciona em arquivos com CRLF, em Latin-1, novos, apagados e renomeados.
- Mensagens de commit mantêm as linhas que começam com `#`, e mudar o título no rebase mantém a descrição.
- "Usar a minha versão" fica com a sua versão também no rebase, e dá para escolher o lado que apagou o arquivo.
- O editor mantém as linhas em branco do fim do arquivo, e o painel Git não para mais de atualizar sozinho.

**Abas e agentes**
- Comandos cuja tela fica na lateral abrem a lateral quando ela está recolhida.
- Com uma aba de servidor na frente, os atalhos não agem mais na aba local escondida atrás dela.
- Uma mensagem na fila do Orquestrador roda no projeto em que foi enviada.
- Um texto que espera um agente novo abrir não responde mais à pergunta de confiar na pasta.
- Depois de um `/clear` no Claude Code, o Orbit reabre a conversa nova.
- Sem placa de vídeo, janelas e menus com sombra não ficam mais pretos, e ícones de um traço só aparecem.

**Celular, relay e Orbit Server**
- Muita saída no terminal não some mais nem para a tela do celular.
- Um arquivo, nota ou diff muito grande não derruba mais a conexão, e uma nota que chegou cortada não pode ser salva por cima da inteira.
- Uma conexão morta com o relay é percebida e refeita em até um minuto.
- Git, Arquivos e Notas mostram o projeto em que você está, e textos enviados não voltam ao campo.
- No Orbit Server, o Enter chega aos agentes, shells encerrados saem da lista e as sessões não se perdem quando uma pasta não está disponível ao ligar.

### Security
- Um pedido de permissão só tem o botão de permitir quando dá para ver o pedido inteiro, e um segundo clique logo depois não responde ao pedido seguinte.

## [0.84.0] - 2026-12-22

### Added
- **API local e servidor MCP**: Claude Code, Claude Desktop e outros programas do computador passam a operar o Orbit: criar, organizar e fechar grupos e terminais, rodar comandos e receber saida e codigo de saida, digitar, esperar um comando ou agente terminar, abrir agentes, ler arquivos, usar Git, notas, busca, Orquestrador e os comandos da paleta. Vem desligada; ligue em *Configuracoes > Remoto > API local e MCP*, em so leitura ou controle total, e copie dali a configuracao do Claude. So escuta no proprio computador, exige um codigo que muda a cada abertura, recusa paginas da web, nao digita senhas e mascara os segredos do cofre. O comando `orbit mcp` e o servidor MCP; scripts podem usar a API HTTP direto. Detalhes em [docs/API.md](docs/API.md).

## [0.83.0] - 2026-12-22

### Added
- **Instalador para Windows**: cada release passa a trazer `orbit-windows-x86_64-setup.exe`, que instala sem pedir administrador, cria o atalho no menu Iniciar e aparece em Aplicativos instalados. O Orbit instalado se atualiza pelo proprio instalador, em silencio; o `orbit-windows-x86_64.exe` continua como versao portatil e se atualiza como antes. As configuracoes sao as mesmas nos dois e ficam depois da desinstalacao.

### Fixed
- Windows: o Orbit abre em maquinas sem o "Visual C++ Redistributable", porque o runtime agora vai dentro do executavel.

## [0.82.0] - 2026-12-22

### Added

- **Opacidade da janela no Windows**: *Settings > Appearance > Transparency* agora funciona no Windows, na janela principal e nas destacadas, e vale na hora, sem reiniciar. No Windows o texto também fica translúcido.

### Fixed

- **Terminal sem travadas no fim dos comandos (Windows)**: o estado e os custos são gravados fora da thread da interface, e a tela só é redesenhada quando `config.toml` ou `themes/` mudam.

## [0.81.1] - 2026-12-20

### Fixed

- Linux: when Orbit is installed from a system package (`/usr/bin/orbit`) or its folder is not writable, the updater no longer downloads first; it copies `sudo dnf upgrade --refresh orbit` (if the dnf repo is present) or opens the release page, and a failed install no longer leaves the button stuck on "Restart to update". Detection is cached once per process and restricted to Linux so macOS is unaffected.

## [0.81.0] - 2026-12-20

### Added
- **Orbit Server (Fase 2b — abas remotas)**: as sessões dos projetos do servidor aparecem na barra lateral e abrem como abas no desktop, com o mesmo terminal (cores, cursor, teclado): retrato da tela ao abrir, entrada por `Input`, saída em ordem com `Ack`, `Resize` automático quando o servidor anuncia a capability e reassinatura ao reconectar. O `+` do projeto abre um shell novo no servidor (`OpenShell`), *Encerrar no servidor* fecha a sessão lá (`close_session`). Escrita e redimensionamento passam pelo trait `SessionTransport` (PTY local ou servidor); links de arquivo, explorador e ações de bloco locais ficam desativados nas abas remotas com aviso curto.
- **Orbit Server (Fase 2a — desktop como cliente)**: Configurações › Remoto ganha o cartão *Servidores*: cole o link de `orbit-server pair` para parear o desktop com um ou vários servidores ao mesmo tempo. A identidade do desktop e os servidores ficam em `servers.json` (0600, permissões apertadas de volta se estiverem abertas); cada servidor reconecta sozinho e seus projetos aparecem na barra lateral com ícone de nuvem, nome do servidor e status.
- **Orbit Server (`apps/orbit-server`, Fases 1a, 3 e 4)**: novo binário Linux headless `orbit-server` que mantém terminais e agentes (Claude Code, Codex, Antigravity, Gemini) ativos 24h acessíveis via `orbit-relay` cifrado sem abrir portas TCP; suporta `run`, `pair` (QR Unicode + URL via socket Unix `0600`), `devices`, `revoke`, `status` e `log`, recusa rodar como root (`UID 0`), exige identidade `0600`, persiste sessões/scrollbacks a cada 30s e em `SIGTERM`, atende o protocolo v2 completo + Arquivos, Git e Notas remotos, gera binários `aarch64` e `x86_64` no CI, e inclui unidade endurecida `packaging/orbit-server.service`, `Dockerfile` opcional e guia da Oracle Cloud em `docs/SERVER.md`.
- **Orbit Server (Fase 1b — Protocolo remoto v2)**: sobe `PROTOCOL_VERSION` para `2` mantendo retrocompatibilidade total com clientes v1; `Hello` passa a anunciar `capabilities` opcionais (`server`, `resize`, `open_shell`, `close_session`, `create_workspace`, `agent_permissions`, `access_log`), adiciona `Resize` (`20..=500` x `5..=200` com broadcast `CSI 8;rows;cols t` para outros clientes), `OpenShell`/`SessionOpened`, `CloseSession`, `CreateWorkspace` (com validação `canonicalize` em `allowed_roots`), `AccessLog`/`AccessLogResult` e opção `skip_permissions` em `StartAgent`. Convidados somente leitura continuam bloqueados com `read_only`.
- **Orbit Server (Fase 1c — PWA tela larga)**: em telas a partir de 900px o Orbit Remoto vira um layout de desktop com barra lateral de projetos/sessões, abas e terminal interativo xterm.js (cores, cursor, `Resize` automático pelo addon fit; arquivos em `vendor/`, MIT); botões de fechar sessão, novo projeto, permissões do agente e log de acessos só aparecem quando o host anuncia a capability; atalhos Alt+T/W/[/]/K; trava local opcional do navegador (senha PBKDF2 ou Passkey); cache do service worker `v18`.

### Changed
- **Orbit Server (Fase 0b — `orbit-host::remote`)**: extraida do `app.rs` e `remote.rs` a logica pura do protocolo remoto (`RemoteProtocolState`, `HostBackend`, `dispatch`/`dispatch_or_passthrough`, janelas de credito, validacoes de entrada/prompt e isolamento de convidados somente leitura) para `crates/orbit-host`, sem Iced e sem tokio.

## [0.80.0] - 2026-12-19

### Added
- **Notas, fila do Orquestrador e Uso/Cotas no app mobile**: novas mensagens opcionais no protocolo remoto (`list_notes`/`read_note`/`save_note` com validação de caminho no vault, `get_orchestrator_state`/`send_orchestrator_task` integrado à fila de mensagens do Orquestrador, e `get_agent_usage` expondo cotas de 5h/7d do Claude Code e Antigravity + totais de custo); os projetos no celular agora espelham as 5 abas do desktop (`Sessões · Arquivos · Git · Grafo · Notas`) e a navegação ganha a tela `Uso`.
- **Git completo e grafo de branches no app mobile**: novas mensagens opcionais no protocolo remoto (`git_status`, `git_diff`, `git_log`, `git_commit_files`, `git_stage`, `git_commit`, `git_sync`, `git_refs` e `git_checkout`) executadas em background no desktop com deteccao de segredos antes do commit; nova aba `Git` dentro de cada projeto no celular com Alteracoes (preparar/tirar do stage, diff colorido linha a linha, commit com alerta de segredo, Fetch/Pull/Push), Historico com grafo SVG de branches igual ao desktop, detalhe de commits e painel de Branches/Stashes/Tags com troca de branch.
- **Explorador e visualizador de arquivos no app mobile (espelho do Orbit desktop)**: novas mensagens opcionais no protocolo remoto (`list_dir`/`dir_listing` e `read_file`/`file_content`) com validacao de caminho por `canonicalize`, limite de 256 KiB e deteccao de binario; nova aba `Arquivos` dentro de cada projeto no celular com navegacao por pastas, breadcrumb, indicacao de arquivos modificados no Git, visualizador de codigo com destaque de sintaxe na paleta do desktop e seletor dos 6 acentos do Orbit em Ajustes.
- **Fila de mensagens no Orquestrador**: permite enviar novas mensagens enquanto o Orquestrador está em execução; cada mensagem entra na fila exibida na interface e é processada automaticamente ao final da execução atual.

### Changed
- **Novo crate `orbit-host` (Orbit Server, Fase 0a)**: o ciclo de vida dos terminais e agentes (abrir shell, agente embutido ou personalizado, escrever, redimensionar, fechar e recolher a saida) saiu do `app.rs` para o `SessionHost`, sem Iced e sem tokio, junto com a montagem da pasta, shell, variaveis de ambiente, argumentos de resume e tamanho inicial de cada sessao. Nenhuma mudanca para quem usa o app; e a base do futuro `orbit-server`.

### Fixed
- **Atualizacao automatica no Windows**: corrige a substituicao do executavel ao substituir `timeout` (que falhava sem console) por espera com `ping`, normalizar caminhos com prefixo verbatim (`\\?\`), limpar `.old` antes de mover, verificar permissao de escrita antes de encerrar o app, iniciar o atualizador via `ComSpec` com `CREATE_NO_WINDOW` e stdio nulo, e registrar falhas em `%TEMP%\orbit-update.log`.

## [0.79.0] - 2026-12-19

### Changed
- **App remoto mobile redesenhado e com novos controles**: visual mais limpo com listas agrupadas estilo iOS, tema selecionavel (Auto/Escuro/Claro) e anel orbital nas sessoes ativas. Novas funcoes de controle no celular: troca rapida de computador e inicio rapido (`+`) no topo, seletor de abas no cabecalho do terminal, menu do terminal com alternador Blocos/Tela inteira, zoom de fonte (`A-/A+`), copiar saida e `Ctrl+C`, snippets rapidos editaveis de 1 toque, editor de mensagem longa multi-linha, teclas `Enter`/`y`/`n`, auto-scroll inteligente com botao descer, preservacao do texto digitado durante saida ao vivo e botao de atualizar app nos Ajustes.

### Fixed
- **Atualizacao automatica do PWA no iOS (relay web)**: o `orbit-relay` passa a enviar `Cache-Control: no-cache` para `sw.js`, `index.html` e scripts do app, o Service Worker (`v14`) usa network-first para os arquivos do app com recarga sem cache no `install`, e o `app.js` verifica atualizacoes ao voltar ao primeiro plano e recarrega automaticamente no `controllerchange`.

## [0.78.0] - 2026-12-19

### Added
- **Uso do Antigravity (agy) como o do Claude**: abas do `agy` abrem com a linha de status do Orbit (`--settings`), que le o JSON que o Antigravity passa a ela. A barra de status mostra a cota de 5 horas e da semana do grupo de modelos em uso (Gemini, ou Claude e GPT), ou o custo para quem entra com chave de API, e os tokens com o contexto usado. A tela "Custos e uso" ganha o cartao "Antigravity: cota" e lista as sessoes do agy. A linha de status do usuario no Antigravity continua aparecendo, e sem ela a linha padrao do agy segue na tela.
- **Tela Sobre nas Configuracoes**: nova secao "Sobre" em Configuracoes com versao atual, plataforma, licenca MIT, botao para verificar atualizacoes e links do projeto (GitHub, Releases, Politica de privacidade e Licenca).
- **Repositorio dnf no GitHub Pages**: job opcional no CI (ativado por `DNF_REPO`) que assina o RPM da release, gera os metadados assinados com `createrepo_c` e publica em `cpracideli.github.io/orbit/rpm/` (`packaging/orbit.repo`) para instalar com `dnf install orbit`. O pacote `.rpm` passa a depender de `libwayland-client` em vez de `wayland-devel`.

### Security
- **Assinatura GPG em `SHA256SUMS` verificada pelo atualizador**: o CI gera `SHA256SUMS` de todos os arquivos da release e assina com a chave GPG do projeto (`SHA256SUMS.asc`, fingerprint `ABAF67223F22E2EAF7543702F2D581D8563F8510`). O atualizador automatico agora exige `SHA256SUMS` e `SHA256SUMS.asc`, valida a assinatura com a chave publica embutida e confere o hash antes de instalar (falhas apagam o arquivo baixado).

### Changed
- **CI mais rapido**: cache do Cargo gravado apenas na `main`, cancelamento de execucoes antigas e remocao do build duplicado no Windows.

### Fixed
- **Contexto do Codex** usa a janela que o proprio Codex informa, em vez da estimativa feita para o Claude.
- **Build sem a feature `browser`**: removido `#[allow(dead_code)]` duplicado em `WEBVIEW2_BROWSER_ARGS` que falhava no Clippy.

## [0.77.0] - 2026-12-19

### Added
- **Preparado para o winget**: manifesto do pacote `cpracideli.Orbit` (tipo portable, comando `orbit`), validado no CI num Windows limpo e enviado ao winget-pkgs a cada nova release depois que a primeira versao for aceita. Quando o Orbit roda de uma pasta do winget, a atualizacao automatica nao troca o executavel: copia `winget upgrade --id cpracideli.Orbit --exact` e avisa na barra de status.
- **Chave GPG publica dos releases** em `docs/release-key.asc` (fingerprint `ABAF67223F22E2EAF7543702F2D581D8563F8510`), para conferir os arquivos baixados.

### Changed
- **Cores de sintaxe mais fieis no editor e na area de Git**: destaque proprio com as linguagens do two-face (TypeScript, TSX, TOML, PowerShell, SCSS e outras) e tema no estilo Dark+ / Light+ que puxa strings, numeros e comentarios das cores do tema do Orbit. Variaveis, chamadas, tipos e modulos que a gramatica deixava sem cor (Rust, Python, Go...) ganham cor pelo formato. Diffs (unificado e lado a lado), arvore de arquivos, blame e conflitos usam as mesmas cores.

## [0.76.0] - 2026-12-19

### Security
- **Servidor de linguagem so liga em pasta confiavel**: abrir um arquivo numa pasta nova nao liga mais na hora o rust-analyzer, typescript-language-server, pyright e afins, que rodam codigo do proprio projeto. A barra do editor pergunta "Ligar a analise de codigo nesta pasta?" com Confiar e Agora nao; a confianca fica em `lsp_trusted_folders` no `config.toml` e vale para as subpastas. Na primeira vez depois de atualizar, cada pasta pergunta uma vez.

### Changed
- **Editor mais rapido em arquivos grandes**: saber se a aba tem alteracoes nao monta mais o texto inteiro a cada tecla, e a busca (`Ctrl+F`) usa as linhas direto do editor, com caminho rapido sem alocacao para texto sem acento.

## [0.75.0] - 2026-12-19

### Added
- **Submodulos, worktrees e pull requests na area de Git**: a barra lateral mostra os submodulos (com rotulo quando nao foram baixados, estao em outro commit ou tem conflito, e "Baixar ou atualizar"), as worktrees (abrir terminal, copiar caminho, remover com confirmacao) e os pull requests abertos do GitHub (pelo `gh` ou pela API REST), com abrir no GitHub, checkout e filtro do grafo. Os PRs sao so leitura.

### Security
- **Atualizacao automatica confere o SHA-256**: o Orbit calcula o SHA-256 do arquivo baixado e so instala se bater com o codigo que o GitHub publica para o arquivo da release; se nao bater, apaga o arquivo e avisa. Release sem esse codigo nao instala sozinha: o aviso leva a pagina da release.

## [0.74.0] - 2026-12-19

### Added
- **Historico e blame de arquivo na area de Git**: no cabecalho do arquivo (alteracoes locais, commit e arvore de arquivos), um botao abre os commits que mexeram naquele arquivo e outro mostra quem escreveu cada linha; um clique leva ao commit no historico.
- **Branches favoritas**: marcar pelo menu da branch; ficam numa secao com estrela no topo da barra lateral e sao guardadas no `.git/config` do repositorio.
- **Grafo de uma branch so**: "Mostrar so esta no grafo" ou so as favoritas, com um botao no cabecalho do historico para voltar a mostrar todas.
- **Arrastar branch para mesclar ou fazer rebase**: solte uma branch (local ou remota) numa branch local e escolha entre mesclar ou fazer rebase; se o destino nao e a branch atual, o Orbit faz checkout antes.
- **Reordenar o rebase interativo arrastando**: cada commit ganha uma alca para mudar de lugar; as setas continuam funcionando.

### Fixed
- Diff lado a lado: quando uma linha longa quebra so de um lado, o outro lado acompanha a altura.

## [0.73.0] - 2026-12-19

### Added
- **Diff no detalhe do commit na area de Git**: a aba Commit mostra, depois da mensagem, o diff de cada arquivo um embaixo do outro; um clique no cabecalho recolhe ou abre o arquivo. Commits muito grandes mostram os primeiros 60 arquivos (ou cerca de 6 mil linhas) e avisam que o resto esta em Alteracoes.
- **Arvore de arquivos do commit**: nova aba com todos os arquivos do repositorio naquela versao, com os alterados em destaque; clicar num arquivo mostra o conteudo dele naquela versao, com numeros de linha. Pastas abertas e arquivo escolhido continuam ao trocar de commit.
- **Diff lado a lado**: um botao no cabecalho do diff alterna entre unificado e lado a lado, nas alteracoes locais, na aba Alteracoes e na aba Commit; nas alteracoes locais ainda da para escolher linhas para preparar, tirar ou descartar.

### Changed
- O cabecalho do commit ficou mais baixo (SHA e pais na mesma linha) para sobrar espaco para o diff.

### Fixed
- Agentes instalados pelo npm no Windows (Claude, Codex, Gemini) abrem sem passar pelo `cmd /C`: a linha de status no `--settings`, prompts com quebra de linha e nomes de arquivo com `&` ou `%` nao quebram mais a aba nem viram comando.

### Security
- Enderecos `orbit://` com pasta de rede (`\\servidor\pasta`) sao recusados, para que um link de pagina nao faca o Windows se conectar ao servidor e entregar o hash NTLM.

## [0.72.0] - 2026-12-19

### Added
- **Resultado do conflito editavel na area de Git**: no conflito em tres colunas, "Editar" abre o resultado num editor, comecando pela escolha feita ou pelas duas versoes juntas. O texto digitado conta como resolvido e e o que vai para o arquivo; escolher um lado depois troca o texto pela escolha.
- **Botao de commit explica o que falta**: desligado, fica cinza com borda e diz embaixo o motivo (preparar arquivos, escrever o resumo ou terminar o rebase). O resumo ganha contador de caracteres (aviso acima de 50, perigo acima de 72).

### Changed
- Area de Git: o fetch se chama "Fetch" tambem em portugues, cada botao da barra de cima tem dica ao passar o mouse e a caixa do historico vira "Filtrar por mensagem, autor ou hash".
- Rotulos do painel de fluxo sem caixa alta.

### Fixed
- **Editor nao apaga mais mudancas feitas fora do Orbit**: ao salvar, se o arquivo mudou no disco (agente, Git ou outro editor), o Orbit avisa e so grava no segundo `Ctrl+S`. Uma aba sem alteracoes proprias recarrega sozinha o arquivo novo.
- O Orbit nao fecha mais ao trocar ou abrir abas em maquinas sem placa de video (acesso remoto, maquina virtual): o renderizador por software ordenava regioes de redesenho invalidas e entrava em panico.

## [0.71.0] - 2026-12-19

### Added
- **Custos e uso do Claude**: o Orbit registra o custo de cada sessao do Claude Code e mostra, para quem usa assinatura (Pro, Max, Ultra), o percentual usado da janela de 5 horas e da semana, com o horario em que cada uma reinicia; para quem usa a API da Anthropic, o Microsoft Foundry, o Bedrock ou o Vertex, mostra o custo da aba, do dia, de 7 e de 30 dias. O dado e o mesmo do `/usage`, lido pela linha de status do Claude Code (uma linha de status sua continua aparecendo); sem ele, o custo e estimado pelos tokens com a tabela de precos. Fica na barra de status da aba do Claude e na tela "Custos e uso" (paleta ou clique na barra), com historico das sessoes, exportar CSV e limpar. Configuracoes > Agentes > "Custos e uso" escolhe Automatico, Assinatura ou API e desliga a leitura.

### Fixed
- Area de Git em ingles: o botao de fetch dizia "Search" e o de recarregar dizia "Update"; agora sao "Fetch" e "Reload", ao lado de "Pull" e "Push". Em portugues o botao de recarregar passa a se chamar "Recarregar".

## [0.70.0] - 2026-12-18

### Added
- **Conflitos em tres colunas na area de Git**: um arquivo em conflito abre lado a lado a minha versao, o resultado e a versao deles. Cada conflito tem "Usar a minha", "Usar a deles", "As duas" e "Deles e minha", ou tudo de uma vez; as linhas iguais ficam resumidas. "Salvar e marcar resolvido" grava o arquivo e o prepara, mantendo quebras de linha CRLF e o fim do arquivo como estavam.
- **Rebase interativo na area de Git**: no detalhe de um commit da branch atual, "Rebase interativo" abre a lista dos commits depois dele. Cada um pode ser mantido, ter a mensagem trocada, ser juntado ao anterior (com ou sem a mensagem) ou removido, e as setas mudam a ordem. A lista avisa antes de comecar quando algo nao fecha, e o rebase so roda com a arvore limpa; conflitos caem na mesma faixa de Continuar e Abortar.

## [0.69.0] - 2026-12-18

### Added
- **Area de Git no menu lateral, no estilo do Fork**: um item novo na barra de atividades abre o Git em tela cheia. A barra lateral mostra alteracoes locais, todos os commits, branches em pastas, remotos, tags e stashes, com filtro. O historico traz o grafo de branches colorido, rotulos de branch e tag, autor, hash e data; o detalhe do commit tem abas Commit e Alteracoes, com acoes de nova branch, tag, cherry-pick, reverter, resetar e checkout. Em alteracoes locais da para preparar por arquivo, por trecho ou so as linhas escolhidas, descartar, corrigir o ultimo commit e escrever resumo e descricao. A barra de cima busca, puxa (merge ou rebase), envia (com forca so por lease), guarda no stash e cria branch. Merge, rebase e cherry-pick com conflito mostram uma faixa com Continuar e Abortar, e cada arquivo pode ficar com a sua versao ou a deles. Clique duplo numa branch faz checkout. Tudo que apaga ou sobrescreve trabalho pede confirmacao. Tambem na paleta: "Area de Git: historico e branches".
### Fixed
- Interface em ingles: a contagem de tokens na barra de status e a dica de uso aparecem em ingles (12.4k, 3.1M), e o rodape da tela inicial diz "commands".

## [0.68.0] - 2026-12-18

### Added
- **Atualizacao dentro do app no Linux**: o atualizador escolhe o asset da plataforma (AppImage ou binario), valida o executavel, troca no lugar e reabre o Orbit. Sem permissao de escrita, avisa para baixar manualmente.

### Changed
- README com visual novo e capturas reais do app.

### Fixed
- Icone da janela no Linux: `application_id` e `StartupWMClass` no `.desktop`, para o painel do sistema mostrar o icone do Orbit.
- **Enter do celular**: no Orbit Remote, o Enter de uma mensagem mandada pelo celular agora envia no Claude Code e nos outros agentes, em vez de so quebrar a linha. O computador espera um instante entre o texto e o Enter, mesmo quando os dois chegam juntos pela rede.
- **Terminal no celular**: a saida agora passa por um emulador de terminal na largura do desktop, entao o Claude Code e outros agentes aparecem como no PC (sem "(B" soltos, sem um quadro do spinner por linha e sem palavras grudadas). Ao abrir a sessao, o desktop manda a tela atual e o historico recente.

## [0.67.0] - 2026-12-18

### Added
- **Fluxo da execucao no modelo do Agent Control**: o painel de fluxo das abas do Claude vira uma arvore da esquerda para a direita (pedido, ferramentas, subagentes e resposta) em cartoes com a cor do tipo, com a mesma arvore numa linha do tempo, detalhe do passo, filtros (Ao vivo, Erros), agrupamento de ferramentas, zoom, ajustar a tela e tela cheia.

### Changed
- Configuracoes em cartoes: cada grupo fica num cartao com titulo em frase normal; a lista lateral ganha icones e a secao aberta fica na cor de destaque; seletores e botoes de tamanho com fundo e borda.
- Paleta (`Ctrl+K`) sem busca organizada por secao (Agentes, Abas e paineis, Arquivos e editor, Terminal, Notas e links, Configuracoes e temas, Sistema); icone proprio por comando, atalhos como teclas e linha escolhida no tom da cor de destaque. Com busca, o ranking nao muda.

## [0.66.0] - 2026-12-17

### Added
- **Novo terminal e novo agente pelo celular**: o Inicio do Orbit Remote sempre mostra a lista de projetos, e a tela do projeto ganha "Novo terminal" e "Novo agente", abertos na pasta do projeto; o celular abre a aba nova. Convidados de link continuam sem acesso.

### Changed
- Abas com icone do tipo e a pasta, com o shell apagado ao lado; titulos de prompt do bash (`usuario@maquina:~/dir`) viram so a pasta. A aba ativa ganha anel fino e linha de acento.
- O painel dividido em foco ganha borda de acento visivel.
- O aviso de agente aguardando vira um cartao no canto com "Abrir", no lugar da faixa amarela.
- Barra de status diz "1 rodando" e mostra icones em Fluxo e IA; a barra lateral marca a secao aberta.
- Acentos corrigidos em textos em portugues (Arvore, Memoria, "em execucao", mensagens de atualizacao).

## [0.65.1] - 2026-12-17

### Changed
- Rotulos de secao sem caixa alta em todas as telas.
- "Ctrl K" aparece uma vez so: na busca da barra de cima; a barra de status so mostra o atalho no modo foco, quando a busca some.

## [0.65.0] - 2026-12-17

### Added
- **Perfis de variaveis de ambiente**: Configuracoes > Agentes > "Variaveis de ambiente" cria perfis nomeados (com modelo pronto para o Microsoft Foundry no Claude Code). O perfil ativo entra em todo terminal, aba de agente, orquestrador e IA de blocos abertos depois; troca rapida por `Ctrl+K` > "Ambiente: ...". Valores marcados como segredo ficam fora do `config.toml` (Credential Manager, secret-tool ou arquivo 0600) e aparecem mascarados.
- **Voz nas abas de agente**: microfone na barra de status e `Ctrl+Shift+M`. No Claude Code, segurar dita (liga o `/voice` na primeira vez); no Codex, um clique liga ou desliga a chamada de voz; no Antigravity usa F6/F5. Gemini fica sem voz.
- **Fluxo ao vivo nas abas do Claude**: painel ao lado do terminal (`Ctrl+Shift+L`) com estado, ferramentas, erros, arquivos alterados e cada passo com duracao, lido do transcript local.
- **Terminais por projeto no celular**: o Inicio do Orbit Remote agrupa os terminais por projeto, com seletor "Por projeto / Todos".

### Changed
- Escala de texto unica (10 a 28 px em passos inteiros) em todas as telas, com teste que impede tamanhos fora dela.
- A tela inicial mostra "Orbit" no lugar da saudacao com o nome da conta do sistema.

## [0.64.0] - 2026-12-16

### Added
- **Sugerir correcao de comando**: com a opcao ligada em Configuracoes > Terminal > Comando nao encontrado, depois de "command not found" (codigo 127) o Orbit escreve no proximo prompt o programa mais parecido (`gti status` vira `git status`), sem rodar. Enter roda, `Ctrl+U` apaga. Vem desligada; abas de agente ficam de fora.
- **Modo Vim no compositor de prompt**: com "Modo Vim no compositor" ligado em Configuracoes > Terminal, Esc no compositor (`Ctrl+Shift+I`) vai para o modo normal, com `h j k l`, `w b e`, `0 ^ $`, `gg G`, `x X`, `dd dw db d$ d0`, `cw cc c$ C D`, `i a I A o O` e `p` (cola da area de transferencia). A linha de dica mostra NORMAL ou INSERIR. Desfazer (`u`) e copiar (`y`) ficaram de fora. Vem desligado.

## [0.63.0] - 2026-12-16

### Added
- **Blocos em SSH, docker e subshells**: `Ctrl+K` > "Ligar blocos neste shell" digita uma linha que instala os marcadores OSC 133 no bash ou zsh em execucao (sessao SSH, `docker exec`, `kubectl exec`, subshell), sem gravar arquivo do outro lado. fish e PowerShell remotos recebem um aviso.
- **Compartilhar aba por link (so leitura)**: com o Orbit Remote conectado, "Compartilhar esta aba por link (so leitura)" na paleta copia um link de uso unico, com a mesma criptografia ponta a ponta. O convidado ve so aquela aba, sem digitar nem ver outras abas ou agentes, e perde o acesso em 8 horas, quando a aba fecha ou com "Parar de compartilhar esta aba".

## [0.62.0] - 2026-12-16

### Added
- **Enderecos orbit:// para lancadores**: com Configuracoes > Terminal > Janela > "Abrir enderecos orbit://" ligado (desligado por padrao), Raycast, Alfred, PowerToys Run e Flow Launcher abrem o Orbit com `orbit://open?path=PASTA`, `orbit://new-tab?cwd=PASTA&text=COMANDO` (o comando so fica digitado, sem rodar) e `orbit://palette`. Uma segunda execucao do `orbit` entrega o endereco a janela aberta por um socket local protegido por token.
- **Ligaduras de fonte no terminal**: Configuracoes > Aparencia > Fontes > Ligaduras (desligado por padrao) desenha `=>`, `<=` e `===` como um so desenho, sem sair da grade de colunas. `!=`, `->` e `|>` ainda ficam separados por limite do Iced 0.13.

## [0.61.0] - 2026-12-16

### Added
- **Opacidade da janela**: Configuracoes > Aparencia > Transparencia > "Opacidade da janela" (50% a 100%, `window_opacity` no `config.toml`, opaca por padrao) deixa a area de trabalho aparecer atras do Orbit. Passar de opaca para transparente pede reinicio; no Linux precisa de compositor. Ainda indisponivel no Windows.
- **Blocos favoritos**: a estrela na barra de acoes do bloco marca o bloco como favorito; na paleta, "Proximo bloco favorito" e "Bloco favorito anterior" pulam entre eles. A marca fica salva com o historico de blocos.

## [0.60.0] - 2026-12-16

### Added
- **Chips de contexto no prompt**: com Configuracoes > Terminal > "Contexto do prompt" ligado (desligado por padrao), a pasta do shell e a branch do Git aparecem a direita da linha do prompt e somem quando o comando digitado chega perto.
- **Tema a partir de uma imagem**: em Configuracoes > Aparencia > Imagem de fundo > Mais ajustes, "Criar tema com estas cores" (ou o comando da paleta "Criar tema a partir de uma imagem...") gera um tema claro ou escuro com a cor dominante e a mais viva da imagem, com texto em contraste AA, salva em `themes/` e ja aplica.

## [0.59.0] - 2026-12-16

### Added
- **Layouts nomeados**: a paleta ganha "Salvar abas como layout", que grava as abas do workspace com paineis divididos e pastas em `layouts.toml`; `Layout: <nome>` reabre tudo, rodando os `commands` de cada painel ou abrindo um `agent` (`claude`, `codex`, `gemini`, `agy`).
- **Ocultar segredos na tela**: com Configuracoes > Terminal > Segredos ligado (desligado por padrao) ou pela paleta ("Ocultar ou mostrar segredos na tela"), tokens, senhas e credenciais em URL aparecem como pontos no terminal, no comando e na saida, usando os mesmos padroes do mascaramento do Markdown. Copiar uma selecao ainda copia o valor real; um segredo quebrado em duas linhas nao e reconhecido.

## [0.58.0] - 2026-12-16

### Added
- **Sugestao do proximo comando**: com Configuracoes > Terminal > "Sugestoes no prompt" ligado (desligado por padrao), texto cinza depois do cursor completa o ultimo comando do historico do workspace que comeca com o que foi digitado, ou, com o prompt vazio, sugere o comando que costuma vir depois do ultimo; a seta para a direita aceita. No fish so aparece a sugestao do prompt vazio.
- **Cadernos nas Notas**: no modo leitura, blocos cercados de shell (`bash`, `sh`, `zsh`, `fish`, `console`, `powershell`, `cmd` e afins) viram celulas com **Rodar** e **Inserir no prompt**; variaveis `{{assim}}` abrem o formulario dos snippets e, em blocos `console`, so as linhas com `$ `/`> ` sao usadas.

## [0.57.0] - 2026-12-16

### Added
- **Pedir comando a IA com #**: com Configuracoes > Terminal > "IA no prompt" ligado (desligado por padrao), escrever `# o que quero fazer` no prompt e apertar Enter apaga a linha e envia o pedido ao CLI de IA local; o comando gerado volta ao prompt para conferir antes de rodar. `#!` e `#` sozinho seguem para o shell.
- **Abrir no VS Code ou no Cursor**: a paleta abre a pasta atual no VS Code ou no Cursor, o submenu de arquivo (`Tab` em `Ctrl+K`) abre o arquivo na linha e o rodape do painel Arquivos abre o item selecionado no primeiro editor instalado (comando `code`/`cursor` ou endereco `vscode://`/`cursor://`).

## [0.56.0] - 2026-12-16

### Added
- **Filtrar a saida de um bloco**: o funil na barra do bloco (ou `Ctrl+K` > "Filtrar saida do bloco") abre a saida com filtro ao vivo (texto sem diferenciar maiusculas por padrao, com Regex, Aa e Inverter) e numeros de linha; `Enter` copia as linhas que batem e "Abrir no editor" leva o resultado para um buffer nao salvo.
- **Blocos no fish**: o fish ganha a mesma integracao de Bash, Zsh e PowerShell (pasta, duracao e codigo de saida por bloco). O script carrega depois do `config.fish`, entao prompts como starship e tide continuam iguais; as marcas OSC 133 proprias do fish 4 nao geram bloco duplicado.

## [0.55.0] - 2026-12-16

### Added
- **Reabrir aba fechada**: `Ctrl+Shift+T` (ou a paleta, "Reabrir aba fechada") traz de volta a ultima aba ou painel fechado do workspace, ate 20 na memoria. O shell volta na mesma pasta com a tela e os blocos anteriores, a aba de agente retoma a mesma conversa e o painel volta como divisao da aba de origem.
- **Sino do terminal**: Configuracoes > Notificacoes > "Sino do terminal" com Ignorar (padrao), Marcar a aba e Marcar e notificar (`terminal_bell` no `config.toml`). A marca some quando a aba e vista; o aviso do sistema sai uma vez por aba ate ela ser vista.

## [0.54.0] - 2026-12-15

### Added
- **Navegador integrado no Linux**: janela WebKitGTK com o mesmo roteamento e politica de pop-up do Windows (login Microsoft). O navegador passa a vir ligado por padrao (WebView2 no Windows, WebKitGTK no Linux); os pacotes `.deb`/`.rpm` dependem de WebKitGTK 4.1 e GTK 3.

### Fixed
- **Status do agente**: eco de tecla, scroll, foco e redimensionamento nao marcam mais o agente como Rodando.
- **Orbit Remote (web)**: o Enter do terminal e enviado separado (`\r`), entao comandos digitados no celular sao submetidos em TUIs como o Claude Code.

## [0.53.0] - 2026-12-15

### Added
- **Modo essencial**: instalacoes novas comecam com Notas, Docker e Azure DevOps escondidos (fora da barra de atividades e da paleta). Configuracoes > Aparencia > Paineis tem um interruptor para cada um (`[panels]` no `config.toml`); o primeiro uso avisa onde ligar. Configs antigas, sem `[panels]`, continuam mostrando todos.

### Changed
- **Paineis**: Azure DevOps usa o mesmo cabecalho de Git, Docker e Processos; os cabecalhos laterais do Orquestrador e do inspetor seguem Notas e Navegador; estados vazios com icone e titulo de mesmo tamanho.

## [0.52.0] - 2026-12-15

### Added
- **Agentes**: no grafo da execucao do Claude, o detalhe de um subagente ganha "Ver os N passos", que abre no mesmo grafo os passos de dentro dele (pedido, lotes de ferramentas, resposta), lidos de `<sessao>/subagents/agent-<id>.jsonl`; "Sessao" volta ao grafo da conversa.

### Changed
- **Idioma**: mensagens de erro do nucleo (Git, Azure DevOps, `config.toml`, regras de link, snippets, agentes, notas, temas, servidores de linguagem e Orquestrador) seguem o idioma da interface.

## [0.51.0] - 2026-12-15

### Added
- **Primeiro uso**: sem `config.toml` e sem `state.json`, o Orbit abre um cartao de boas-vindas com o shell e os agentes detectados, idioma, tema e os Padroes do Claude. Pular ou Comecar grava o `config.toml`; a paleta reabre o guia.
- **Sessoes**: fechar terminais e agentes pela barra lateral. Passar o mouse mostra o botao de fechar, o botao do meio fecha e o botao direito abre um menu com "Fechar"; com comando ou agente rodando aparece a confirmacao.

## [0.50.0] - 2026-12-15

### Added
- **Notas**: botao "Obsidian" no cabecalho da nota abre a mesma nota no Obsidian, no vault onde ela esta (`obsidian://open`, com espacos e acentos codificados).

### Fixed
- **Terminal (Windows)**: o titulo da aba nao pisca mais ao abrir o shell; titulos OSC so aparecem depois de estaveis por 400 ms e o caminho do `.exe` do ConPTY e ignorado.

## [0.49.0] - 2026-12-15

### Added
- **Agentes**: grafo da execucao da aba do Claude. Clicar no contador de tokens da barra de status (ou "Ver execucao do agente em grafo" na paleta) abre um painel com o pedido, os lotes de ferramentas em paralelo, os subagentes e a resposta, com estado por cor, duracao, linha do tempo e detalhe de entrada e resultado; atualiza a cada segundo a partir do transcript local do Claude Code.
- **Agentes**: cartao "Padroes do Claude" em Configuracoes > Agentes (`[claude_defaults]` no `config.toml`): pular permissoes, modelo padrao e modelo do advisor para abas novas e restauradas do Claude; o modelo escolhido na aba vence o padrao.

## [0.48.1] - 2026-12-15

### Fixed
- **Terminal**: a roda do mouse vira evento de mouse em TUIs que pedem mouse (ex.: CLIs de agentes), rolando a conversa em vez do historico do terminal.
- **Acesso remoto**: o cliente do relay conecta em `wss://` (rustls com raizes webpki, sem OpenSSL); antes relays `https://` ficavam em erro com "TLS support not compiled in".

## [0.48.0] - 2026-12-15

### Added
- **Agentes**: deteccao do `claude`, `codex`, `gemini` e `agy` tambem nas pastas de instalacao usuais (`~/.local/bin`, `~/.claude/local`, prefixo global do npm, nvm com a versao mais nova primeiro, Bun, Volta, pnpm, `%APPDATA%\npm`), para achar o agente quando o Orbit e aberto pelo menu do sistema no Linux; a pasta do agente entra no `PATH` da sessao para o CLI achar o `node` instalado junto.

### Fixed
- **Agentes**: o aviso de espera por resposta e enviado uma unica vez, sem repetir ao abrir uma sessao nova.

## [0.47.0] - 2026-12-15

### Added
- **Navegador integrado (Windows)**: pop-ups de paginas web (`window.open`, `target=_blank`) abrem na janela de pop-up do WebView2 na mesma sessao, o que permite concluir logins Microsoft de empresa; o WebView2 sobe com SSO da conta principal do Windows. Esquemas que nao sao web (`mailto:`, `ms-teams://`) continuam recusados.
- **Orbit Remoto (web mobile)**: leitura do QR de pareamento com jsQR, funcionando no Safari do iPhone, e opcao de tirar foto do QR.

## [0.46.0] - 2026-12-14

### Added
- **Idioma (i18n)**: traducao para ingles das mensagens de links (abertura e erros), navegador embutido (estados e aviso de WebView2 ausente), acesso remoto (estados da conexao e erros de leitura/gravacao), notificacoes do sistema, aviso ao fechar com trabalho ativo (`CloseGuard`), blocos do terminal (acoes, pedidos de senha/confirmacao, "Mostrar mais N linhas" e "em execucao") e tempos relativos do Git Blame no editor.
- **Idioma (i18n)**: conclusao da traducao da interface para ingles com janelas avulsas e painel flutuante, aviso ao colar varias linhas (`PasteGuard`), janela de snippets, estados e erros da atualizacao automatica, pedido "corrigir com agente", legenda de bloco exportado em Markdown, saudacao e tempos relativos da tela inicial e estado de contexto da paleta (`Ctrl+K`).

## [0.45.0] - 2026-12-14

### Added
- **Idioma (i18n)**: traducao para ingles dos avisos da janela principal (copia, terminal, atualizacoes, temas salvos/exportados, Git Blame e remote `origin`), do modal de links do projeto (sugestoes do remote e campos do Azure DevOps), do painel do navegador integrado (WebView2), do modelo de nova nota e dos titulos de dialogos de abrir/salvar arquivo.
- **Idioma (i18n)**: traducao completa do painel Git para ingles (grupos e escopos do diff, textos de lista vazia, avisos de operacoes de commit/branch/worktree/descarte, abas de branches e worktrees, caixa de commit, alerta de possiveis segredos, acoes de revisao, textos do diff, filtro de caminhos e recolhimento de testes/gerados).

## [0.44.0] - 2026-12-14

### Added
- **Idioma (i18n)**: traducao para ingles das telas de agentes (visoes de agente, caixa de entrada de pedidos e acoes, seletor de modelo e esforco e aviso de agente ausente no PATH), do orquestrador (estados das subtarefas, niveis, status do plano, pontos e papeis do modo Advisor, rotulos de esforco e telas do plano) e da IA do terminal (textos da interface e prompts enviados ao agente para responder no idioma escolhido).
- **Idioma (i18n)**: traducao para ingles do editor (erros ao abrir e salvar, barra de busca e substituicao, contagem de substituicoes e seletor de arquivo), abrir arquivo rapido (`Ctrl+P`), busca global (`Ctrl+Shift+F`), historico de comandos (`Ctrl+R`, incluindo tempos relativos), previas (arquivos JSON/CSV/SVG, visualizador de imagem, PDF e previa de links), comandos locais com `!` (rotulos de estado e bloco de contexto) e avisos na janela principal (linhas compactadas, copia como Markdown e arquivo nao encontrado).

## [0.43.0] - 2026-12-13

### Added
- **Idioma (i18n)**: traducao para ingles dos paineis de explorador de arquivos, processos (rotulos de encerramento e confirmacao de kill), Docker (estados, acoes iniciar/parar/reiniciar, avisos, contagem de containers e logs), Azure DevOps (telas de credencial, grupos de estado e intervalo da sprint com meses em ingles) e notas (avisos, erros, renomeacao de tags e telas do painel), alem de cobertura de testes para chamadas qualificadas `crate::i18n::tr`.
- **Git**: recolhimento de arquivos de teste (`*_test.*`, `*.test.*`, `*.spec.*`, `tests/`) e gerados (lockfiles e `*.snap`) sob uma linha expansivel "Testes e gerados (N)" no painel Git, mantendo o codigo no topo de cada grupo, com preferencia persistida em `config.toml` (`git_collapse_generated`, ligada por padrao) e filtro por caminho que tambem encontra arquivos recolhidos.

## [0.42.0] - 2026-12-13

### Added
- **Idioma (i18n)**: traducao para ingles da janela principal (barra de atividades, barra lateral, barra de status, barra superior, cabecalho do painel, busca no scrollback, dialogos de link suspeito e alteracoes nao salvas, estado vazio, abas de ferramenta e textos de tema) e da paleta de comandos (`Ctrl+K`, incluindo grupos, acoes de arquivo, abrir agente/arquivo/tema e dicas de teclado); a paleta remonta a lista ao trocar o idioma e mantem os titulos em portugues nas palavras-chave para busca bilingue.
- **Editor / Notas**: colar uma URL `http://`/`https://` com `Ctrl+V` sobre uma selecao de uma linha em arquivos `.md`/`.markdown` ou no editor de notas cria `[texto](url)` com escape de colchetes e parenteses, desfazivel em um unico `Ctrl+Z` (`Ctrl+Shift+V` cola o texto puro; arquivos nao-Markdown e selecoes que ja sao URL nao mudam).

## [0.41.0] - 2026-12-13

### Added
- **Git**: seletor de escopo no topo do diff do painel Git para alternar entre Alteracoes, Preparadas (`git diff --cached`), Nao commitadas (`git diff HEAD` + nao rastreados) e Contra `<branch>` (`git diff <base>...HEAD`, resolvendo bases via `origin/HEAD`, `main`, `master` e `develop`, com seletor quando ha mais de uma); escopos de leitura ocultam Aprovar e Descartar.
- **Notas (Obsidian)**: renomear tag em todas as notas do vault (via filtro de tags ou paleta `Ctrl+K`), atualizando `#tag` e `tags:` no frontmatter incluindo hierarquias `#tag/x` sem tocar blocos de codigo, com contagem previa, gravacao atomica e reindexacao.
- **Notas (Obsidian)**: template padrao para novas notas em Configuracoes > Notas (qualquer `.md` do vault com substituicao de `{{date}}`, `{{time}}` e `{{title}}`).
- **Idioma (i18n)**: suporte inicial a idioma da interface (`language = "system" | "pt" | "en"` em `config.toml`), deteccao automatica do locale do sistema, seletor ao vivo em Configuracoes > Aparencia e traducao completa da tela de Configuracoes para ingles.
- **Temas / Acessibilidade**: contraste WCAG AA (>= 4.5:1) em todos os temas embutidos (migrando temas semeados nao editados), comparacao temporaria de temas segurando `Alt` ou o botao Comparar nas Configuracoes (sem salvar nem sobrescrever rascunho) e navegacao por `Tab`/`Shift+Tab` entre campos nas Configuracoes, snippets e Project Links.
- **Abas e Splits**: alternador de abas recentes com `Ctrl+Tab` (toque rapido volta a aba anterior; segurar 150 ms abre lista em ordem de uso com estado do agente), redimensionamento de splits pelo teclado (`Ctrl+Shift+setas` em passos de 5%, `Home`/`End` para minimo/maximo) e renomeacao inline da aba com `F2` (persistida em `state.json`).
- **Agentes**: comando `!cmd` no compositor de sessao de agente executa localmente no shell do workspace sem ir ao modelo, exibindo a saida em cartao acima do compositor e incluindo-a como contexto na proxima mensagem (`\!` envia `!` literal).
- **Terminal / Notificacoes**: deteccao de pedidos de senha ou confirmacao (`sudo`, `ssh`, passphrase, `(yes/no)`, `[Y/n]`, `Username for`, `gh auth login`), marcando o bloco como aguardando entrada, acendendo o indicador de atencao na aba, adicionando a sessao a inbox e disparando notificacao nativa quando fora de foco.
- **Paleta (`Ctrl+K`)**: busca aproximada de arquivos do workspace (`@` filtra apenas arquivos) e submenu filtravel de acoes com `Tab` (abrir no editor, copiar caminho relativo/absoluto, revelar no explorador, inserir `@caminho` no compositor do agente e abrir o diff no painel Git quando alterado).
- **Editor**: previa de SVG como vetor no editor nativo (alternando entre XML e desenho lido do buffer vivo, com zoom em passos, Ajustar, 100%, fundo claro/escuro com `currentColor` adaptado, limite de 2 MB e aviso para XML invalido).

## [0.40.0] - 2026-12-13

### Added
- **Editor**: localizar e substituir na barra de busca (`Ctrl+F`) com linha recolhivel de substituicao, acoes "Substituir" (ocorrencia atual, avancando para a proxima) e "Substituir tudo" com contagem, respeito a maiusculas/minusculas e desfazer em um unico passo com `Ctrl+Z` (enquanto nada for editado depois).
- **Editor / Git**: Git Blame sob demanda via paleta (`Ctrl+K` > "Alternar Git Blame", desligado por padrao), executando `git blame --line-porcelain` em thread propria com cache por caminho + mtime e descarte de geracoes antigas; exibe autor, data relativa, hash curto e resumo do commit da linha do cursor no cabecalho do editor (clique copia o hash completo), mostra "Nao commitado" para linhas ainda sem commit e nao polui arquivos fora de repositorio Git.

## [0.39.0] - 2026-12-13

### Added
- **Terminal**: selecao rapida por teclado (`Ctrl+Shift+Space`, remapeavel em Configuracoes > Atalhos), sobrepondo rotulos curtos de 1 a 2 letras sobre hashes git, caminhos `path:linha`, URLs, IPs, GUIDs e work items (`#1234` / `AB#1234`) visiveis na tela; digitar o rotulo copia o alvo para a area de transferencia, `Shift+rotulo` cola direto no prompt e `Esc` cancela.
- **Git**: alerta de segredos nas linhas preparadas (`git diff --cached`) antes do commit no painel Git (`orbit-core::secrets` compartilhado com o mascaramento de blocos), cobrindo PATs do Azure DevOps (52/84 chars), tokens `gh*_`/`sk-`/`AIza`, `Bearer`, `password=` e credenciais em URL; commits limpos seguem diretos, enquanto suspeitas exibem um aviso inline com `arquivo:linha` e trecho ja mascarado (clicavel para abrir o diff preparado) e as acoes "Revisar" e "Commitar mesmo assim".

## [0.38.0] - 2026-12-13

### Added
- **Terminal**: arrastar e soltar arquivos do sistema operacional sobre a janela ou do explorador de arquivos do Orbit sobre qualquer painel de terminal (incluindo janelas destacadas e painel flutuante) digita os caminhos entre aspas no prompt, separados por espaco e sem enviar Enter, respeitando bracketed paste e as regras de escape do shell da aba (PowerShell com aspas simples/tipograficas dobradas, cmd com aspas duplas, bash/zsh/sh/fish com aspas simples ou ANSI-C `$'...'` para caracteres de controle, e conversao automatica `C:\...` -> `/mnt/c/...` e `\\wsl$\<distro>\...` no WSL).
- **Windows / Shell**: descoberta automatica de PowerShell 7 instalado via Microsoft Store/MSIX (`%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe` e pacotes `Microsoft.PowerShell*`), `%ProgramFiles%\PowerShell\*` e chaves `App Paths` do registro alem do `PATH`, validando o binario, deduplicando por caminho canonico e preferindo PowerShell 7 ao Windows PowerShell 5.1 como shell padrao e no preset `pwsh.exe` das Configuracoes.

## [0.37.0] - 2026-12-13

### Added
- **Terminal**: cabecalho fixo do bloco ao rolar (Sticky Command Header), mantendo no topo do terminal uma faixa fina com o comando truncado, duracao/codigo de saida e acoes do bloco no hover enquanto uma saida longa e rolada; clicar na faixa rola de volta ao inicio do bloco, e a faixa desaparece quando o cabecalho real volta a tela ou em alt-screen; configuravel em Configuracoes > Terminal > Rolagem ("Cabecalho fixo do bloco ao rolar", ligado por padrao).
- **Terminal / Notificacoes**: suporte a notificacoes nativas disparadas por programas no terminal via `OSC 9` (`ESC]9;msg`) e `OSC 777;notify` (`ESC]777;notify;titulo;corpo`), entregues apenas quando a aba nao esta em foco/vista com o nome da aba, com sanitizacao de caracteres de controle, limite de payload de 512 bytes, deduplicacao de 5 s para o mesmo texto e intervalo minimo de 1 s por sessao.

## [0.36.0] - 2026-12-13

### Added
- **Terminal**: suporte ao protocolo de teclado Kitty (`CSI u`), codificando teclas modificadas (`Shift+Enter`, `Ctrl+Enter`, `Ctrl+I` distinto de `Tab`, `Ctrl+Backspace`, etc.) quando o programa solicita `DISAMBIGUATE_ESC_CODES` ou `REPORT_ALL_KEYS_AS_ESC` sem interferir em AltGr/ABNT2 ou teclas mortas; configuravel em Configuracoes > Terminal > Teclado ("Protocolo de teclado Kitty", ligado por padrao).
- **Terminal**: suporte a hyperlinks explicitos via OSC 8 (`ESC ]8;;URI`), com sublinhado discreto, dica mostrando a URI real no hover, abertura por `Ctrl+clique` e previa rapida (Peek) por `Shift+clique`; links com texto enganoso (`SuspiciousLink::MisleadingText`), host suspeito ou esquema nao-http pedem confirmacao, e links `file://` abrem no editor nativo apenas para arquivos existentes dentro do workspace ativo.

## [0.35.0] - 2026-12-13

### Added
- **Terminal**: protecao ao colar comandos multilinha ou com escapes (`PasteGuard`), com previa truncada, contagem de linhas e opcoes Colar (`Enter`), Colar em uma linha e Cancelar (`Esc`); configuravel em Configuracoes > Terminal ("Confirmar ao colar varias linhas": Sem bracketed paste, Sempre ou Nunca), alem de sanitizacao de escapes/controles em `encode_paste`.
- **Terminal**: confirmacao ao fechar aba, painel (`Ctrl+W`, botao ou clique do meio) ou a janela quando houver agente vivo ou comando em execucao (`CloseGuard`), listando os titulos afetados com Fechar mesmo assim (`Enter`) ou Cancelar (`Esc`); configuravel em Configuracoes > Terminal > Janela ("Confirmar ao fechar": Agente ou comando ativo, Varias abas ou Nunca).

## [0.34.0] - 2026-12-13

### Added
- **Notas (Obsidian)**: visualizacao do vault em estrutura de pastas expansivel (no estilo do explorador), vinculo e filtro rapido de multiplos vaults direto na sidebar, e mapeamento opcional de vaults por projeto/workspace para alimentar Orquestrador, agentes CLI (`ORBIT_PROJECT_VAULTS`, `--add-dir` e `--append-system-prompt` no Claude), Block AI e "Corrigir com agente".
- **Terminal**: clicar no prompt ativo (via OSC 133) move o cursor do shell para o ponto clicado, com guardas para tela alternativa, scrollback, comando em execucao e modo mouse.
- **Projeto**: politica de privacidade dedicada publicada em `PRIVACY.md` (cobertura exigida pelo Winget e SignPath).

## [0.33.0] - 2026-12-13

### Added
- **Azure DevOps**: painel "Azure DevOps: itens do sprint" na paleta (`Ctrl+K`) com os work items da iteracao atual agrupados por estado, filtro por titulo/#id/pessoa/estado e abertura no navegador; PAT salvo no Gerenciador de Credenciais do Windows (ou lido de `AZURE_DEVOPS_EXT_PAT` fora do Windows).
- **Editor**: previa de PDF somente leitura em abas do editor, com renderizacao de paginas sob demanda em thread separada (Rust puro via `hayro`) e controles de zoom.
- **Linux**: geracao de pacote `.AppImage` na release, alem dos pacotes `.deb` e `.rpm`.
- **Projeto**: politica de assinatura digital (SignPath Foundation) e politica de privacidade adicionadas ao README.

## [0.32.0] - 2026-12-13

### Added
- **Orquestrador**: modo Advisor (executor barato e conselheiro em 3 pontos), no do conselheiro no grafo e consumo por papel.
- **Paleta**: snippets com variaveis executados pela paleta; painel flutuante sobre o layout.
- **Configuracoes**: editor visual de atalhos; barra de abas vertical opcional.
- **Remoto**: renomear dispositivos pareados e computadores salvos.
- **Navegador** dentro do Orbit.

## [0.31.1] - 2026-12-12

### Added
- **Linux**: pacotes `.deb` e `.rpm` na release, com atalho no menu e icone.

### Fixed
- **Linux**: o binario era compilado numa base nova e exigia glibc 2.43; agora roda em glibc 2.35 ou superior (Fedora, Debian e Ubuntu atuais).

## [0.31.0] - 2026-12-12

### Added
- **Agentes**: modelo e esforco por aba, seletor de modelo com busca, agentes lado a lado em grade, icone do agente ativo, inbox de atencao, agentes CLI personalizados, consumo de tokens do Claude Code e do Codex.
- **Orquestrador**: parar e reexecutar uma etapa do grafo.
- **Terminal**: imagens pelo protocolo Kitty graphics, cursor configuravel, foco segue o mouse (opcional), restaurar abas ao reabrir, scrollback compactado, mover aba para outra janela, previa rapida de link (Shift+clique).
- **Editor**: previa de Markdown, JSON e CSV; visualizador de imagens.
- **Busca**: sem acentos e por relevancia, busca nas Configuracoes, Ctrl+R entre abas fechadas.
- **Conexoes**: SSH salvas na paleta e em Configuracoes, painel Docker, numero de seguranca no Orbit Remoto, reconexao automatica no celular.
- **Projeto**: arquivo LICENSE (MIT); estudos de assinatura digital e de contraste AA.

## [0.30.0] - 2026-12-12

### Added
- **Busca global (Duet)**: Ctrl+Shift+F busca em arquivos (nome e conteudo, respeitando .gitignore), notas dos vaults e blocos de comandos, com resultados agrupados.
- **Historico de comandos pesquisavel**: Ctrl+R.

## [0.29.0] - 2026-12-12

### Added
- **Painel Git (Duet)**: status e diff, preparar e tirar do indice, commit com Ctrl+Enter, aba Branches (trocar, criar, worktrees) e abrir terminal na worktree.
- **Revisor de diff**: aprovar ou descartar por arquivo, com segundo clique para descartar.
- **Agente em worktree isolada**: opcao "Isolar em worktree" (tecla W) no iniciador de agentes.
- **Retomar sessao do agente**: abas do Claude Code reabrem com `--resume` quando o transcript existe.
- **Modo foco e zoom do painel focado (Muse)**.
- **Confirmacao antes de abrir link suspeito ou nao-http**.
- **Manter o Windows acordado**: enquanto um agente trabalha ou um comando roda ha 10 s ou mais, o Orbit evita a suspensao ociosa (a tela pode apagar). Opcao em Configuracoes > Terminal > Energia: na tomada (padrao), sempre ou nunca; icone discreto na barra de status quando ativo. Sem efeito fora do Windows.

### Changed
- A transmissao de entrada nao envia mais aos paineis de agente.

## [0.28.0] - 2026-12-12

### Added
- **Notificacao nativa (fatia 44)**: o Orbit avisa pelo sistema quando um comando longo termina e quando um agente fica aguardando ou encerra.
- **Transmitir entrada para os paineis da aba (Muse)**: o que voce digita pode ser enviado a todos os paineis da aba de uma vez.

### Fixed
- **Token em URL sem dois-pontos**: ao copiar bloco como Markdown, `https://TOKEN@host` tambem tem o token mascarado.

## [0.27.1] - 2026-12-12

### Fixed
- **PAT do Azure DevOps mascarado em URL (fatia 43)**: ao copiar um bloco como Markdown, o token continua sendo mascarado quando aparece dentro de uma URL (`https://user:PAT@dev.azure.com/...` ou `https://dev.azure.com/org/PAT`), porque `@` e `/` passaram a valer como fronteira do token. Credenciais em URL agora cobrem tambem `http`/`https`, sem alterar enderecos com `host:porta`.
- **PAT de 84 caracteres (fatia 42)**: o mascaramento de segredos reconhece o formato novo de PAT do Azure DevOps (52 ou 84 caracteres) e exige maiuscula, minuscula e digito para reduzir falso positivo.

## [0.27.0] - 2026-12-12

### Added
- **Copiar bloco como Markdown (fatia 40)**: o menu do bloco e as acoes da paleta (com e sem mascarar) copiam comando e saida como um bloco `console` valido, com cwd, duracao e codigo de saida na legenda, prontos para colar no Azure DevOps ou no Teams. Antes de copiar, segredos comuns sao mascarados: PAT do Azure DevOps, tokens `ghp_`/`sk-`/`AIza`, `Bearer`, `password=` e credenciais em URL. `Ctrl+Shift+C` copia o bloco focado quando nao ha selecao.
- **Atalho `Ctrl+Shift+P` para o painel de processos (fatia 41)**: o painel Processos abre direto pelo teclado, e o atalho aparece na paleta Ctrl+K ao lado do comando.

## [0.26.0] - 2026-12-12

### Added
- **Baixar e instalar a nova versao (fatia 38)**: quando ha uma release mais nova, o aviso na barra de status ganha um botao de acento que baixa o asset `orbit-windows-x86_64.exe` com progresso, valida tamanho e cabecalho PE e troca o executavel por um script `.cmd` desanexado, com aviso discreto de progresso e de falha. A instalacao nao interrompe o app em execucao antes da hora e restaura o executavel antigo se algo der errado.

### Fixed
- **Script de atualizacao espera o exe destravar (fatia 39)**: o `.cmd` de troca deixa de procurar o PID no `tasklist` e passa a esperar o executavel liberar a trava de escrita antes de renomear para `.old`, sem risco de casar digitos de outros processos. Mantem o limite de 60 tentativas de 1 s; se o exe nao liberar, relanca a versao atual sem atualizar.

## [0.25.0] - 2026-12-12

### Added
- **Aviso de nova versao e verificacao de atualizacoes (fatia 37)**: ao abrir, o app consulta a API de GitHub Releases em thread propria (timeout curto, sem travar a UI) e, quando ha versao mais nova, mostra um aviso discreto em texto na cor de acento na barra de status; clicar abre a pagina da release no navegador. O comando "Verificar atualizacoes", na paleta Ctrl+K, roda a mesma checagem sob demanda e devolve o resultado por alguns segundos. Sem download ou instalacao automatica nesta versao; pode ser desligado com `ORBIT_NO_UPDATE_CHECK`.
- **Progresso de comando via OSC 9;4 (fatia 36)**: o terminal interpreta a sequencia de progresso emissoras por winget, cargo, Claude Code e scripts (estados normal, erro, indeterminado e pausado, com percentual opcional) e desenha uma linha fina de 2px sob a aba e no rodape do bloco em execucao, sem alterar o layout.

## [0.24.0] - 2026-12-12

### Added
- **Recarregar config.toml e temas automaticamente (fatia 34)**: o app observa o arquivo de configuracao e os temas em disco e reaplica as mudancas sem reiniciar; um TOML invalido nao derruba o app e mantem a configuracao anterior, com aviso discreto no rodape.

### Fixed
- **Blocos desalinhados apos `clear` (fatia 35)**: quando o shell apaga o scrollback (`ESC[3J`) ou o historico encolhe, os blocos existentes perdem as ancoras de grade de forma limpa (a saida ja capturada permanece) e os blocos seguintes nascem alinhados. A tela alternativa de pagers e editores (`less`, `vim`, `htop`) nao e mais confundida com um `clear`.

## [0.23.0] - 2026-12-11

### Added
- **Painel de processos na paleta Ctrl+K (fatia 32)**: comando "Processos" mostra a arvore de processos de cada PTY (PID, nome, CPU, memoria RSS, tempo e aba de origem) com busca e ordenacao por CPU/memoria; coleta em thread propria somente com o painel aberto; "Encerrar" envia Ctrl+C e, apos 3 s, oferece Kill com confirmacao.
- **Salvar saida do terminal em arquivo (fatia 33)**: comando "Salvar saida em arquivo..." na paleta Ctrl+K grava scrollback + tela em texto puro via dialogo nativo, com escrita fora da thread de UI e aviso discreto em caso de erro.

## [0.22.0] - 2026-12-11

### Added
- **Autocomplete de arquivos com @ no compositor (fatia 30)**: digitar `@` no compositor de prompt abre uma lista com até 6 caminhos do workspace; Up/Down navegam (com wrap), Enter/Tab inserem `@caminho ` e Esc fecha só a lista. Coleta síncrona com limites de 5000 entradas e 200 arquivos.
- **Colar imagem e rascunho persistente no compositor (fatia 31)**: Ctrl+V/Shift+Insert com uma imagem na área de transferência grava um PNG único em `temp_dir` e insere o caminho absoluto entre aspas; o rascunho passa a ser salvo em `<config>/drafts/<id>.txt` (gravação atômica) e removido ao enviar ou esvaziar.

### Fixed
- Faixa escura vertical na borda direita da lista de sugestões do compositor: a sombra do cartão da lista saiu e a lista voltou a alinhar com o cartão do editor.
## [0.21.0] - 2026-12-11

### Added
- **Nova aba/split herda a pasta atual (fatia 29)**: ao abrir aba ou split, o shell inicia no diretorio vivo da sessao ativa (OSC 7), com fallback pelo cwd do processo no Linux quando o shell ainda nao emitiu a marca. Duas opcoes novas em Configuracoes > Terminal: "Nova aba herda a pasta atual" e "Novo split herda a pasta atual", ambas ligadas por padrao.
- **Compositor de prompt multilinha (fatia 28)**: Ctrl+Shift+I abre um overlay multilinha ancorado ao painel de terminal; Ctrl+Enter envia o texto inteiro como bracketed paste seguido de Enter, numa unica submissao. Esc fecha mantendo o rascunho por sessao.

## [0.20.0] - 2026-12-11

### Added
- **Abrir saida/selecao do terminal no editor (fatia 27)**: a paleta Ctrl+K ganha "Abrir saida no editor" e "Abrir selecao no editor", que criam um buffer virtual no editor nativo com titulo "Saida — <comando>", sem arquivo em disco, linguagem inferida do conteudo e links `path:linha`/URLs clicaveis. Ctrl+S abre o dialogo nativo para salvar.
- **Diagnosticos de LSP no editor (fatia 26)**: sublinhado compacto de diagnosticos via overlay no canvas do editor, token de erro e aviso sem fundos, e contador "N problemas" no cabecalho que abre a lista e pula na linha ao clicar. `LspManager` por workspace com tick de 500 ms e fechamento de documento no shutdown.

## [0.19.0] - 2026-12-11

### Added
- **Nucleo do cliente LSP no editor (fatia 25)**: `crates/orbit-core/lsp.rs` implementa um cliente LSP leve por JSON-RPC sobre stdio, sem dependencias novas. Handshake `initialize`/`initialized`, `didOpen`/`didChange` com debounce de 300 ms e `didClose`, recebendo `publishDiagnostics` e guardando diagnosticos por URI em memoria. Cada linguagem (`rust-analyzer`, `typescript-language-server`, `pyright`/`pylsp`, `gopls`) tem um servidor proprio, iniciado sob demanda ao abrir o primeiro arquivo daquela linguagem e reaproveitado entre arquivos, com `shutdown`+`exit` no fechamento. Pedidos do servidor (`workspace/configuration` e outros) sao respondidos. Sem LSP instalado o editor segue igual.
- **Grafo do Orquestrador no Orbit Remoto mobile (fatia 24)**: a visao remota ganha o grafo orquestrador -> subtarefas -> execucoes com status ao vivo, modelo/provider, duracao e painel de inspecao do no.

## [0.18.1] - 2026-12-11

### Fixed
- **Tarefas do projeto com dois-pontos (fatia 22)**: scripts do `package.json` com `:` e escopo (`test:unit`, `db:migrate`, `@app/build`) voltam a aparecer na paleta, com regra propria de validacao para npm que continua rejeitando espaco, `;`, `$` e backtick. O comando executado segue o gerenciador do lockfile (`npm run`/`yarn`).
- **Busca por fonte na paleta (fatia 23)**: quando a busca do Ctrl+K contem o rotulo exato de uma fonte de tarefa (`npm`, `make`, `just`, `cargo`, sem diferenciar maiusculas), o grupo Tarefas passa a mostrar apenas as tarefas daquela fonte. Acoes, arquivos e agentes nao sao afetados; sem token de fonte o comportamento anterior continua.

## [0.18.0] - 2026-12-11

### Added
- **Tarefas do projeto na paleta Ctrl+K (fatia 20)**: a paleta ganha o grupo "Tarefas" com os scripts executaveis do projeto ativo descobertos em `package.json` (npm), `Cargo.toml` (cargo), `Makefile` e `justfile`. Cada tarefa mostra a fonte e o comando completo e executa no shell ativo, abrindo uma nova aba de shell quando o painel focado nao e um shell.

### Fixed
- **Tarefas do projeto na paleta, endurecimento (fatia 21)**: nomes de script do `package.json` passam pela mesma validacao de identificador usada para Makefile/justfile, descartando nomes invalidos em vez de injeta-los no comando. Tarefas com o mesmo nome em fontes diferentes (ex.: `build` no npm e no make) ficam distinguiveis na busca pelas keywords com o rotulo da fonte e o comando completo. A decisao de abrir nova aba foi extraida para `needs_new_shell_tab`, coberta por testes.


## [0.17.0] - 2026-12-11

### Added
- **Configuracoes, tema "Sistema" (fatia 19)**: a terceira miniatura de tema deixa de ser um placeholder e passa a acompanhar o tema claro/escuro do sistema operacional. O modo `system` e persistido no mesmo campo `theme` do `config.toml` e resolvido ao vivo: claro mapeia para `orbit-light`, escuro para `orbit-dark`. Deteccao no Windows pelo registro `AppsUseLightTheme` e no Linux pelo portal/gsettings, com fallback seguro para escuro em qualquer falha ou ambiente sem desktop. Enquanto o modo Sistema esta ativo, a deteccao roda periodicamente fora do ciclo de `update`. O rotulo do estado mostra "Sistema: <tema>" quando o modo esta ativo.

## [0.16.0] - 2026-12-11

### Added
- **Busca no scrollback do terminal (fatia 18)**: `Ctrl+F` abre uma barra de busca discreta sobre o grid do terminal (abaixo das abas do painel), pesquisando todo o scrollback da sessao com destaque de todas as ocorrencias (a atual em acento quase opaco, as demais em fundo neutro discreto), contador `3/17`, Enter/Shift+Enter navegando e rolando ate a linha (expandindo blocos recolhidos no modo blocos) e Esc restaurando a posicao de scroll original. Busca leve o suficiente para 5 mil linhas em menos de 100 ms. Em telas alternativas (vim, less) a busca abre com `Ctrl+Shift+F`.

### Fixed
- **Orquestrador, waterfall (fatia 17)**: linha do tempo em cascata desenhada em widget proprio, com rolagem vertical e passo fixo de 16 px.

## [0.15.0] - 2026-12-11

### Added
- **Orquestrador, modo Manual (fatia 15)**: perfil por tier de tarefa (leve/padrao/pesado) persistido em `orchestrator_manual_profile`, com override por subtarefa em uma fase de revisao antes de executar; resolucao override > perfil > padrao. O contador do cabecalho passa a usar apenas etapas concluidas.
- **Orquestrador, grafo navegavel (fatia 16)**: zoom, pan e ajustar no grafo do Orquestrador com botao "Centralizar"; linha do tempo em cascata (waterfall) com barras proporcionais e colunas de rotulo; rotulo curto do modelo no no (sem parentese nem sufixo de data); botao "Restaurar padrao" com estilo de botao.

## [0.14.0] - 2026-12-11

### Added
- **Modo AUTO, execução das subtarefas (fatia 13b, parte 2)**: o motor "Planejar e executar" despacha subtarefas headless com dependências e paralelismo de até 3, isola em git worktree quando a subtarefa altera código, consolida o resultado e mostra o grafo §4.7 na aba Orquestrador (nós 196x60, arestas Bézier, inspetor de 300px com status, provider, modelo, tier, duração, motivo e última saída, com Parar/Reexecutar).
- **Histórico de execuções persistido e reabrível (fatia 13c)**: cada execução do Orquestrador é gravada em disco (com poda das mais antigas, limite de 100) e a barra lateral "Execuções" lista o histórico, permitindo reabrir o grafo e reexecutar. Gravação em thread separada, sem bloquear a interface.

## [0.13.0] - 2026-12-11

### Added
- **Orquestrador de modelos (fatia 13)**: registro e deteccao de providers no PATH (Claude, OpenAI/Codex, Gemini, Antigravity), seletor de provider ativo na tela do Orquestrador e preferencia `orchestrator_provider` persistida em `config.toml`.
- **Modo AUTO, nucleo do planejamento (fatia 13b, parte 1)**: tiers Leve/Padrao/Pesado com mapeamento de modelo e esforco por provider, montagem de comando headless sem executar, prompt de planejamento em JSON e parser com validacao de ids, dependencias e ciclos.

## [0.12.0] - 2026-12-11

### Added
- **Controle remoto web (minimalista v2)**: novo frontend remoto com pareamento por código (visor 250x250 e fallback de câmera), início com bloco "Precisa de você" e terminal com teclas de 44px e composer de 52px; tokens dark/light e safe areas.
- **Configurações › Aparência (minimalista v2)**: segmentado de densidade Confortável/Compacta com efeito imediato em blocos, explorador e listas, e toggle "Ações dos blocos sempre visíveis"; preferências persistidas em `config.toml` com compatibilidade retroativa.

## [0.11.0] - 2026-12-11

### Added
- **Configurações › Aparência (minimalista v2)**: navegação em coluna vertical de 220px com o item atual em fundo `sel` e os demais em texto secundário, hairline separando nav e corpo, seções em linhas, miniaturas de tema 112x72 com anel no tema ativo, círculos de acento, seleção de fonte e stepper de tamanho no novo estilo.
- **Editor (minimalista v2)**: breadcrumb com chevrons, gutter em tom discreto com destaque da linha atual e indicador `Ln X, Col Y`.

## [0.10.0] - 2026-12-11

### Added
- **Explorador de arquivos (minimalista v2)**: painel de 244px sem fundo próprio e sem cabeçalho "ARQUIVOS"; árvore com linhas de altura fixa 28, indentação 16 e ações 24x24 visíveis apenas no hover. Status de git vira um ponto de 5px por arquivo, e criar/renomear acontece inline, sem card.
- **"Mostrar menos" nos blocos expandidos**: rótulo com chevron para cima abaixo da última linha de saída longa expandida, recolhendo o bloco ao clique, com o mesmo estilo do "Mostrar mais".

## [0.9.0] - 2026-12-11

### Added
- **Paleta de comandos Ctrl K (minimalista v2)**: campo de busca de 56px com indicador `Esc`, linhas de 40px, atalhos exibidos como texto, rodapé com dicas e prévia do tema no hover. Abertura em camada sobre a interface, sem pills nem contadores.

### Fixed
- **Pager no modo blocos**: programas que trocam para a tela alternativa (pager, `less`, `git log`) agora ocupam o terminal cru em vez de virar um bloco cinza gigante com `...skipping N line`. Os marcadores de bloco são ignorados durante a tela alternativa e o grid cru é rendido até o retorno aos blocos.
- `LESSCHARSET=utf-8` aplicado quando o locale não anuncia UTF-8 e `PAGER`/`GIT_PAGER=cat` quando não há `less` no PATH, sem sobrescrever o que o usuário já definiu.

## [0.8.0] - 2026-12-10

### Changed
- **Novo logo Orbit**: planeta com chevron e anel orbital, vetorizado da arte aprovada e desenhado com a cor do tema (barra de título e boas-vindas, tema escuro e claro). Exportado também como `assets/icons/orbit-logo.svg` com `currentColor`.

## [0.7.0] - 2026-12-10

### Changed
- **Layout minimalista v2 (fatias 3 e 5)**:
  - Barra de atividades e barra de status no estilo minimalista: botões 36x36 com estado ativo em `sel`, status em texto sem fundos e agente só quando houver contagem.
  - Boas-vindas em linhas: coluna de 520px com anel da marca, saudação pelo horário, "Começar" com foco no teclado (setas + Enter) e "Recentes" com caminho `~/...` e idade relativa.

### Added
- `last_opened_at` por workspace no estado persistido (ordena os recentes da boas-vindas).

## [0.6.0] - 2026-12-10

### Changed
- **Layout minimalista v2 (fatias 1 e 2)**:
  - Novos tokens de tema (grafite, um acento) e janela sem decoração com barra de título própria de 40px e abas integradas.
  - Blocos do terminal sem caixa: gutter, meta discreta (comando, pasta, duração; erro com `exit N` e traço lateral), saída longa recolhida com "Mostrar mais N linhas".
  - Barra de ações flutuante no hover/foco do bloco: Copiar comando, Copiar saída, Reexecutar, Mais; "Corrigir com agente" em blocos com erro e "Parar" em blocos em execução.

### Fixed
- `less` e outros pagers usam a tela alternativa nas sessões do shell, abrindo em tela cheia em vez de virar bloco.

## [0.5.0] - 2026-12-10

### Added
- **Orbit Remoto no navegador (Fase B)**:
  - PWA mobile instalável (manifest, ícones 192/512 e service worker com shell offline) servida pelo `orbit-relay`.
  - Paridade de criptografia E2EE no navegador com vetores determinísticos Rust/JS, pareamento por QR/URL ou dados manuais, reconexão e desktops salvos no IndexedDB.
  - Terminal mobile com Ack de sequência contígua, aprovações e início de agente.
  - **Web Push (VAPID)**: notificação genérica no celular quando uma sessão aguarda input ou termina (`GET /push/public-key`, JWT ES256, inscrições em memória, sem payload, rate limit de 1 push a cada 5s por aparelho), preferência `push_notifications` em Configurações > Remoto e documentação em [docs/REMOTE.md](docs/REMOTE.md).

## [0.4.0] - 2026-12-10

### Added
- **Orbit Remoto (Fase A)**: relay E2EE entre desktop e dispositivos, pareamento e controle remoto de sessões.
- **Terminal**: cards de comando com gap real de 12px e durações medidas via OSC 133 (sub-milissegundo exibido como `<1ms`).

### Fixed
- Rodapé do editor de temas/Configurações permanece visível e acionável em janelas baixas.

## [0.3.0] - 2026-12-10

### Added
- **Custom TOML Themes & Hot-Reload (M8)**:
  - Custom TOML theme schema (`orbit-core::theme`) with 6 built-in themes seeded automatically to Orbit's `themes/` directory, `mtime`-based hot-reload watcher, live hover preview in Settings (`Ctrl+,`), and `Tema: <nome>` Command Palette (`Ctrl+K`) entries.
  - Documentation in [docs/THEMES.md](docs/THEMES.md).
- **Workspace File Explorer (M9)**:
  - Lazy-loaded workspace file tree panel (`Ctrl+B`) with file/folder CRUD, OS trash deletion (`trash`), Git status indicators, and `dunce::canonicalize` path normalization on Windows to avoid `\\?\` verbatim path issues.
- **Native File Editor & Navigation (M10)**:
  - Mixed file and terminal tabs sharing the tab bar; Iced `text_editor` with syntax highlighting, line numbers, dirty indicators, save/close confirmation, `Ctrl+S`, `Ctrl+F`, `.gitignore`-aware fuzzy workspace search (`Ctrl+P`), native file picker (`Ctrl+O`), Command Palette path opening (`Ctrl+K`), and `Ctrl+click` terminal `path:line[:col]` links.
  - Open file tabs are persisted with workspace state in `state.json`.
- **Notes & Obsidian Vault Integration (M11)**:
  - Recursive Obsidian vault indexer (`orbit-core::notes`, ignoring `.git`, `.obsidian`, `.trash`, `node_modules`) with Markdown notes side panel (`Ctrl+Shift+N`), preview/edit views, `[[wikilink]]` resolution (including `[[note#section]]` indicators), backlinks list, quick note creation, and UTF-8 safe extension handling.
- **Smart Links & Project Links (M12)**:
  - Configurable regex rules in `links.toml` (auto-seeded with commented examples in Orbit's config directory) supporting `{0}`/`{1}`.. capture groups and `{org}`, `{project}`, `{owner}`, `{repo}` placeholders, plus live reload via Command Palette (`Ctrl+K`).
  - Built-in link detection for HTTP(S) URLs, Azure DevOps work items (`AB#1234`, with per-workspace `org`/`project`), GitHub issues/PRs (`#123` and `owner/repo#123`, auto-detecting `git remote get-url origin` over HTTPS and SSH), file paths with `:line[:col]` / `(line,col)`, and `[[note]]` wikilinks.
  - Automatic link underlining in the terminal viewport and `Ctrl+click` opening in both terminal and editor, routed through a centralized `open_url(url, external)` helper.
  - Per-workspace **Links do projeto** sidebar section and management modal (editable name+URL list, automatic GitHub remote suggestions, Azure DevOps `org`/`project` settings, persisted in `state.json`, and searchable in `Ctrl+K`).
- **Optional Integrated Browser Window (M13)**:
  - Optional `browser` Cargo feature (`tao` + `wry` on Windows / WebView2, built in Windows CI with `--features browser`) providing an Orbit-managed native browser window with synchronized address bar, Back/Forward/Reload controls, and history in the **Navegador** panel (`Ctrl+Shift+O`).
  - Smart Links (`open_url`) route to the integrated browser when enabled (`Shift+click` opens the system browser). On Linux (or when built without `--features browser`), links fall back seamlessly to the OS default browser with zero `webkit2gtk` dependency.

### Known Limitations
- **Compact layout (1280x800)**: opening Explorer, Editor, and Notes simultaneously at 1280x800 narrows the central editor pane and can degrade modal rendering; command-block `Ctrl+C` / `Rerun` buttons wrap text vertically when placed beside the Notes panel.
- **Editor cursor navigation**: Iced 0.13 does not expose absolute cursor positioning, so navigation scrolls to any line but only positions/selects the cursor within the first 4,000 lines (above that limit, the target line is highlighted in the gutter).
- **Smart Links in editor**: Iced 0.13's `text_editor` does not support arbitrary inline underlines alongside syntax highlighting; `Ctrl+click` on a link at the cursor position still opens it.
- **Notes panel**: `[[note#section]]` displays a target section indicator in the header (Iced's Markdown widget does not expose heading scroll anchors), and vaults refresh on panel open, save/create, or manual refresh rather than via a continuous file watcher.
- **Browser window**: uses a dedicated Orbit-managed WebView2 window on Windows rather than an embedded child view to avoid Iced/winit event-loop and overlay z-order conflicts; Linux intentionally uses the system browser fallback.

## [0.2.0] - 2026-12-10

### Added
- **Real terminal emulator (`orbit-term`)**: powered by `alacritty_terminal` with full grid emulation, 16/256/truecolor ANSI palettes, bold/italic/underline attributes, cursor rendering, scrollback, mouse selection, clipboard copy/paste (`Ctrl+Shift+C` / `Ctrl+Shift+V`), bracketed paste, dynamic PTY resizing, and full keyboard passthrough for interactive TUIs (`vim`, `htop`, `claude` CLI).
- **Warp-style command blocks & shell integration**: automatic OSC 133 / OSC 633 / OSC 7 shell integration for Bash, Zsh, and PowerShell tracking prompt boundaries, command text, exit status, duration, and working directory; per-session `BLOCKS` / `RAW` toggle (`Ctrl+Shift+B`), automatic alt-screen bypass, block navigation (`Ctrl+Up` / `Ctrl+Down`), and one-click Copy Cmd / Copy Output / Rerun actions.
- **Tabs, split panes & Command Palette**: native tab bar and resizable `pane_grid` splits (`Ctrl+T`, `Ctrl+W`, `Ctrl+Shift+D`, `Ctrl+Shift+E`, `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Ctrl+1..9`), clean PTY teardown on close, and fuzzy-searchable Command Palette (`Ctrl+K`).
- **Local AI Agent Launcher**: cross-platform `PATH` discovery for local CLI agents (`claude`, `codex`, `gemini`, `agy`), dedicated agent picker (`Ctrl+Shift+A`) and palette launchers, live status inference (`Running`, `WaitingInput`, `Idle`, `Exited`), pulsing indicators, and actionable waiting-for-input notification banners.
- **Persistence & Settings modal (`Ctrl+,`)**: atomic `config.toml` preferences (dark/light theme, terminal font family & size with live preview, OS default shell override) and `state.json` session persistence restoring workspaces, tabs, split layouts, and command block history across restarts.
- **Refined native visual design & branding**:
  - Deep graphite dark theme (`#0d0e13`) with sober violet/indigo Orbit accent (`#7c6df2`) plus high-contrast light theme (`#f8f9fc` / `#5b4ce0`), WCAG AA contrast tokens, and consistent spacing/radius/hover/pressed states.
  - Embedded **Inter** UI typography and **JetBrains Mono** terminal font (SIL OFL 1.1) with zero system font dependency.
  - Native canvas vector icon catalog (zero emojis), refined sidebar, tab bar, status bar, empty states, and Welcome screen with essential keyboard shortcuts.
  - Dynamic window title, embedded multi-resolution `orbit.ico` for Windows (`winresource`), runtime window icon, and `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` in release builds.

### Changed
- Upgraded GitHub Actions CI workflows to Node 24-native action releases and added strict `cargo clippy --workspace --all-targets -- -D warnings` enforcement.

## [0.1.0] - 2026-12-09

### Added
- Initial 100% Rust local-first workspace architecture (`orbit-core`, `orbit-pty`, `apps/orbit`) built on Iced 0.13 and `portable-pty`.
- Foundational domain model (`Workspace`, `Session`, `SessionKind`, `CommandBlock`, `BlockStatus`, `OrbitEvent`), stateful `vte`-based OSC 133 parser, and baseline GitHub Actions CI/release pipeline.

[0.3.0]: https://github.com/cpracideli/orbit/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/cpracideli/orbit/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/cpracideli/orbit/releases/tag/v0.1.0
