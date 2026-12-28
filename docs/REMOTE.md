# Orbit Remote

Orbit Remote permite acompanhar e controlar o Orbit do desktop pelo
celular, sem abrir portas no computador e sem que o servidor intermediário consiga
ler o conteúdo das mensagens.

Status: PWA mobile pareável, criptografia no navegador, reconexão automática,
computadores salvos, sessões/terminal/aprovações, início de agente (com escolha
de modelo e worktree), grafo do Orquestrador e Web Push/VAPID — hoje enviado
direto pelo computador, sem passar pelo relay. Depois disso vieram também:
pedidos dos agentes por inteiro, conversa com o agente como mensagens, terminal
no tamanho do celular, fotos e arquivos pelo celular, fila de pedidos,
worktrees, skills e agentes, conversas antigas, compartilhamento de uma aba por
link só leitura, tela larga no navegador e idioma português ou inglês. Os
recursos de protocolo só aparecem quando o host anuncia a capability
correspondente (`crates/orbit-core/src/remote.rs`, módulo `capabilities`).
O que falta está em
[Pendências](#pendências).

## Arquitetura

```text
 Orbit desktop ──(WSS, saída)──►  orbit-relay  ◄──(WSS)── celular (navegador/app)
      │                              │                        │
      └──────── E2EE: X25519 + HKDF-SHA256 + ChaCha20-Poly1305 ┘
```

- **O desktop só faz conexões de saída** (`/ws/desktop`). Nada é exposto no
  computador; funciona atrás de NAT/firewall corporativo que permita HTTPS.
- **O relay (`crates/orbit-relay`) só repassa envelopes cifrados.** Ele autentica
  as pontas por prova de posse da chave estática X25519, controla códigos de
  pareamento de uso único, limites e rate limit, mas nunca recebe chaves de sessão
  nem texto claro. Estado 100% em memória.
- **Biblioteca cliente (`crates/orbit-remote-client`)**: criptografia, protocolo de
  fio e os handles assíncronos `DesktopHandle` (usado pelo app) e `DeviceHandle`
  (usado pelos testes e pela futura UI mobile).
- **Protocolo de aplicação (`orbit_core::remote::RemoteMessage`, v2)**: JSON versionado
  (`Hello` com `capabilities` opcionais, `Ping/Pong`, `ListWorkspaces/Workspaces`,
  `Subscribe/Ack/TerminalOutput` com janela de crédito, `Input`, `Resize`, `OpenShell`/
  `SessionOpened`, `CloseSession`, `CreateWorkspace`, `AccessLog`, aprovações,
  `StartAgent` com `skip_permissions`, arquivos, Git, notas, uso/cotas e `Error`).
  Clientes v1 seguem compatíveis; convidados somente leitura recebem `read_only`.
- **App (`apps/orbit/src/remote.rs` e `remote_settings.rs`)**: configuração,
  reconexão automática, pareamento por QR, revogação e indicador na barra de status;
  o app implementa `orbit_host::remote::HostBackend` e delega o despacho do protocolo
  remoto (`orbit_host::remote::dispatch_or_passthrough` + `RemoteProtocolState`) e os
  PTYs vivos (`SessionHost`) para `crates/orbit-host` (sem Iced nem tokio), base do
  `orbit-server`.
- **PWA (`crates/orbit-relay/web`)**: UI mobile responsiva, pareamento por URL/código,
  reconexão automática, terminal, aprovações e novo agente; identidade e desktops
  pareados ficam no IndexedDB.

## Modelo de segurança

Identidades:

- Desktop e celular têm cada um uma chave estática X25519. O `id` público é um hash
  da chave pública. A identidade do desktop é gerada na primeira vez que um relay é
  configurado e fica em `remote.json` (permissão `0600` no Linux/macOS).

Pareamento (QR):

1. O desktop pede um código ao relay (`RequestPairing`). O relay devolve um código
   de 8 caracteres (uso único, expira em `ORBIT_RELAY_PAIR_TTL_SECS`) e a URL base
   `https://relay/pair#v=1&code=XXXX-XXXX&dpk=<chave pública do desktop>`.
2. O desktop confere se a URL contém a **sua** chave pública e o mesmo código, gera
   localmente um `pairing_secret` aleatório de 32 bytes e acrescenta
   `&ps=<base64url>` ao fragmento. **O segredo nunca é enviado ao relay**; ele só
   existe na memória do desktop e no QR exibido na tela.
3. O celular escaneia o QR, prova ao relay que possui sua chave estática e envia
   `pairing_proof = BLAKE3::keyed_hash(pairing_secret, domain || len(código) ||
   código normalizado || desktop_pub || device_pub || device_ephemeral_pub)`.
4. O relay repassa o `pairing_proof` opaco ao desktop. O desktop só aprova se o código
   corresponder a uma oferta pendente **dele**, ainda válida, e se a prova bater
   (comparação em tempo constante). A oferta é consumida a cada tentativa, expira
   junto com o código e é descartada ao cancelar ou ao desconectar.
5. As duas pontas derivam a sessão E2EE a partir de DH estático+efêmero; o celular
   valida o `desktop_id` contra a `dpk` recebida fora de banda (QR).

Sessão: ChaCha20-Poly1305 com chaves por direção (HKDF), AAD ligada à sessão e
contador monotônico (proteção contra replay e reordenação).

### Ameaças consideradas

- **Relay malicioso ou comprometido**: não lê conteúdo (E2EE) e **não consegue
  parear um dispositivo próprio**, porque não conhece o `pairing_secret` (corrigido
  na Fase A; antes o desktop aprovava qualquer `PairRequest`). Pode negar serviço,
  ver metadados (IPs, horários, tamanhos, ids públicos) e derrubar conexões.
- **Alguém que só vê o código de 8 caracteres** (por cima do ombro, log de proxy):
  sem o segredo do QR o pareamento é rejeitado pelo desktop.
- **Vazamento do QR**: quem fotografar o QR enquanto ele está na tela pode parear
  antes de você. Mitigações: uso único, expiração curta, botão *Cancelar*, a lista
  de dispositivos pareados mostra nome e data, e *Revogar* remove o acesso na hora.
  Não compartilhe a imagem do QR.
- **Fragmento da URL**: `#...` não é enviado pelo navegador em requisições HTTP,
  então `code`, `dpk` e `ps` não aparecem em logs de acesso do proxy/relay ao abrir
  a página `/pair`. Evite colar a URL completa em chats ou encurtadores.
- **Arquivo `remote.json`**: contém a chave privada do desktop. Quem ler esse
  arquivo pode se passar pelo desktop perante dispositivos já pareados. Proteja a
  conta do sistema; para "resetar", apague o arquivo (todos precisarão parear de
  novo).
- **Força bruta de códigos**: alfabeto de 32 símbolos x 8 caracteres, limite de
  tentativas por código, rate limit por conexão e, agora, prova HMAC obrigatória.

## Implantação (ambiente do Caio)

Recomendação: rodar o relay em container, escutando só em `127.0.0.1:8787`, atrás
de um proxy reverso com HTTPS e suporte a WebSocket. Os exemplos abaixo são
**documentação**: nada foi implantado.

### Imagem Docker

```bash
# na raiz do repositório
docker build -f crates/orbit-relay/Dockerfile -t orbit-relay:local .
docker run --rm -p 127.0.0.1:8787:8787 \
  -e ORBIT_RELAY_PUBLIC_URL=https://orbit-relay.example.com orbit-relay:local
```

Imagem final: `gcr.io/distroless/cc-debian12:nonroot` (usuário não-root, sem
shell), com `HEALTHCHECK` embutido (`orbit-relay --healthcheck`, que consulta
`/healthz`). Há um exemplo em `crates/orbit-relay/docker-compose.example.yml`.

Sem Docker: `cargo build --release -p orbit-relay` e rode o binário com
`ORBIT_RELAY_WEB_DIR` apontando para `crates/orbit-relay/web`. O CI também gera
binários estáticos `orbit-relay-linux-x86_64` e `orbit-relay-linux-arm64` (musl)
nos releases.

O diretório web deve ser distribuído inteiro. `ORBIT_RELAY_WEB_DIR` aponta para
essa raiz; `/` e `/pair` servem o `index.html`, enquanto `/ws/device` permanece
exclusivamente WebSocket. O service worker guarda apenas os recursos estáticos
do shell, sem armazenar tráfego de `/ws`; a tela abre offline depois da primeira
visita, mas conectar ao desktop exige relay acessível.

## PWA e criptografia do navegador

O shell instalável usa `manifest.webmanifest`, ícones PNG 192/512 e `sw.js`.
Os algoritmos X25519, SHA-256/HKDF, BLAKE3 e ChaCha20-Poly1305 são fornecidos
localmente pelo bundle MIT `web/vendor/noble-crypto.js`; Inter e JetBrains Mono também são servidas
localmente de `web/fonts/`. Nenhuma biblioteca criptográfica ou fonte é
carregada de CDN. O segredo de pareamento fica no
fragmento do QR, e o navegador o remove da barra de endereço ao abrir `/pair`.
O storage IndexedDB contém a identidade X25519 do dispositivo e os dados
públicos/URLs dos desktops pareados.

### Idioma

O app fala português ou inglês: segue o idioma do navegador, e **Ajustes > Idioma**
fixa um dos dois. Os avisos saem no mesmo idioma. Detalhes em `docs/I18N.md`.

### Reconexão e computadores salvos

- Ao abrir, o app reconecta sozinho ao último computador usado (ou ao único
  salvo). Com vários e nenhum registro do último, a tela inicial lista os
  computadores para escolher.
- Se a conexão cai (celular dormiu, troca de rede, relay reiniciou), o app tenta
  de novo com espera exponencial de 1s, 2s, 4s ... até 30s, e tenta na hora
  quando volta para a frente ou a rede volta. A linha do computador mostra
  *Reconectando…*. Depois de uma revogação o app não tenta mais.
- **Ajustes > Computadores** lista os computadores salvos: **Conectar** troca de
  computador e **Esquecer** apaga os dados dele deste aparelho (pede
  confirmação). Esquecer não revoga o aparelho no desktop; para isso use
  **Revogar** em Configurações > Remoto.

### Nomes dos dispositivos

Os nomes são rótulos locais; o relay só conhece os ids.

- No desktop, **Renomear** em Configurações > Remoto troca o nome de um
  dispositivo pareado (até 40 caracteres; Enter salva).
- No celular, tocar no nome de um computador em **Ajustes > Computadores** abre
  o campo para renomear. O nome inicial é o endereço do relay, o que ajuda pouco
  quando dois computadores usam o mesmo relay.

### Número de segurança

Cada par computador + celular tem um número de segurança de 16 dígitos
(`1234-5678-9012-3456`), calculado das duas chaves públicas. Ele aparece em
**Configurações > Remoto** no desktop, embaixo de cada dispositivo pareado, e em
**Ajustes > Computadores** no celular. Tocar no número no celular abre a
conferência: **Confere** marca o computador como conferido neste aparelho;
**Não confere** avisa para esquecer o computador e parear de novo, porque
números diferentes indicam chaves trocadas no caminho. A conferência é opcional
e local: nada é enviado ao relay.

## Testes do cliente web

O teste unitário Rust determinístico grava os vetores de paridade em
`crates/orbit-relay/web/tests/vectors.json`. Em seguida, rode no root:

```sh
cargo test -p orbit-remote-client generate_web_crypto_vectors
node --test crates/orbit-relay/web/tests/crypto.test.mjs \
  crates/orbit-relay/web/tests/push.test.mjs
```

O segundo comando compara IDs, proofs de autenticação/pareamento, chaves de
sessão, prefixos de nonce e ciphertexts entre Rust e JavaScript; não requer
dependências npm.

O E2E inicia um relay/desktop mock local e valida o fluxo cifrado no Chromium
headless em viewport 390x844:

```sh
npm ci --prefix crates/orbit-relay/web/tests/e2e
npx --prefix crates/orbit-relay/web/tests/e2e playwright install chromium
npm test --prefix crates/orbit-relay/web/tests/e2e
```

### Caddy

```caddyfile
orbit-relay.example.com {
    encode gzip
    reverse_proxy 127.0.0.1:8787
}
```

Caddy emite o certificado e faz o upgrade de WebSocket automaticamente.

### nginx

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

server {
    listen 443 ssl http2;
    server_name orbit-relay.example.com;
    ssl_certificate     /etc/letsencrypt/live/orbit-relay.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/orbit-relay.example.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_read_timeout 120s;   # > ping do relay (30s)
        proxy_send_timeout 120s;
    }
}
```

### Painéis tipo Coolify / Traefik

Crie uma aplicação a partir do repositório usando o Dockerfile
`crates/orbit-relay/Dockerfile` com **contexto na raiz**, porta interna `8787`,
domínio HTTPS apontando para ela e as variáveis abaixo (principalmente
`ORBIT_RELAY_PUBLIC_URL` igual ao domínio público). Traefik encaminha WebSocket
sem configuração extra; confira apenas timeouts de conexões ociosas acima de 60s.
O healthcheck da imagem já cobre `/healthz`. Uma única réplica (estado em
memória).

### Variáveis de ambiente

| Variável | Padrão | Descrição |
| --- | --- | --- |
| `ORBIT_RELAY_BIND` | `0.0.0.0:8787` | Endereço/porta de escuta (HTTP + WebSocket). |
| `ORBIT_RELAY_PUBLIC_URL` | `http://localhost:<porta>` | URL pública HTTPS usada para montar o link do QR. **Defina em produção.** |
| `ORBIT_RELAY_WEB_DIR` | `./web` (`/app/web` na imagem) | Arquivos estáticos servidos em `/` (UI mobile). |
| `ORBIT_RELAY_PAIR_TTL_SECS` | `300` | Validade do código de pareamento. |
| `ORBIT_RELAY_MAX_FRAME` | `262144` | Tamanho máximo de frame WebSocket (bytes, mínimo 1024). |
| `ORBIT_RELAY_RATE_PER_SEC` | `60` | Mensagens por segundo por conexão (token bucket). |
| `ORBIT_RELAY_MAX_DEVICES` | `8` | Dispositivos conectados simultaneamente por desktop. |
| `ORBIT_VAPID_PRIVATE_KEY` | efêmera | Escalar privado P-256 de 32 bytes em base64url (sem padding) para Web Push. Ausente: o relay gera uma chave a cada início e avisa no log. |
| `ORBIT_VAPID_SUBJECT` | `mailto:orbit-relay@localhost` | Claim `sub` do VAPID (`mailto:voce@exemplo.com` ou URL https). Alguns serviços de push (Apple) exigem um contato real. |
| `ORBIT_RELAY_DISABLE_UPDATE_CHECK` | unset | Set to `1` to turn off the update check. The relay then never contacts GitHub, and versions show **Not checked**. |
| `ORBIT_RELAY_UPDATE_URL` | GitHub latest release of `cpracideli/orbit` | Address of the latest-release JSON (`tag_name`, `html_url`), for a mirror or a fork. |
| `RUST_LOG` | `orbit_relay=info` | Nível de log (`tracing`). |

