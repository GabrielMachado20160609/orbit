# Orbit Server (`orbit-server`)

O **Orbit Server** é um binário Linux sem interface gráfica que mantém seus terminais e
agentes de IA (Claude Code, Codex, Antigravity, Gemini) ligados 24 horas e acessíveis pelo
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
- **Chaves protegidas (`0600`):** `identity.json` e `devices.json` são criados com permissão
  `0600` e o servidor recusa iniciar se estiverem mais abertos.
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

[[workspace]]
name = "orbit"
path = "/home/orbit/projects/orbit"
```

```bash
sudo chown root:orbit /etc/orbit-server/config.toml
sudo chmod 0640 /etc/orbit-server/config.toml
```

### 4. Login dos agentes como usuário `orbit`

Os agentes rodam como o usuário `orbit`, sem tela (login via link/conta ou API):

```bash
sudo -iu orbit
claude login   # abre URL para autenticar no navegador do seu PC
codex login
agy auth login
exit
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

## Comandos de operação local

Rode sempre como o usuário `orbit` (apontando para o socket gerenciado pelo systemd):

```bash
# Gerar QR code (blocos Unicode) e link de pareamento para celular, navegador ou desktop
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server pair

# Ver status geral
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server status

# Listar aparelhos pareados (online/offline)
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server devices

# Revogar um aparelho na hora (derruba conexão e apaga inscrição de push)
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server revoke <device_id>

# Ver log de acessos
sudo -u orbit ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server log --lines 50
```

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

## Imagem Docker opcional

Se preferir rodar em container, há um `apps/orbit-server/Dockerfile`. Lembre que o container
precisa ter instaladas (ou montadas) as ferramentas de cada projeto (`git`, `node`, `cargo`,
CLIs dos agentes) e um volume persistente em `/home/orbit/.local/state/orbit-server`.
