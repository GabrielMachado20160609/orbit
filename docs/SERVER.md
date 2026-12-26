# Orbit Server (`orbit-server`)

O **Orbit Server** é um binário Linux sem interface gráfica que mantém seus terminais e
agentes de IA (Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode, Qwen Code) ligados 24 horas e acessíveis pelo
**app desktop**, pelo **navegador (PWA tela larga)** e pelo **celular**, usando o mesmo
`orbit-relay` cifrado de ponta a ponta.

## Modelo de segurança

- **Zero portas abertas:** o `orbit-server` faz apenas conexões de saída (`wss://`) para o
  `orbit-relay`. Nenhum listener TCP é aberto.
- **Pareamento somente local:** QR code e link de pareamento só podem ser gerados rodando
  `orbit-server pair` na própria máquina (via socket Unix `0600` acessível apenas pelo mesmo
  usuário). Nenhuma mensagem remota cria pareamento.
- **Nunca como root:** o binário recusa iniciar com `UID == 0`. Crie um usuário dedicado
  (`orbit`) **fora do grupo `docker`** (na Oracle Cloud, o Coolify controla o Docker da
  máquina).
- **Chaves protegidas (`0600`):** `identity.json`, `devices.json` e `push.json` são criados com permissão
  `0600` e o servidor recusa iniciar se estiverem mais abertos. A fila de pedidos
  (`agent_queue.json`) também é gravada com `0600`.
- **Caminhos confinados:** `CreateWorkspace`, arquivos e notas resolvem symlinks com
  `canonicalize` e rejeitam qualquer caminho fora de `allowed_roots` / do workspace / do vault.
- **Registro de acessos:** `access.log` registra pareamento, revogação, conexões e abertura/
  fechamento de sessões — **nunca** grava conteúdo de terminal.
- **Confiança no relay:** o PWA (HTML/JS) é servido pelo `orbit-relay`. Quem controlar o
  relay pode trocar o JavaScript servido ao navegador. Por isso, **use sempre o seu próprio
  `orbit-relay`** mantido atualizado e sob HTTPS.

## Instalação na Oracle Cloud (Always Free ARM — Ampere)

A máquina Always Free (2 OCPU, 12 GB RAM) pode rodar o `orbit-server` ao lado do Coolify
(onde o `orbit-relay` já roda sem nenhuma alteração).

O script [`packaging/install-server.sh`](../packaging/install-server.sh) automatiza os
passos 1, 2, 3 (config de exemplo, sem sobrescrever um existente) e 5 (instala a unidade,
sem iniciar o serviço): detecta `arm64`/`x86_64`, baixa o binário da release, confere
`SHA256SUMS` e a assinatura `SHA256SUMS.asc` com [`release-key.asc`](release-key.asc) e
para se algo não conferir. Pode rodar duas vezes sem quebrar.

```bash
sudo bash packaging/install-server.sh          # release mais recente
sudo bash packaging/install-server.sh 0.89.0   # ou uma versão específica
```

Depois dele, siga o passo 4 (login dos agentes) e inicie o serviço como no passo 5.
Os passos manuais abaixo fazem a mesma coisa, um por um.

### 1. Criar o usuário `orbit` (fora do grupo `docker`)

```bash
sudo useradd -m -s /bin/bash orbit
sudo mkdir -p /etc/orbit-server /home/orbit/projects
sudo chown orbit:orbit /home/orbit/projects
# Confirme que `orbit` NAO esta no grupo docker:
id orbit
```

### 2. Instalar o binário (`aarch64` na Oracle ARM ou `x86_64`)

Baixe o asset da release no GitHub (`orbit-server-linux-arm64` ou `orbit-server-linux-x86_64`),
confira o `SHA256SUMS.asc` e instale em `/usr/local/bin/orbit-server`:

```bash
sudo install -m 0755 orbit-server-linux-arm64 /usr/local/bin/orbit-server
orbit-server --version
```

### 3. Configurar `/etc/orbit-server/config.toml`

```toml
relay_url = "https://seu-relay.exemplo.com"
server_name = "Oracle ARM"
allowed_roots = ["/home/orbit/projects"]
# Opcional: omita ou deixe 0 para sem limite artificial de sessões
# max_sessions = 0
# default_shell = "/bin/bash"
# Opcional: a fila de pedidos segue sozinha depois que o servidor reinicia (padrão: volta pausada)
# resume_queue_after_restart = true

[[workspace]]
name = "orbit"
path = "/home/orbit/projects/orbit"
```