Fixos no código: 5 tentativas por código, ping a cada 30s, timeout de 60s sem
resposta, handshake de 15s, até 1024 códigos pendentes no relay.

### Versions and updates

**Settings → Versions** in the web app lists Orbit Desktop, Orbit Server and Orbit
Relay, each as **Up to date**, **Update vX.Y.Z** (links to the release) or
**Unknown**. Nothing is updated automatically.

- Desktop and server send their version inside the end-to-end encrypted `hello`,
  so the relay does not see it. Hosts that predate this show **Version not
  reported**. A host that is not connected shows the last version it reported.
- The relay asks GitHub for the latest release, at most once every 30 minutes
  (**Check** allows one request per minute), and serves it at `GET /api/version`.
  The phone never contacts GitHub for this, and the request carries only the
  relay version in its `User-Agent`. If GitHub cannot be reached, the last known
  answer is kept.

To update the relay, pull the new code or binary, then rebuild and restart it. The
web directory must come from the same version.

## Pedidos dos agentes

Quando o Claude Code pede permissão para usar uma ferramenta, faz uma pergunta com
opções ou quer aprovação de um plano, o pedido aparece em quatro lugares ao mesmo
tempo: no diálogo do terminal, num cartão no canto do Orbit, na lista de agentes da
barra de status e nos aparelhos pareados. Vale a primeira resposta, de onde vier; nos
outros lugares o pedido some.

