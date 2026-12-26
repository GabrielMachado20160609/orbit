# Marcas de outras empresas

Os arquivos desta pasta são marcas dos seus donos. Eles **não** fazem parte da licença MIT do
Orbit: aparecem só para dizer qual agente está em cada aba. O Orbit não é feito, patrocinado
nem endossado por essas empresas.

| Arquivo | O que é | Origem | Regras |
| --- | --- | --- | --- |
| `claude-spark.svg` | Fagulha do Claude, em clay `#D97757` | Arquivo oficial `Claude Spark - Clay.svg`, do press kit da Anthropic (`anthropic.com/press-kit`, que baixa de `www-cdn.anthropic.com`), baixado em 23 de dezembro de 2026 e usado sem alteração | <https://www.anthropic.com/legal/trademark-guidelines> |
| `antigravity-arch.svg` | Ícone oficial do Antigravity | Arquivo oficial `favicon.svg` do site do produto, <https://antigravity.google/favicon.svg>, baixado em 23 de dezembro de 2026 e usado sem alteração | <https://partnermarketinghub.withgoogle.com/brands/google/branding-guidelines/how-to-show-googles-brand/> |
| `openai-blossom.svg` | Blossom da OpenAI, usado para o Codex | `OpenaiLogoRegularBoundingBox`, do pacote oficial `@openai/apps-sdk-ui` 0.2.2 (MIT, © 2025 OpenAI) | <https://openai.com/brand/> |
| `github-copilot.svg` | Ícone oficial do GitHub Copilot | `icons/copilot-24.svg` do repositório oficial `@primer/octicons` (`github.com/primer/octicons`, MIT, © GitHub), baixado em 26 de dezembro de 2026 e usado sem alteração | <https://github.com/logos> |
| `opencode-mark.svg` | Marca geométrica "O" do OpenCode | Derivada da marca oficial `packages/identity/mark.svg` e `mark-light.svg` do repositório oficial `anomalyco/opencode` (MIT), sem o quadrado de fundo para se integrar aos temas claro e escuro, baixada em 26 de dezembro de 2026 | <https://opencode.ai/brand> |
| `qwen-code.png` | Ícone oficial do Qwen Code | `packages/chrome-extension/public/icons/icon-128.png` do repositório oficial `QwenLM/qwen-code` (Apache-2.0, © Qwen Team), reduzido para 96 px com fundo transparente em 26 de dezembro de 2026 | <https://github.com/QwenLM/qwen-code> |

Conferido em 26 de dezembro de 2026.

## Ao usar

- **OpenAI:** só para falar de um produto da OpenAI, em preto ou branco, com espaço livre em
  volta. Nada de tingir com a cor do estado do agente, cortar ou juntar a outro desenho. Usar o
  logo é aceitar as regras da página acima.
- **Claude:** a Anthropic pede autorização prévia para o uso das marcas dela e não permite
  alterar cor, fonte ou proporção, nem sugerir endosso. O arquivo aqui é o oficial, inteiro,
  só para identificar o Claude Code.
- **Antigravity:** o Google pede autorização para usar ícones de produto. O desktop e o celular
  mostram o logo oficial `antigravity-logo.png` do mesmo site
  (<https://antigravity.google/assets/image/antigravity-logo.png>, fundo transparente), reduzido
  para 96 px e embutido em base64 em `apps/orbit/src/icons.rs` e
  `crates/orbit-relay/web/ui.js`; o `antigravity-arch.svg` desta pasta é o `favicon.svg` oficial,
  guardado como fonte vetorial da mesma marca.
- Nada de tingir com a cor do estado do agente, cortar ou juntar a outro desenho. O estado
  (aguardando, terminou) aparece num ponto ao lado, nunca na cor da marca.
- Ao trocar um arquivo, ajuste os três lugares: esta pasta, `Brand` (`apps/orbit/src/icons.rs`)
  e `AGENT_MARKS` (`crates/orbit-relay/web/ui.js`), e registre a origem na tabela.