```bash
sudo chown root:orbit /etc/orbit-server/config.toml
sudo chmod 0640 /etc/orbit-server/config.toml
```

Antes de iniciar o serviço, valide o arquivo sem subir o servidor (não abre socket, não
conecta no relay e não cria pasta nenhuma):

```bash
sudo -u orbit orbit-server check-config --config /etc/orbit-server/config.toml
# sem --config, vale $ORBIT_SERVER_CONFIG ou ~/.config/orbit-server/config.toml
```

Ele reaproveita o mesmo parser e a mesma validação do `run` e ainda confere o que só dá
para pegar antes de subir: chave desconhecida ou com typo (ex.: `allowed_root`, que o
servidor ignoraria em silêncio), cada `allowed_roots` existindo como diretório de caminho
absoluto e os caminhos de `[[workspace]]`/`vaults`. Todos os problemas aparecem de uma
vez, cada um dizendo o que corrigir, sem ecoar valores do arquivo (a `relay_url` do resumo
vai sem userinfo, query ou fragmento). Código de saída: `0` válido (avisos, como
`allowed_roots` vazio ou workspace ainda inexistente, não reprovam), `1` inválido e `2`
erro de uso — dá para usar em script de instalação. Ele não testa se o relay responde nem
confere o diretório de estado/chaves; isso continua sendo papel do `run`/`status`.

### 4. Login dos agentes como usuário `orbit`

Os agentes rodam como o usuário `orbit`, sem tela (login via link/conta ou API):

```bash
sudo -iu orbit
export CLAUDE_CONFIG_DIR=$HOME/.claude   # a mesma pasta do serviço (passo 5)
claude login   # abre URL para autenticar no navegador do seu PC
codex login
agy auth login
exit
```

O serviço só grava em `~/.claude`, não em `~/.claude.json`. Sem o `CLAUDE_CONFIG_DIR`, o Claude Code
pergunta se confia na pasta toda vez que abre, e a fila de pedidos espera essa resposta. Se você já
tinha feito o login sem ele, copie o arquivo uma vez:

```bash
sudo -u orbit cp -n /home/orbit/.claude.json /home/orbit/.claude/.claude.json
```

### 5. Instalar e iniciar o serviço `systemd`

Copie [`packaging/orbit-server.service`](../packaging/orbit-server.service), ajuste
`ReadWritePaths=` se tiver outras pastas de projetos e ative:

```bash
sudo cp packaging/orbit-server.service /etc/systemd/system/orbit-server.service
sudo systemctl daemon-reload
sudo systemctl enable --now orbit-server
sudo systemctl status orbit-server
```

A unidade já aplica `NoNewPrivileges=yes`, `ProtectSystem=strict`, `ProtectHome=read-only`,
`PrivateTmp=yes`, `StateDirectory=orbit-server` (`0700`), `RuntimeDirectory=orbit-server`
(`0700`) e `MemoryHigh=5G` / `MemoryMax=6G` para que agentes pesados não derrubem o Coolify.

## Atualizar um servidor já instalado

Faça com os agentes parados: o reinício fecha os terminais. As abas voltam, e o Claude Code retoma a
conversa, mas o que um agente fazia na hora para no meio. Publique antes o `orbit-relay` da mesma
versão, porque é ele que entrega o app do celular.

```bash
# 1. Guarde a versão de agora, para poder voltar
sudo cp -p /usr/local/bin/orbit-server /usr/local/bin/orbit-server.anterior

# 2. Troque o binário (orbit-server-linux-x86_64 numa máquina x86)
sudo install -m 0755 orbit-server-linux-arm64 /usr/local/bin/orbit-server

# 3. Só ao vir de uma versão até a 0.84.0: a pasta de configuração do Claude Code
sudo -u orbit cp -n /home/orbit/.claude.json /home/orbit/.claude/.claude.json
sudo mkdir -p /etc/systemd/system/orbit-server.service.d
printf '[Service]\nEnvironment=CLAUDE_CONFIG_DIR=/home/orbit/.claude\n' \
  | sudo tee /etc/systemd/system/orbit-server.service.d/claude.conf

# 4. Reinicie e confira
sudo systemctl daemon-reload
sudo systemctl restart orbit-server
sleep 5
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server status
```