- No celular, a folha **Precisa de você** mostra a aba, o comando inteiro, o trecho que
  muda ou o plano, com **Permitir** e **Negar**, ou as opções da pergunta. **Depois**
  recolhe a folha num aviso, e o agente continua esperando.
- Quando o pedido não cabe na tela (mais de 6 mil letras), ela mostra o começo e manda ver o
  resto na aba, sem **Permitir**. Na lista de agentes do computador, um comando de várias
  linhas ou uma edição também se permite só depois de abrir.
- Um clique ou toque logo depois de a lista mudar não conta: o botão pode ser o de outro
  pedido.
- Um app do celular antigo, servido por um relay ainda não atualizado, não recebe pedidos: ele
  só mostraria a primeira linha do comando. O aviso de que o agente espera continua chegando.
- Um aparelho que conecta depois recebe os pedidos que ainda esperam.
- Quem entrou por link de compartilhamento não vê nem responde pedidos.
- Aprovar um plano por aqui volta o Claude ao modo em que ele pergunta antes de editar. O
  modo automático se escolhe no terminal.
- Permitir vale para aquele pedido. Regras permanentes ("não perguntar de novo") só no
  terminal.

**Como funciona.** O Orbit abre a aba do Claude com três hooks do tipo `http`
(`UserPromptSubmit`, `PermissionRequest` e `Stop`) no `--settings`, sem mudar os
arquivos de configuração do Claude, e escuta numa porta sorteada de `127.0.0.1`. O
código de acesso vai pelo ambiente da aba e só serve para avisar: quem o tem não
consegue responder a um pedido. Os hooks que você já usa continuam valendo. No
protocolo, o computador manda `approval_request` e `approval_resolved`, e o aparelho
responde com `approval_decision`, dentro do canal cifrado.

