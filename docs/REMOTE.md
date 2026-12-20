# Orbit Remote

Orbit Remote permite acompanhar e (na Fase B) controlar o Orbit do desktop pelo
celular, sem abrir portas no computador e sem que o servidor intermediário consiga
ler o conteúdo das mensagens.

Status: **Fase B** — PWA mobile pareável, criptografia no navegador,
reconexão automática, computadores salvos, sessões/terminal/aprovações, início
de agente, grafo do Orquestrador e Web Push/VAPID. O que falta está em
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
| `RUST_LOG` | `orbit_relay=info` | Nível de log (`tracing`). |

Fixos no código: 5 tentativas por código, ping a cada 30s, timeout de 60s sem
resposta, handshake de 15s, até 1024 códigos pendentes no relay.

## Notificações push (Web Push / VAPID)

O PWA instalado pode receber um aviso no celular quando um agente remoto passa
a aguardar input/aprovação ou termina, mesmo com o app fechado.

**Privacidade.** O push é enviado sem corpo (`Content-Length: 0`, `TTL: 0`,
`Urgency: normal`): o serviço de push (FCM, Mozilla, Apple) e o relay não veem
conteúdo do terminal, nome de sessão nem status. O service worker mostra sempre
o mesmo texto genérico ("Uma sessão do seu desktop precisa de você") com a tag
`orbit-remote`, que substitui a notificação anterior. A única informação
transmitida é o instante do aviso.

**Fluxo.** O desktop detecta a transição de status e envia `notify_push` ao relay
(só para dispositivos pareados, com a preferência ligada); o relay assina um JWT
VAPID (ES256, `aud` = origem do endpoint, validade de 12h) e faz um `POST` vazio
em cada inscrição do aparelho. 404/410 removem a inscrição. Há no máximo 1 push
por aparelho a cada 5 s no relay.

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
- Inscrições ficam **só em memória** no relay (ele é stateless por design; nada
  em disco). Ao reiniciar o relay, o app se reinscreve sozinho na próxima vez
  que abrir e conectar; até lá não há push para aquele aparelho.
- Revogar um dispositivo remove a inscrição dele. Fechar o app **não** remove.
- O relay recusa endpoints que não sejam `https://` e hosts internos
  (localhost, IPs privados/loopback), e não segue redirecionamentos.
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

### Tela larga (desktop no navegador)

A partir de 900px de largura o PWA troca o layout de celular por um layout de desktop: barra lateral com projetos e sessões, abas no topo e terminal xterm.js interativo (`vendor/xterm.mjs` + `vendor/addon-fit.mjs`, carregados só nesse modo). O tamanho do terminal é enviado com `resize` quando o host anuncia a capability `resize` (Orbit Server); com o desktop (v1) o terminal segue o tamanho da aba do computador. Ações v2 (`open_shell`, `close_session`, `create_workspace`, `skip_permissions`, `access_log`) só aparecem quando o host anuncia a capability correspondente. Atalhos: Alt+T novo terminal, Alt+W fechar, Alt+[ / Alt+] trocar de aba, Alt+K ir para sessão.

A trava local (Ajustes) é só uma proteção de conveniência deste navegador: a identidade continua no IndexedDB e quem controla o relay controla o código do PWA (ver `docs/SERVER.md`).

### Arquivos

`remote.json` no diretório de configuração do Orbit (o mesmo de `config.toml`):
identidade do desktop (chave privada), dispositivos pareados e a preferência
`push_notifications`.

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

- Persistência opcional das inscrições push (hoje só em memória).
- TLS nativo opcional no relay e métricas.