O passo 3 junta a linha nova ao serviço sem mexer no arquivo que você ajustou no passo 5 da
instalação. Os aparelhos pareados continuam valendo.

**Para voltar atrás:**

```bash
sudo install -m 0755 /usr/local/bin/orbit-server.anterior /usr/local/bin/orbit-server
sudo rm -f /etc/systemd/system/orbit-server.service.d/claude.conf
sudo systemctl daemon-reload
sudo systemctl restart orbit-server
```

Uma versão sem a fila ignora o `agent_queue.json` e a opção `resume_queue_after_restart`. Os pedidos
ficam guardados e reaparecem quando você atualizar de novo.

## Comandos de operação local

Rode sempre como o usuário `orbit` (apontando para o socket gerenciado pelo systemd):

```bash
# Gerar QR code (blocos Unicode) e link de pareamento para celular, navegador ou desktop
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server pair

# Ver status geral
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server status

# Listar aparelhos pareados (online/offline)
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server devices

# Revogar um aparelho na hora (derruba conexão, apaga inscrição de push e pausa a fila de pedidos)
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server revoke <device_id>

# Ver log de acessos
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server log --lines 50

# Seguir o log de acessos ao vivo (Ctrl-C para sair)
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server log --lines 50 --follow

# Validar o config.toml sem iniciar nem reiniciar o servidor (exit 0/1/2)
sudo -u orbit orbit-server check-config --config /etc/orbit-server/config.toml
```

`orbit-server --help` lista os comandos e `orbit-server <comando> --help`
(ou `orbit-server help <comando>`) mostra o uso e as opções de um comando
— inclusive `status`, `check-config` e `log` — sem executá-lo, saindo com
código 0. Comando desconhecido é erro de uso (código 2), como argumento
desconhecido de `status`, `check-config` e `log`.

O `orbit-server log` mostra as últimas linhas do log de acessos
(`access.log`, padrão 50, máximo 500; `--lines 0` mostra nenhuma). Com
`--follow` (ou `-f`), depois dessas linhas ele segue imprimindo as novas
conforme acontecem — pareamento, conexão, abertura de sessão — pelo socket
de controle, sem precisar saber onde fica o diretório de estado. Ctrl-C sai
limpo; se o servidor parar, o comando termina depois da última linha.
Rotação ou truncamento do `access.log` durante o acompanhamento são
tratados (a leitura recomeça no arquivo novo). Argumento desconhecido ou
`--lines` sem número é erro de uso (exit 2). Este é o log de **acessos**;
as mensagens do próprio serviço (conexão com o relay, avisos) ficam no
journal do systemd: `sudo journalctl -u orbit-server -f`.

Para scripts, `orbit-server status --json` emite um único objeto JSON
(`schema_version: 1`) com os mesmos dados do status em texto — `server_name`,
`relay_url` (sem userinfo, query ou fragmento), `desktop_id`,
`connected_to_relay`, `workspaces`, `sessions`, `connected_devices`,
`queue_waiting`, `queue_pause` (`null` quando a fila não está pausada) e
`uptime_secs` — sem chaves, tokens ou código de pareamento. Se o servidor não
responder, o stdout traz `{"schema_version": 1, "error": "..."}` e o processo
sai com código diferente de zero.

## Deixar pedidos para os agentes

O celular e o navegador mostram a fila de pedidos do servidor na tela do projeto. Abra um agente,
escreva o que vem depois e desligue o computador: cada pedido sai quando o agente termina o
anterior. As regras, as pausas e o limite de uso estão em [QUEUE.md](QUEUE.md).

A fila espera uma resposta sua quando o agente pede permissão. O aviso chega ao celular, e dá para
responder por ele.

## Skills e agentes

O celular mostra e muda as skills, os agentes e as instruções dos projetos e do usuário `orbit`
([LIBRARY.md](LIBRARY.md)). Cada mudança fica no log de acessos.

- As pastas de `ReadWritePaths=` são as únicas em que dá para criar. A unidade nova inclui
  `~/.agents`: quem instalou antes precisa atualizar a unidade.
- O que é apagado vai para a lixeira da pasta gravável, como
  `/home/orbit/projects/.Trash-<uid>/files`. Esvazie de vez em quando.

## Conversas antigas