**Limites.**

- Só para abas do Claude Code abertas pelo Orbit, da versão 2.1.80 em diante. Codex,
  Antigravity e Qwen Code continuam com o aviso de que esperam você, sem o conteúdo do
  pedido (o Qwen Code suporta hooks em `settings.json`, mas não aceita hooks temporários por aba
  via linha de comando sem alterar a configuração do usuário, por isso o estado dele segue lido
  pela tela).
- O GitHub Copilot CLI (1.0.51 em diante) avisa quando começa, quando abre um pedido de
  permissão ou uma pergunta e quando termina, mas a resposta é só no terminal da aba. O Orbit
  carrega os avisos com `--plugin-dir`, de uma pasta por aba em `copilot-hooks`, ao lado do
  `config.toml` (no servidor, na pasta de estado), e abre a aba com
  `COPILOT_HOOK_ALLOW_LOCALHOST=1`, que libera hooks `http` para o próprio computador. Com os
  hooks desligados no Copilot, o estado volta a ser lido pela tela.
- O OpenCode (1.19.6 em diante na linha 1, 2.6.7 em diante na linha 2) avisa o mesmo que o
  Copilot, e também quando o pedido foi respondido; a resposta é só no terminal da aba. O Orbit
  carrega um plugin só de leitura, da pasta `opencode-plugin` ao lado do `config.toml` (no
  servidor, na pasta de estado), pela variável `OPENCODE_CONFIG_CONTENT` da aba, somado ao que
  você já tiver nela. Na linha 2 a aba abre com `--standalone`, porque o serviço em segundo
  plano dela é um só para todas as abas. Na linha 1 o plugin só entra depois que o OpenCode
  instalou as dependências de plugins em `~/.config/opencode`, o que ele faz sozinho na primeira
  vez que abre; até lá o estado é lido pela tela. Parar o agente com Esc no meio do trabalho não gera
  aviso: a aba passa a esperar você depois de 10 segundos de silêncio.
- Perguntas pelo celular aceitam as opções oferecidas; para escrever outra resposta,
  abra a aba.
- Uma organização pode bloquear hooks nas configurações gerenciadas do Claude. Nesse
  caso o Orbit volta a adivinhar o estado pela tela.
- Para desligar: Configurações > Agentes > Custos e uso > **Pedidos dos agentes**
  (`follow_agent = false` em `[usage]`, no `config.toml`). Vale para abas novas, e também para
  os avisos do Copilot e do OpenCode.

## Notificações push (Web Push / VAPID)

O PWA instalado recebe um aviso no celular quando um agente remoto passa a
precisar de você ou termina, mesmo com o app fechado. O aviso diz o motivo:

| Quando | Título | Texto |
| --- | --- | --- |
| Pede permissão | "Claude pede sua permissão" | projeto e o que ele quer fazer |
| Fez uma pergunta | "Claude fez uma pergunta" | projeto e a pergunta |
| Montou um plano | "Claude tem um plano para você aprovar" | projeto e o começo do plano |
| Terminou | "Claude terminou" | projeto e o começo da resposta |
| Parou, sem dizer por quê | "Codex está esperando você" | projeto |
| O processo saiu | "Claude foi encerrado" | projeto |

