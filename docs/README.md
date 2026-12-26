# Documentação do Orbit

Índice dos documentos desta pasta, um por linha.

- [AGENT-MAP.md](AGENT-MAP.md) — Mapa do Orbit: uma aba com os agentes de todos os projetos abertos, cada projeto como um planeta.
- [API.md](API.md) — API local e MCP: como programas externos (Claude Code, scripts e outros clientes MCP) acionam o Orbit.
- [ARCHITECTURE.md](ARCHITECTURE.md) — Arquitetura do Orbit: workspace Cargo, limites entre os crates e as costuras para execução remota.
- [AWAY-SUMMARY.md](AWAY-SUMMARY.md) — Resumo "enquanto você estava fora": o que os agentes fizeram na sua ausência e quem precisa de você.
- [CODE-SIGNING.md](CODE-SIGNING.md) — Estudo sobre assinatura digital do `orbit.exe` e do instalador para evitar o aviso do SmartScreen.
- [CONTRAST-AA.md](CONTRAST-AA.md) — Estudo e aplicação do contraste WCAG AA (4.5:1) nos temas embutidos.
- [CONVERSATIONS.md](CONVERSATIONS.md) — Conversas anteriores dos agentes: encontrar e retomar sessões do Claude Code, Codex, Antigravity, GitHub Copilot e Qwen Code.
- [COSTS.md](COSTS.md) — Custos dos agentes: de onde vem o valor mostrado por aba e como funciona o aviso de gasto.
- [I18N.md](I18N.md) — Idioma da interface: português ou inglês, escolhido em Configurações e aplicado sem reiniciar.
- [LIBRARY.md](LIBRARY.md) — Skills, agentes e instruções: o que cada agente lê do projeto aberto e da pasta do usuário.
- [OUTPUT-CARDS.md](OUTPUT-CARDS.md) — Cards de saída: testes e JSON viram um card abaixo do comando quando ele termina.
- [QUEUE.md](QUEUE.md) — Fila de pedidos para os agentes: escreva o que vem depois e o Orbit envia um pedido por vez.
- [REMOTE.md](REMOTE.md) — Orbit Remote: acompanhar e controlar o Orbit do desktop pelo celular, sem abrir portas.
- [REVIEW.md](REVIEW.md) — Revisão de diff: comentar linhas alteradas pelo agente e enviar todos os comentários numa mensagem só.
- [SAME-TASK.md](SAME-TASK.md) — A mesma tarefa em vários agentes, cada um na sua worktree, para comparar e ficar com um resultado.
- [SERVER.md](SERVER.md) — Orbit Server (`orbit-server`): binário Linux sem interface que mantém terminais e agentes ligados 24 horas.
- [THEMES.md](THEMES.md) — Temas personalizados em TOML para a interface e o terminal, na pasta `themes/` da configuração.
- [UNDO.md](UNDO.md) — Desfazer um pedido: voltar os arquivos do repositório ao estado anterior a um pedido ao agente.
- [WORKTREES.md](WORKTREES.md) — Worktrees prontas para usar: o Orbit completa `.env` e dependências que o git não traz.

Outros arquivos desta pasta:

- `images/` — imagens usadas pela documentação e pelo README do projeto.
- `release-key.asc` — chave pública GPG para conferir a assinatura das releases.