O celular lista as conversas dos agentes do usuário `orbit`, também as que começaram fora do Orbit, e
continua a escolhida numa sessão nova ([CONVERSATIONS.md](CONVERSATIONS.md)). Só aparecem as das pastas
dos projetos e de `allowed_roots`. Cada retomada fica no log de acessos.

## Modelo do agente

Ao abrir um agente, o celular escolhe entre os modelos que o servidor oferece. A escolha fica no log
de acessos e vale também depois de o servidor reiniciar. Worktrees só existem no Orbit do computador.

## Usar o servidor no app desktop

No Orbit desktop, abra **Configurações › Remoto › Servidores**, cole o link gerado por
`orbit-server pair` e clique em **Adicionar**. O desktop pareia como mais um aparelho
(aparece em `orbit-server devices` como `Orbit Desktop`) e pode ficar ligado a vários
servidores ao mesmo tempo.

- A identidade do desktop e a lista de servidores ficam em `servers.json`, na pasta de
  configuração do Orbit, com permissão `0600` (o app aperta de volta se encontrar o
  arquivo legível por outros).
- Cada servidor reconecta sozinho (1, 2, 4… até 30 s). Se o servidor revogar o desktop
  (`orbit-server revoke`), o app para de tentar e mostra *Acesso revogado*.
- Os projetos do servidor aparecem na barra lateral com ícone de nuvem e o nome do
  servidor.
- Clique numa sessão do servidor para abri-la numa aba remota (mesmo terminal do Orbit);
  o `+` ao lado do projeto abre um shell novo no servidor. Fechar a aba só fecha a vista
  no desktop; *Encerrar no servidor* termina a sessão lá. Links de arquivos, explorador e
  ações de bloco agem neste computador e ficam desativados nas abas remotas.

## Cópia de segurança (backup)

Guarde com segurança (fora da máquina, criptografado):

- `/etc/orbit-server/config.toml`
- `/var/lib/orbit-server/identity.json` (chave X25519 do servidor; sem ela todos os aparelhos
  precisam parear de novo)
- `/var/lib/orbit-server/devices.json`
- `/var/lib/orbit-server/push.json` (para onde mandar os avisos de cada celular)
- `/var/lib/orbit-server/agent_queue.json` (pedidos que esperam na fila; o texto deles está aqui)

## Desinstalar

O script [`packaging/uninstall-server.sh`](../packaging/uninstall-server.sh) para e
desabilita o serviço e remove a unidade systemd e o binário (inclusive o
`orbit-server.anterior` de rollback), pedindo confirmação antes:

```bash
sudo bash packaging/uninstall-server.sh            # mantém config e estado
sudo bash packaging/uninstall-server.sh --dry-run  # só mostra o plano
```

A configuração (`/etc/orbit-server`) e o estado (`/var/lib/orbit-server`) só são apagados
com `--purge`, que pede para digitar `APAGAR` (ou `--purge --yes`, sem pergunta): sem a
identidade apagada ali, todos os aparelhos precisam parear de novo numa reinstalação.
O script pode rodar duas vezes sem quebrar e nunca apaga o usuário `orbit`, o
`/home/orbit`, os projetos nem os logins dos agentes — se quiser removê-los também,
faça manualmente depois de conferir o que há na pasta.

## Imagem Docker opcional

Se preferir rodar em container, há um `apps/orbit-server/Dockerfile`. Lembre que o container
precisa ter instaladas (ou montadas) as ferramentas de cada projeto (`git`, `node`, `cargo`,
CLIs dos agentes) e um volume persistente em `/home/orbit/.local/state/orbit-server`.

## Problemas comuns

As mensagens entre aspas abaixo são copiadas do código do `orbit-server` e do
`orbit-relay` (algumas saem sem acento mesmo, é assim no binário). Para ver o que o
serviço está dizendo:

```bash
sudo systemctl status orbit-server
sudo journalctl -u orbit-server -n 100 --no-pager
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server status
```

### Não conecta no relay (`status` mostra "reconectando")