Os quatro primeiros dependem do que o agente conta ao Orbit (veja
[Pedidos dos agentes](#pedidos-dos-agentes)). O Claude Code conta os quatro; o GitHub Copilot e o
OpenCode avisam permissão, pergunta e fim, e a resposta é no terminal da aba. Nos outros agentes o
Orbit só sabe que a tela parou. Tocar no aviso abre a aba. Um aviso novo da mesma aba troca o anterior, e abrir a aba apaga o aviso dela.

**Quem envia.** O próprio computador (ou o `orbit-server`), direto ao serviço de
push do navegador. O celular cria a chave VAPID dele, faz a inscrição e entrega
endereço e chaves ao computador pelo canal cifrado (`set_push`, capability `push`).
O computador guarda isso em disco, então reiniciar o relay não perde nada, e o
aviso sai mesmo com o relay fora do ar.

**Privacidade.** O texto vai cifrado para o navegador do celular (RFC 8291,
`aes128gcm`): o serviço de push (Google, Mozilla, Apple) vê o endereço do aparelho,
o instante, o tamanho, se é urgente e um código que identifica a aba (`Topic`). O relay
não vê nada. O texto aparece na tela bloqueada conforme a configuração de
notificações do celular.

**Regras.** Só aparelhos pareados e com a preferência ligada; convidados não
recebem. O mesmo aviso não se repete em menos de 5 s na mesma aba, menos quando o
agente está parado por sua causa. Um aviso não entregue em 4 horas é descartado. 404/410 apagam a
inscrição.

### Versões antigas

| Computador | Relay | Como o aviso chega |
| --- | --- | --- |
| com `push` | app web novo | direto, com o motivo |
| sem `push` | qualquer | pelo relay, texto genérico |
| com `push` | app web antigo | pelo relay, texto genérico |

O navegador só aceita uma inscrição por vez. Quem usa o mesmo celular com um computador
novo e um antigo recebe avisos do último a que se conectou, até atualizar o antigo.

No caminho antigo o desktop envia `notify_push` ao relay, que faz um `POST` sem corpo
em cada inscrição, com a chave VAPID dele. O service worker mostra "Uma sessão do
seu desktop precisa de você". As chaves abaixo só servem para esse caminho.

### Gerar as chaves VAPID

Basta um escalar P-256 aleatório de 32 bytes em base64url:

```sh
openssl rand -base64 32 | tr '+/' '-_' | tr -d '=\n'
# ou, a partir de uma chave EC real:
openssl ecparam -name prime256v1 -genkey -noout -outform DER \
  | tail -c +8 | head -c 32 | basenc --base64url -w0 | tr -d '='
```

Guarde o valor como segredo do relay (`ORBIT_VAPID_PRIVATE_KEY`) e defina
`ORBIT_VAPID_SUBJECT`. A chave pública (`applicationServerKey`) é derivada e
publicada em `GET /push/public-key` (`{"public_key": "<ponto P-256 não
comprimido, base64url>"}`). Sem `ORBIT_VAPID_PRIVATE_KEY` o relay usa uma chave
efêmera (aviso `WARN` no log): as inscrições deixam de valer a cada reinício e o
aparelho precisa reabrir o app para se reinscrever. Nunca logamos a chave
privada.

### Limitações

- **HTTPS obrigatório.** Service workers e Web Push só funcionam em origem
  segura (HTTPS); `http://localhost` é aceito para testes. No iPhone o PWA
  precisa estar instalado na Tela de Início (iOS 16.4+).
- No caminho antigo as inscrições ficam **só em memória** no relay (nada em disco).
  Ao reiniciar o relay, o app se reinscreve na próxima vez que abrir e conectar;
  até lá não há push para aquele aparelho.
- Revogar um dispositivo remove a inscrição dele. Fechar o app **não** remove.
- O computador e o relay recusam endpoints que não sejam `https://` e hosts internos
  (localhost, IPs privados/loopback), e não seguem redirecionamentos.
- Preferência no desktop: **Configurações > Remoto > Notificações push**
  (`push_notifications` em `remote.json`, padrão ligado). No celular, o botão
  **Ativar notificações** pede a permissão do navegador.

## Configurar no Orbit

1. Abra **Configurações** (`Ctrl+,`) e vá até a seção **Remoto**.
2. Informe a URL do relay (ex.: `https://orbit-relay.example.com`) e clique
   **Aplicar** (ou Enter). Vazio = desligado (padrão).
3. O estado aparece ao lado do título: *Desligado*, *Conectando*, *Conectado* ou
   *Erro* (com mensagem curta). A reconexão é automática com espera exponencial
   (1s, 2s, 4s ... até 30s).
4. Com um relay configurado, a barra de status mostra um indicador discreto
   **Remoto** com o número de dispositivos conectados (neutro quando conectado,
   cor de aviso em erro).

### Parear

1. Em **Remoto**, clique **Parear dispositivo** (habilitado quando conectado).
2. Escaneie o QR com o celular. Abaixo dele ficam o código legível e a contagem
   regressiva. **Cancelar** descarta o segredo localmente.
3. Quando o celular conclui, ele aparece em **Dispositivos pareados** com nome e
   data.

### Revogar

Clique **Revogar** ao lado do dispositivo. Ele sai da lista e do `remote.json` na
hora; se o desktop estiver conectado, o relay derruba a conexão do aparelho
imediatamente. Offline, o relay recebe a lista atualizada na próxima conexão.

### Compartilhar uma aba por link

Na paleta de comandos, **Compartilhar esta aba por link (só leitura)** cria um
pareamento de uso único para a aba ativa e copia o link para a área de
transferência. O link é o mesmo endereço de pareamento do QR, com `&ro=1`: a
chave continua no fragmento (`#`), que nunca vai ao relay.

- Quem abre o link vira um dispositivo **convidado** ("Convidado: <título da
  aba>") na lista de pareados e vê só essa aba. A lista de workspaces que ele
  recebe tem apenas essa sessão, sem caminho.
- O desktop é quem garante o "só leitura": convidado só pode `Hello`, `Ping`,
  listar workspaces e assinar essa sessão. Teclas, colar, iniciar agente,
  aprovações e qualquer outra ação voltam com o erro `read_only`. O app web só
  esconde os controles.
- O link vale uma vez e expira junto com o código de pareamento
  (`ORBIT_RELAY_PAIR_TTL_SECS`, 5 minutos por padrão).
- O acesso termina sozinho depois de 8 horas, quando a aba é fechada, com
  **Parar de compartilhar esta aba** na paleta, ou com **Revogar** na lista.
- Convidados não recebem notificações push nem a lista de outras sessões.
- Só existe uma oferta de pareamento por vez: pedir um link cancela um QR
  aberto, e o contrário também.

### Tamanho do terminal no celular

Um terminal tem um tamanho só, no computador. Ao abrir uma aba, o celular pede o que cabe na tela
dele, e o agente ou o shell redesenha naquela largura.

- **Volta ao tamanho do computador** quando você sai da aba no celular, troca de aba, guarda o
  aparelho ou perde a conexão, e também quando você usa a aba no computador: digitar, clicar, rolar,
  trocar para ela ou voltar à janela do Orbit.
- **Com vários aparelhos**, vale o último que abriu ou usou a aba. Quando ele sai, volta o tamanho do
  aparelho anterior.
- **O teclado do celular** cobre linhas, mas não muda o tamanho. Girar o aparelho ou mudar a fonte muda.
- **Convidados** de um link de compartilhamento veem a aba no tamanho em que ela está.
- No Orbit Server não há janela própria: sem outro aparelho na aba, ela fica no último tamanho.

No protocolo, o host anuncia as capabilities `resize` e `release_size`. O aparelho manda `resize`
(20 a 500 colunas, 5 a 200 linhas) antes de `subscribe`, para a tela já chegar na largura certa, e
`release_size` ao sair. Quem mais acompanha a aba recebe o tamanho novo na própria saída
(`CSI 8 ; linhas ; colunas t`). Um host sem `resize` continua como antes, com a tela na largura do
computador.

### Conversa com o agente no celular

Numa aba de agente, o celular mostra a conversa como mensagens: o que você pediu, o que o agente
respondeu e, em uma linha, o que ele fez no meio ("Leu parser.rs · rodou cargo test (falhou)"; toque
para ver cada passo). O seletor **Conversa | Terminal** troca de visão, e as teclas ficam nas duas.

- **De onde vem:** do histórico que a própria CLI grava no computador (Claude Code, Codex
  e Qwen Code), e só o da conversa que está naquela aba. Quando o Orbit não sabe qual é, ou ela
  ainda está vazia, o celular mostra o terminal, sem o seletor. No Qwen Code, como o Orbit não
  instala hooks na aba, trocar de conversa lá dentro (`/clear`, `/new`, `/reset`, `/resume`) não
  atualiza o id seguido pela visão Conversa; abra a conversa nova pela lista de conversas antigas
  ou use o terminal. O Antigravity não publica o formato do histórico dele, e o do GitHub Copilot e
  o do OpenCode o Orbit ainda não lê aqui: neles é sempre o terminal.
- **Permissões, perguntas e planos** da aba aparecem acima das teclas, com as respostas que o Orbit
  sabe dar ([Pedidos dos agentes](#pedidos-dos-agentes)). Não há "sempre permitir": essa regra só se
  cria no terminal. Os pedidos de outras abas continuam na folha de sempre. Se o agente pede
  permissão sem avisar o Orbit, a conversa mostra o caminho para o terminal.
- **O terminal fica no tamanho do computador** enquanto a conversa está na tela.
- **Limites:** as 60 mensagens mais recentes (até 48 KB), com até 8.000 letras cada. O texto aparece
  quando a CLI o grava, em geral ao fim de cada resposta, e não letra por letra.
- **Convidados** de um link de compartilhamento veem só o terminal.

No protocolo, o host anuncia a capability `chat`; sem ela, o celular mostra o terminal, como antes.

| Mensagem | Resposta |
| --- | --- |
| `read_chat` (`session_id`, `revision` da última resposta) | `chat`: `revision`, `items` e `earlier`. Sem `revision`, não há conversa a mostrar; sem `items`, nada mudou |

Cada item é `user` ou `agent` (`text`, e `cut` se foi cortado) ou `actions` (`actions` com `what`,
`subject` e `failed`, e `more` se passaram de 60). O aparelho não manda caminho nem id de conversa:
quem sabe qual é a da aba é o host.

### Fotos e arquivos pelo celular

O clipe ao lado do campo de mensagem, na aba de um terminal ou agente, abre a câmera, a galeria
ou os arquivos do celular. Cada arquivo sobe na hora e fica acima do campo até você enviar a
mensagem: o texto e os arquivos vão juntos para a aba.

- **Num agente**, a foto entra na mensagem como imagem (testado com o Claude Code) e os outros
  arquivos entram como caminho, que o agente lê. **Num shell**, os caminhos entram entre aspas no
  comando; um arquivo sem texto só digita o caminho, sem Enter.
- Enviar antes de o arquivo terminar segura a mensagem, que sai sozinha quando o último chega. Se
  a conexão cair no meio, o envio continua de onde parou.
- Até 6 arquivos por mensagem, de até 20 MB cada. Fotos grandes são reduzidas no celular (2400 px
  no lado maior, JPEG) antes de subir.
- O arquivo passa pelo mesmo canal cifrado das outras mensagens: o relay não vê conteúdo nem nome.
- No computador ele só pode cair na pasta `uploads`, dentro da pasta de configuração do Orbit
  (no `orbit-server`, dentro de `/var/lib/orbit-server`), com permissão só para o seu usuário. O
  computador escolhe o nome (`data-hora-nome`); do nome enviado ficam só letras, números, `.`, `-`
  e `_`. Os arquivos somem depois de 7 dias, ou antes se a pasta passar de 500 MB.
- Convidados de um link de compartilhamento não enviam arquivos.
- **Na tela larga** o clipe fica no alto da janela, e também dá para soltar arquivos no terminal ou
  colar uma imagem copiada. Lá não há campo de mensagem: quando o envio termina, os arquivos entram
  no ponto em que você está digitando, sem Enter.
- O botão aparece com o relay e o Orbit atualizados. O relay antigo já repassa os arquivos; ele só
  não tem a tela nova.

No protocolo, o host anuncia a capability `uploads`. O celular manda `upload_chunk` (96 KiB por
parte, duas de cada vez) e o host responde `upload_progress` com quanto já tem; uma parte fora de
ordem é ignorada, e uma parte vazia só pergunta de onde retomar. `input_with_files` cola o texto e
os caminhos na sessão, sem Enter.

### Fila de pedidos pelo celular

Como usar está em `docs/QUEUE.md`. No protocolo, o host anuncia a capability `queue`. O celular
manda `watch_queue` a cada conexão, e o host responde `queue_state` (pedidos, motivo da pausa e
agentes abertos) e o repete quando algo muda. `queue_add` leva um `request_id` escolhido pelo
celular: repetido, o host confirma com `queue_added` sem pôr de novo. `queue_remove` só vale para
quem ainda espera, e `queue_pause` diz o estado desejado (`paused`), para dois toques seguidos não
se anularem.

Os comentários no diff (`docs/REVIEW.md`) vão por essa fila, sem mensagem própria.
`git_status_result` ganhou `root`, a pasta de onde partem os caminhos.

### Worktrees pelo celular

Como usar está em `docs/WORKTREES.md`. O host anuncia a capability `worktrees`. O celular manda
`list_worktrees` e o host responde `worktrees_result`: as worktrees, o PR e os testes de cada uma e o
agente aberto nela, que pode estar noutro projeto. `no_prs` diz por que não há PRs (`cli` ou
`remote`). O pedido de correção vai por `queue_add`.

### Skills e agentes pelo celular

Como usar está em `docs/LIBRARY.md`. O host anuncia a capability `library`; sem ela, a aba não
aparece. O código do host está em `orbit-core/src/remote_library.rs`, o mesmo no computador e no
Orbit Server.

| O celular manda | O host responde |
| --- | --- |
| `list_library` | `library`: itens, lugares onde cabe um novo, arquivos com erro |
| `read_library_item` (`id`, `file` opcional) | `library_text` com o texto e a `revision` |
| `save_library_item` (`id`, `file`, `content`, `revision`) | `library_done`, `library_text` e `library` |
| `create_library_item` (`place`, `name`, `description`) | `library_done` com o `id` novo e `library` |
| `delete_library_item` (`id`) | `library_done` e `library` |

- **Nenhum caminho vem do celular.** Ele devolve o `id` da lista, e o host lê as pastas de novo para
  achar o item. O `id` muda se o item muda de lugar ou vira atalho.
- **Atalhos para fora** do projeto (ou da pasta do usuário) não são lidos nem gravados. Apagar um
  atalho tira só o atalho.
- **Nada é gravado por cima**: `save_library_item` leva a `revision` do texto lido, e o host recusa
  (`changed`) se o arquivo mudou. Também recusa se o arquivo está aberto no computador com
  alterações não salvas (`unsaved`). O fim de linha e as permissões do arquivo ficam.
- **Apagar vai para a lixeira** do sistema. Sem lixeira, nada é apagado (`trash`).
- **MCP e hooks** só aparecem, sem os valores de senhas e chaves.
- **Convidados** (link de uma aba) recebem `read_only` em todas estas mensagens. No Orbit Server, o
  que muda fica no log de acessos.

### Conversas antigas pelo celular

Como usar está em `docs/CONVERSATIONS.md`. O host anuncia a capability `conversations`; sem ela, o
botão não aparece. O código do host está em `orbit-core/src/remote_conversations.rs`, o mesmo no
computador e no Orbit Server.

| O celular manda | O host responde |
| --- | --- |
| `list_conversations` (`query`, `everywhere`) | `conversations`: até 100, das mais novas para as mais antigas |
| `resume_conversation` (`id`, `skip_permissions` no servidor) | `workspaces` e `session_started`, ou `conversation_refused` com o motivo |

- **Nem caminho nem id da CLI vêm do celular.** Ele devolve o `id` da lista, e o host relê os
  arquivos para achar a conversa. O `id` muda se a conversa muda de pasta.
- **No Orbit Server** só entram as conversas das pastas dos projetos e de `allowed_roots`, e cada
  retomada fica no log de acessos.
- **Uma busca nova para a anterior** do mesmo aparelho, e `partial` diz que a leitura dos textos
  parou por tempo.
- **Convidados** (link de uma aba) recebem `read_only` nas duas mensagens.

### Modelo e worktree ao abrir um agente

O host anuncia a capability `agent_options`; sem ela, o formulário do celular fica como era.

| O celular manda | O host responde |
| --- | --- |
| `list_agent_options` | `agent_options`: os agentes instalados, os modelos de cada um, o modelo padrão e `worktree` |
| `start_agent` com `model` e `isolate` | `workspaces` e `session_started`, ou `error` |

- **O host confere tudo de novo.** Um modelo fora da lista dele é recusado (`model_unavailable`) e
  nada abre. A lista tem o catálogo, os modelos que outras abas já usam e, no Claude, os de
  Configurações > Agentes.
- **`isolate` só diz sim ou não.** O nome da branch, a pasta, os arquivos copiados e o comando de
  preparo são os do computador (`docs/WORKTREES.md`). Se o git falha, o agente não abre
  (`worktree_failed`).
- **`worktree`** é `true` num projeto com git, `false` sem, e não vem do Orbit Server, que não cria
  worktrees e recusa `isolate`.
- **Convidados** (link de uma aba) recebem `read_only` nas duas mensagens.

### Tela larga (desktop no navegador)

A partir de 900px de largura o PWA troca o layout de celular por um layout de desktop: barra lateral com projetos e sessões, abas no topo e terminal xterm.js interativo (`vendor/xterm.mjs` + `vendor/addon-fit.mjs`, carregados só nesse modo). O tamanho do terminal é enviado com `resize` quando o host anuncia a capability `resize` (Orbit Server); com o desktop o terminal segue o tamanho da aba do computador. O computador anuncia `close_session`: a aba fecha e pode ser reaberta com Ctrl+Shift+T. Ações v2 (`open_shell`, `close_session`, `create_workspace`, `skip_permissions`, `access_log`) só aparecem quando o host anuncia a capability correspondente. Atalhos: Alt+T novo terminal, Alt+W fechar, Alt+[ / Alt+] trocar de aba, Alt+K ir para sessão.

A trava local (Ajustes) é só uma proteção de conveniência deste navegador: a identidade continua no IndexedDB e quem controla o relay controla o código do PWA (ver `docs/SERVER.md`).

### Arquivos

`remote.json` no diretório de configuração do Orbit (o mesmo de `config.toml`):
identidade do desktop (chave privada), dispositivos pareados, para onde mandar os
avisos de cada celular e a preferência `push_notifications`.

## Limites e o que não é persistido

- O relay guarda tudo só em memória: códigos pendentes, conexões e a lista de
  dispositivos autorizados que o desktop envia ao conectar. Reiniciar o relay não
  perde pareamentos (o desktop reenvia a lista), apenas derruba conexões.
- Ofertas de pareamento e seus segredos vivem só na memória do processo do
  desktop; fechar o Orbit ou perder a conexão invalida o QR exibido.
- Sessões E2EE são efêmeras (novas chaves a cada conexão). Nenhuma mensagem é
  armazenada para entrega posterior.
- Uma instância de relay por domínio (sem cluster/estado compartilhado).

## Troubleshooting

- **Fica em "Conectando"/"Erro: Relay inacessível"**: teste
  `curl https://SEU-RELAY/healthz`; confira DNS, certificado e se o proxy repassa
  `Upgrade`/`Connection` (nginx acima).
- **Conecta e cai a cada ~60s**: timeout de proxy menor que o ping do relay;
  aumente `proxy_read_timeout`/idle timeout.
- **QR abre `http://localhost:8787`**: `ORBIT_RELAY_PUBLIC_URL` não foi definido.
- **Celular recebe `pair_rejected`**: QR expirado/cancelado, escaneado duas vezes,
  ou URL sem o parâmetro `ps` (copiada parcialmente). Gere um novo QR.
- **`pair_code_expired` / `pair_too_many_attempts`**: gere um novo código.
- **`max_devices_reached`**: aumente `ORBIT_RELAY_MAX_DEVICES` ou revogue aparelhos.
- **Perdi o computador / suspeita de vazamento**: revogue todos os dispositivos e
  apague `remote.json` (gera nova identidade; pareie de novo).

## Pendências

- TLS nativo opcional no relay: hoje ele escuta HTTP/WebSocket puro e espera um
  proxy reverso terminando o TLS na frente (`crates/orbit-relay/src/config.rs`).
- Métricas no relay: a única rota de observação é `/healthz`
  (`crates/orbit-relay/src/server.rs`); não há endpoint de métricas.