No `orbit-server status`, a linha do relay mostra o estado atual, por exemplo
`Relay:        https://seu-relay.exemplo.com (reconectando)` — quando está tudo bem,
mostra `(conectado)`. Enquanto não conecta, o journal repete o aviso
"falha ao conectar no relay; tentando novamente", com o erro (`err`) e a espera
(`wait_secs`): ele tenta de novo sozinho, com espera de 1, 2, 4… até no máximo 30
segundos entre tentativas. O servidor não cai por isso: os terminais continuam
rodando, só o acesso remoto fica fora até a conexão voltar (aí o journal registra
"conectado ao orbit-relay"). Se uma conexão que estava de pé cai, aparece
"conexao com relay encerrada; agendando reconexao" e o mesmo ciclo recomeça.

Confira, nesta ordem:

1. **`relay_url` no `/etc/orbit-server/config.toml`.** Sem ela, o servidor nem sobe:
   "Defina `relay_url` no config.toml do orbit-server." Com esquema errado, também
   recusa: "relay_url deve usar https:// ou wss:// (http:// apenas em localhost)."
2. **O relay está de pé e alcançável da máquina do servidor.** O `orbit-server` só
   faz conexão de saída (`wss://`) para o relay; teste da própria máquina, por
   exemplo `curl -I https://seu-relay.exemplo.com`, e leia o `err` do aviso no
   journal — DNS, certificado TLS vencido e firewall de saída aparecem ali.
3. **Versões compatíveis.** Atualize o relay antes do servidor, como no passo de
   atualização acima.

Enquanto estiver "reconectando", o `orbit-server pair` também falha, com
"Servidor ainda nao esta conectado ao relay." — resolva a conexão primeiro e só
depois gere o pareamento.

### Pareamento expirado ou código recusado

O código de pareamento é de uso único e vale pouco tempo: por padrão, 5 minutos
(300 segundos; no relay, `ORBIT_RELAY_PAIR_TTL_SECS` muda isso). O
`orbit-server pair` imprime a validade na linha `Expira: ...`. Passado o prazo, o
relay recusa com o código de erro `pair_code_expired` ("pairing code expired").
Os outros recusos do mesmo tipo são:

- `invalid_pair_code` — "invalid pairing code" (código errado) ou
  "pairing code already used" (esse QR/link já foi usado uma vez);
- `pair_too_many_attempts` — "pairing code locked after too many failed attempts":
  depois de 5 tentativas erradas (padrão do relay), o código trava de vez.

Em todos os casos a saída é a mesma: gere um código novo com `orbit-server pair`
na máquina do servidor e use o QR/link novo — não adianta insistir no antigo.
Se o próprio `pair` falhar com "Nao foi possivel conectar em
/run/orbit-server/orbit-server.sock (...). O `orbit-server run` esta rodando?",
o problema é anterior ao pareamento: o serviço está parado, ou você rodou como
outro usuário/sem o `ORBIT_SERVER_SOCKET` do systemd (veja "Comandos de operação
local" acima).

### Permissão insegura no arquivo de identidade (e nos outros segredos)

Se `identity.json`, `devices.json` ou `push.json` estiverem legíveis por grupo ou
outros, o servidor recusa iniciar, com uma mensagem no formato:

```text
Permissao insegura (0644) em /var/lib/orbit-server/identity.json. Exigido 0600 (`chmod 600 /var/lib/orbit-server/identity.json`).
```

Isso costuma acontecer depois de restaurar um backup ou copiar os arquivos com
`cp` sem preservar as permissões. A correção é a que a própria mensagem sugere,
feita com o serviço parado e garantindo que o dono continue sendo o usuário
`orbit`:

```bash
sudo systemctl stop orbit-server
sudo chown orbit:orbit /var/lib/orbit-server/identity.json
sudo chmod 600 /var/lib/orbit-server/identity.json
sudo systemctl start orbit-server
```

Repita para `devices.json` e `push.json` se a mensagem apontar para eles. Não
apague o `identity.json` para "resolver": sem ele, todos os aparelhos precisam
parear de novo (veja "Cópia de segurança" acima).

### Rodando como root

O binário recusa iniciar como root, antes de qualquer outra coisa:

```text
Recusado: orbit-server nao pode rodar como root (UID 0). Use um usuario dedicado (ex.: `orbit`) fora do grupo docker.
```

Não há opção para desligar essa recusa. Se ela aparecer no journal, a unidade do
systemd está sem `User=orbit` (ou você chamou `orbit-server run` direto no shell
do root). Volte à unidade de `packaging/orbit-server.service`, com o usuário
dedicado `orbit` fora do grupo `docker`, como no passo 1 da instalação.
