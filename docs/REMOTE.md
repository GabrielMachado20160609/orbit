# Orbit Remote

Orbit Remote lets you follow and control the desktop Orbit from your phone, without
opening ports on the computer and without the intermediate server being able to read
the content of the messages.

Status: pairable mobile PWA, encryption in the browser, automatic reconnection,
saved computers, sessions/terminal/approvals, starting an agent (with model and
worktree choice), the Orchestrator graph and Web Push/VAPID, today sent directly by
the computer, without going through the relay. Later additions: agent requests in
full, the conversation with the agent as messages, a terminal at phone size, photos
and files from the phone, the request queue, worktrees, skills and agents, past
conversations, sharing a tab by read-only link, a wide screen in the browser and
Portuguese or English. Protocol features only appear when the host announces the
matching capability (`crates/orbit-core/src/remote.rs`, `capabilities` module).
What is missing is in [Pending work](#pending-work).

## Architecture

```text
 Orbit desktop ──(WSS, outbound)──►  orbit-relay  ◄──(WSS)── phone (browser/app)
      │                                  │                        │
      └──────── E2EE: X25519 + HKDF-SHA256 + ChaCha20-Poly1305 ───┘
```

- **The desktop only makes outbound connections** (`/ws/desktop`). Nothing is exposed on
  the computer; it works behind NAT or a corporate firewall that allows HTTPS.
- **The relay (`crates/orbit-relay`) only forwards encrypted envelopes.** It authenticates
  both ends by proof of possession of the static X25519 key, handles single-use pairing
  codes, limits and rate limiting, but never receives session keys or plaintext. State is
  100% in memory.
- **Client library (`crates/orbit-remote-client`)**: cryptography, wire protocol and the
  asynchronous handles `DesktopHandle` (used by the app) and `DeviceHandle` (used by the
  tests and by the future mobile UI).
- **Application protocol (`orbit_core::remote::RemoteMessage`, v2)**: versioned JSON
  (`Hello` with optional `capabilities`, `Ping/Pong`, `ListWorkspaces/Workspaces`,
  `Subscribe/Ack/TerminalOutput` with a credit window, `Input`, `Resize`, `OpenShell`/
  `SessionOpened`, `CloseSession`, `CreateWorkspace`, `AccessLog`, approvals,
  `StartAgent` with `skip_permissions`, files, Git, notes, usage/quotas and `Error`).
  v1 clients remain compatible; read-only guests receive `read_only`.
- **App (`apps/orbit/src/remote.rs` and `remote_settings.rs`)**: configuration, automatic
  reconnection, QR pairing, revocation and the status bar indicator; the app implements
  `orbit_host::remote::HostBackend` and delegates remote protocol dispatch
  (`orbit_host::remote::dispatch_or_passthrough` + `RemoteProtocolState`) and the live PTYs
  (`SessionHost`) to `crates/orbit-host` (no Iced or tokio), the base of `orbit-server`.
- **PWA (`crates/orbit-relay/web`)**: responsive mobile UI, pairing by URL/code, automatic
  reconnection, terminal, approvals and new agent; identity and paired desktops are kept in
  IndexedDB.

## Security model

Identities:

- Desktop and phone each have a static X25519 key. The public `id` is a hash of the public
  key. The desktop identity is generated the first time a relay is configured and is kept
  in `remote.json` (`0600` permissions on Linux/macOS).

Pairing (QR):

1. The desktop asks the relay for a code (`RequestPairing`). The relay returns an
   8-character code (single use, expires in `ORBIT_RELAY_PAIR_TTL_SECS`) and the base URL
   `https://relay/pair#v=1&code=XXXX-XXXX&dpk=<desktop public key>`.
2. The desktop checks that the URL contains **its own** public key and the same code,
   generates a random 32-byte `pairing_secret` locally and appends `&ps=<base64url>` to the
   fragment. **The secret is never sent to the relay**; it only exists in the desktop's
   memory and in the QR shown on screen.
3. The phone scans the QR, proves to the relay that it holds its static key and sends
   `pairing_proof = BLAKE3::keyed_hash(pairing_secret, domain || len(code) ||
   normalized code || desktop_pub || device_pub || device_ephemeral_pub)`.
4. The relay forwards the opaque `pairing_proof` to the desktop. The desktop only approves
   if the code matches a pending offer **of its own**, still valid, and if the proof matches
   (constant-time comparison). The offer is consumed on every attempt, expires together with
   the code and is discarded on cancel or disconnect.
5. Both ends derive the E2EE session from static + ephemeral DH; the phone validates the
   `desktop_id` against the `dpk` received out of band (QR).

Session: ChaCha20-Poly1305 with per-direction keys (HKDF), AAD bound to the session and a
monotonic counter (protection against replay and reordering).

### Threats considered

- **Malicious or compromised relay**: cannot read content (E2EE) and **cannot pair a device
  of its own**, because it does not know the `pairing_secret` (fixed in Phase A; before that
  the desktop approved any `PairRequest`). It can deny service, see metadata (IPs, times,
  sizes, public ids) and drop connections.
- **Someone who only sees the 8-character code** (over the shoulder, proxy log): without the
  QR secret the desktop rejects the pairing.
- **QR leak**: whoever photographs the QR while it is on screen can pair before you do.
  Mitigations: single use, short expiry, the *Cancel* button, the paired devices list shows
  name and date, and *Revoke* removes access immediately. Do not share the QR image.
- **URL fragment**: `#...` is not sent by the browser in HTTP requests, so `code`, `dpk` and
  `ps` do not appear in proxy/relay access logs when opening the `/pair` page. Avoid pasting
  the full URL into chats or URL shorteners.
- **`remote.json` file**: contains the desktop's private key. Whoever reads it can
  impersonate the desktop to already paired devices. Protect the system account; to "reset",
  delete the file (everyone will have to pair again).
- **Brute force of codes**: 32-symbol alphabet x 8 characters, attempt limit per code, rate
  limit per connection and now a mandatory HMAC proof.

## Deployment (reference environment)

Recommendation: run the relay in a container, listening only on `127.0.0.1:8787`, behind a
reverse proxy with HTTPS and WebSocket support. The examples below are **documentation**:
nothing was deployed.

### Docker image

```bash
# at the repository root
docker build -f crates/orbit-relay/Dockerfile -t orbit-relay:local .
docker run --rm -p 127.0.0.1:8787:8787 \
  -e ORBIT_RELAY_PUBLIC_URL=https://orbit-relay.example.com orbit-relay:local
```

Final image: `gcr.io/distroless/cc-debian12:nonroot` (non-root user, no shell), with a
built-in `HEALTHCHECK` (`orbit-relay --healthcheck`, which queries `/healthz`). There is an
example in `crates/orbit-relay/docker-compose.example.yml`.

Without Docker: `cargo build --release -p orbit-relay` and run the binary with
`ORBIT_RELAY_WEB_DIR` pointing at `crates/orbit-relay/web`. CI also produces static binaries
`orbit-relay-linux-x86_64` and `orbit-relay-linux-arm64` (musl) in the releases.

The web directory must be distributed whole. `ORBIT_RELAY_WEB_DIR` points at that root; `/`
and `/pair` serve `index.html`, while `/ws/device` remains WebSocket only. The service worker
caches only the static shell resources, without storing `/ws` traffic; the screen opens
offline after the first visit, but connecting to the desktop requires a reachable relay.

## PWA and browser cryptography

The installable shell uses `manifest.webmanifest`, 192/512 PNG icons and `sw.js`. The
X25519, SHA-256/HKDF, BLAKE3 and ChaCha20-Poly1305 algorithms are provided locally by the MIT
bundle `web/vendor/noble-crypto.js`; Inter and JetBrains Mono are also served locally from
`web/fonts/`. No cryptographic library or font is loaded from a CDN. The pairing secret stays
in the QR fragment, and the browser removes it from the address bar when opening `/pair`.
IndexedDB storage holds the device's X25519 identity and the public data/URLs of paired
desktops.

### Language

The app speaks Portuguese or English: it follows the browser language, and **Settings >
Language** fixes one of the two. Notifications come in the same language. Details in
`docs/I18N.md`.

### Reconnection and saved computers

- On opening, the app reconnects by itself to the last computer used (or to the only one
  saved). With several and no record of the last one, the start screen lists the computers to
  choose from.
- If the connection drops (phone slept, network change, relay restarted), the app retries with
  exponential backoff of 1s, 2s, 4s ... up to 30s, and retries right away when it comes back to
  the foreground or the network returns. The computer's row shows *Reconnecting…*. After a
  revocation the app stops trying.
- **Settings > Computers** lists the saved computers: **Connect** switches computer and
  **Forget** erases its data from this device (asks for confirmation). Forgetting does not
  revoke the device on the desktop; for that use **Revoke** in Settings > Remote.

### Device names

Names are local labels; the relay only knows the ids.

- On the desktop, **Rename** in Settings > Remote changes the name of a paired device (up to
  40 characters; Enter saves).
- On the phone, tapping a computer's name in **Settings > Computers** opens the rename field.
  The initial name is the relay address, which helps little when two computers use the same
  relay.

### Safety number

Each computer + phone pair has a 16-digit safety number (`1234-5678-9012-3456`), computed from
the two public keys. It appears in **Settings > Remote** on the desktop, below each paired
device, and in **Settings > Computers** on the phone. Tapping the number on the phone opens the
check: **It matches** marks the computer as verified on this device; **It doesn't match** tells
you to forget the computer and pair again, because different numbers indicate keys swapped
along the way. The check is optional and local: nothing is sent to the relay.

## Web client tests

The deterministic Rust unit test writes the parity vectors to
`crates/orbit-relay/web/tests/vectors.json`. Then run from the root:

```sh
cargo test -p orbit-remote-client generate_web_crypto_vectors
node --test crates/orbit-relay/web/tests/crypto.test.mjs \
  crates/orbit-relay/web/tests/push.test.mjs
```

The second command compares IDs, authentication/pairing proofs, session keys, nonce prefixes
and ciphertexts between Rust and JavaScript; it needs no npm dependencies.

The E2E starts a local mock relay/desktop and validates the encrypted flow in headless Chromium
on a 390x844 viewport:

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

Caddy issues the certificate and performs the WebSocket upgrade automatically.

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
        proxy_read_timeout 120s;   # > relay ping (30s)
        proxy_send_timeout 120s;
    }
}
```

### Coolify / Traefik style panels

Create an application from the repository using the Dockerfile
`crates/orbit-relay/Dockerfile` with the **context at the root**, internal port `8787`, an HTTPS
domain pointing to it and the variables below (mainly `ORBIT_RELAY_PUBLIC_URL` equal to the
public domain). Traefik forwards WebSocket without extra configuration; just check that idle
connection timeouts are above 60s. The image healthcheck already covers `/healthz`. A single
replica (in-memory state).

### Environment variables

| Variable | Default | Description |
| --- | --- | --- |
| `ORBIT_RELAY_BIND` | `0.0.0.0:8787` | Listen address/port (HTTP + WebSocket). |
| `ORBIT_RELAY_PUBLIC_URL` | `http://localhost:<port>` | Public HTTPS URL used to build the QR link. **Set it in production.** |
| `ORBIT_RELAY_WEB_DIR` | `./web` (`/app/web` in the image) | Static files served at `/` (mobile UI). |
| `ORBIT_RELAY_PAIR_TTL_SECS` | `300` | Validity of the pairing code. |
| `ORBIT_RELAY_MAX_FRAME` | `262144` | Maximum WebSocket frame size (bytes, minimum 1024). |
| `ORBIT_RELAY_RATE_PER_SEC` | `60` | Messages per second per connection (token bucket). |
| `ORBIT_RELAY_MAX_DEVICES` | `8` | Devices connected simultaneously per desktop. |
| `ORBIT_VAPID_PRIVATE_KEY` | ephemeral | 32-byte P-256 private scalar in base64url (no padding) for Web Push. If absent, the relay generates a key on each start and warns in the log. |
| `ORBIT_VAPID_SUBJECT` | `mailto:orbit-relay@localhost` | VAPID `sub` claim (`mailto:you@example.com` or an https URL). Some push services (Apple) require a real contact. |
| `ORBIT_RELAY_DISABLE_UPDATE_CHECK` | unset | Set to `1` to turn off the update check. The relay then never contacts GitHub, and versions show **Not checked**. |
| `ORBIT_RELAY_UPDATE_URL` | GitHub latest release of `cpracideli/orbit` | Address of the latest-release JSON (`tag_name`, `html_url`), for a mirror or a fork. |
| `RUST_LOG` | `orbit_relay=info` | Log level (`tracing`). |

Fixed in code: 5 attempts per code, ping every 30s, 60s timeout without a response, 15s
handshake, up to 1024 pending codes on the relay.

### Versions and updates

**Settings → Versions** in the web app lists Orbit Desktop, Orbit Server and Orbit
Relay, each as **Up to date**, **Update vX.Y.Z** (links to the release) or
**Unknown**. Nothing updates automatically on its own, without explicit owner
action, but a paired owner connected to a host that advertises `remote_update`
can start a verified remote self-update directly from **Settings → Versions**.
Read-only guest share sessions never see remote update controls and are blocked
by the host.

- Desktop and server send their version and capabilities inside the end-to-end
  encrypted `hello`, so the relay does not see them. Hosts that predate this
  show **Version not reported**. A host that is not connected shows the last
  version it reported.
- The relay asks GitHub for the latest release, at most once every 30 minutes
  (**Check** allows one request per minute, and also asks the connected host to
  run a direct update check), and serves it at `GET /api/version`. The phone
  never contacts GitHub for this, and the request carries only the relay version
  in its `User-Agent`. If GitHub cannot be reached, the last known answer is
  kept.
- Starting a remote update requires confirmation in the web app. If agents or
  commands are active, the owner must explicitly opt in to interrupt them. On
  Orbit Desktop, unsaved editor files always block the remote update until saved
  locally. Installs that cannot update themselves (`winget`, system packages,
  macOS, containers, or read-only server installs without the systemd helper)
  show the manual update command or documentation link instead.
- To opt out on a desktop or server host, set `ORBIT_NO_REMOTE_UPDATE=1` (turns
  off remote self-updates only) or `ORBIT_NO_UPDATE_CHECK=1` (turns off all
  GitHub release checks and remote updates). See [docs/SERVER.md](SERVER.md) for
  the Linux `orbit-server` systemd helper setup.

To update the relay, pull the new code or binary, then rebuild and restart it. The
web directory must come from the same version.

<a id="pedidos-dos-agentes"></a>

## Agent requests

When Claude Code asks for permission to use a tool, asks a question with options or wants a plan
approved, the request appears in four places at once: in the terminal dialog, on a card in the
corner of Orbit, in the status bar agent list and on the paired devices. The first answer counts,
wherever it comes from; elsewhere the request disappears.

- On the phone, the **Needs you** sheet shows the tab, the whole command, the excerpt that changes
  or the plan, with **Allow** and **Deny**, or the question's options. **Later** collapses the
  sheet into a notice, and the agent keeps waiting.
- When the request does not fit on screen (more than 6 thousand characters), it shows the
  beginning and tells you to see the rest in the tab, without **Allow**. In the computer's agent
  list, a multi-line command or an edit can also only be allowed after opening it.
- A click or tap right after the list changes does not count: the button may belong to another
  request.
- An old phone app, served by a relay not yet updated, does not receive requests: it would only
  show the first line of the command. The notice that the agent is waiting still arrives.
- A device that connects later receives the requests still waiting.
- Someone who joined through a sharing link neither sees nor answers requests.
- Approving a plan from here returns Claude to the mode where it asks before editing. Automatic
  mode is chosen in the terminal.
- Allow applies to that request. Permanent rules ("don't ask again") only in the terminal.

**How it works.** Orbit opens the Claude tab with three `http` hooks (`UserPromptSubmit`,
`PermissionRequest` and `Stop`) in `--settings`, without changing Claude's configuration files,
and listens on a random port of `127.0.0.1`. The access code goes through the tab's environment and
only serves to notify: whoever holds it cannot answer a request. The hooks you already use keep
applying. In the protocol, the computer sends `approval_request` and `approval_resolved`, and the
device replies with `approval_decision`, inside the encrypted channel.

**Limits.**

- Only for Claude Code tabs opened by Orbit, version 2.1.80 and later. Codex, Antigravity and Qwen
  Code keep showing that they are waiting for you, without the content of the request (Qwen Code
  supports hooks in `settings.json`, but does not accept temporary per-tab hooks on the command line
  without changing the user's configuration, so its state is still read from the screen).
- GitHub Copilot CLI (1.0.51 and later) reports when it starts, when it opens a permission request
  or a question and when it finishes, but the answer is only in the tab's terminal. Orbit loads
  the notices with `--plugin-dir`, from a per-tab folder in `copilot-hooks`, next to `config.toml`
  (on the server, in the state folder), and opens the tab with `COPILOT_HOOK_ALLOW_LOCALHOST=1`,
  which allows `http` hooks to the computer itself. With hooks turned off in Copilot, the state is
  read from the screen again.
- OpenCode (1.19.6 and later on line 1, 2.6.7 and later on line 2) reports the same as Copilot,
  and also when the request was answered; the answer is only in the tab's terminal. Orbit loads a
  read-only plugin, from the `opencode-plugin` folder next to `config.toml` (on the server, in the
  state folder), through the tab's `OPENCODE_CONFIG_CONTENT` variable, added to whatever you
  already have in it. On line 2 the tab opens with `--standalone`, because its background service
  is a single one for all tabs. On line 1 the plugin is only loaded after OpenCode has installed
  the plugin dependencies in `~/.config/opencode`, which it does by itself the first time it opens;
  until then the state is read from the screen. Stopping the agent with Esc mid-work produces no
  notice: the tab starts waiting for you after 10 seconds of silence.
- Questions from the phone accept the offered options; to write a different answer, open the tab.
- An organization can block hooks in Claude's managed settings. In that case Orbit goes back to
  guessing the state from the screen.
- To turn it off: Settings > Agents > Costs and usage > **Agent requests**
  (`follow_agent = false` in `[usage]`, in `config.toml`). It applies to new tabs, and also to the
  Copilot and OpenCode notices.

## Push notifications (Web Push / VAPID)

The installed PWA gets a notification on the phone when a remote agent starts needing you or
finishes, even with the app closed. The notification says why:

| When | Title | Body |
| --- | --- | --- |
| Asks for permission | "Claude asks for your permission" | project and what it wants to do |
| Asked a question | "Claude has a question" | project and the question |
| Built a plan | "Claude has a plan for you to approve" | project and the start of the plan |
| Finished | "Claude is done" | project and the start of the answer |
| Stopped, without saying why | "Codex is waiting for you" | project |
| The process exited | "Claude was closed" | project |

The first four depend on what the agent tells Orbit (see [Agent requests](#agent-requests)).
Claude Code reports all four; GitHub Copilot and OpenCode report permission, question and finish,
and the answer is in the tab's terminal. For the other agents Orbit only knows the screen stopped.
Tapping the notification opens the tab. A new notification from the same tab replaces the previous
one, and opening the tab clears its notification.

**Who sends it.** The computer itself (or `orbit-server`), directly to the browser's push service.
The phone creates its own VAPID key, subscribes and hands the address and keys to the computer over
the encrypted channel (`set_push`, `push` capability). The computer stores this on disk, so
restarting the relay loses nothing, and the notification goes out even with the relay down.

**Privacy.** The text is encrypted to the phone's browser (RFC 8291, `aes128gcm`): the push service
(Google, Mozilla, Apple) sees the device address, the time, the size, whether it is urgent and a
code identifying the tab (`Topic`). The relay sees nothing. The text shows on the lock screen
according to the phone's notification settings.

**Rules.** Only paired devices with the preference on; guests receive none. The same notification
is not repeated within 5 s for the same tab, except when the agent is stopped because of you. A
notification not delivered within 4 hours is discarded. 404/410 delete the subscription.

### Older versions

| Computer | Relay | How the notification arrives |
| --- | --- | --- |
| with `push` | new web app | directly, with the reason |
| without `push` | any | through the relay, generic text |
| with `push` | old web app | through the relay, generic text |

The browser only accepts one subscription at a time. Someone using the same phone with a new
computer and an old one gets notifications from the last one it connected to, until the old one is
updated.

On the old path the desktop sends `notify_push` to the relay, which makes a bodyless `POST` to each
subscription with its own VAPID key. The service worker shows "A session on your desktop needs
you". The keys below only serve this path.

### Generating the VAPID keys

A random 32-byte P-256 scalar in base64url is enough:

```sh
openssl rand -base64 32 | tr '+/' '-_' | tr -d '=\n'
# or, from a real EC key:
openssl ecparam -name prime256v1 -genkey -noout -outform DER \
  | tail -c +8 | head -c 32 | basenc --base64url -w0 | tr -d '='
```

Keep the value as a relay secret (`ORBIT_VAPID_PRIVATE_KEY`) and set `ORBIT_VAPID_SUBJECT`. The
public key (`applicationServerKey`) is derived and published at `GET /push/public-key`
(`{"public_key": "<uncompressed P-256 point, base64url>"}`). Without `ORBIT_VAPID_PRIVATE_KEY` the
relay uses an ephemeral key (`WARN` notice in the log): subscriptions stop working on every restart
and the device has to reopen the app to subscribe again. We never log the private key.

### Limitations

- **HTTPS required.** Service workers and Web Push only work on a secure origin (HTTPS);
  `http://localhost` is accepted for testing. On iPhone the PWA has to be installed on the Home
  Screen (iOS 16.4+).
- On the old path subscriptions are **only in memory** on the relay (nothing on disk). After a
  relay restart, the app subscribes again the next time it opens and connects; until then there is
  no push for that device.
- Revoking a device removes its subscription. Closing the app does **not**.
- The computer and the relay refuse endpoints that are not `https://` and internal hosts
  (localhost, private/loopback IPs), and do not follow redirects.
- Desktop preference: **Settings > Remote > Push notifications** (`push_notifications` in
  `remote.json`, on by default). On the phone, the **Turn on notifications** button asks for the
  browser's permission.

## Configuring in Orbit

1. Open **Settings** (`Ctrl+,`) and go to the **Remote** section.
2. Enter the relay URL (e.g. `https://orbit-relay.example.com`) and click **Apply** (or Enter).
   Empty = off (default).
3. The state appears next to the title: *Off*, *Connecting*, *Connected* or *Error* (with a short
   message). Reconnection is automatic with exponential backoff (1s, 2s, 4s ... up to 30s).
4. With a relay configured, the status bar shows a discreet **Remote** indicator with the number of
   connected devices (neutral when connected, warning color on error).

### Pairing

1. Under **Remote**, click **Pair device** (enabled when connected).
2. Scan the QR with the phone. Below it are the readable code and the countdown. **Cancel** discards
   the secret locally.
3. When the phone finishes, it appears under **Paired devices** with name and date.

### Revoking

Click **Revoke** next to the device. It leaves the list and `remote.json` immediately; if the desktop
is connected, the relay drops the device's connection right away. Offline, the relay gets the updated
list on the next connection.

<a id="compartilhar-uma-aba-por-link"></a>

### Share a tab by link

In the command palette, **Share this tab by link (read-only)** creates a single-use pairing for the
active tab and copies the link to the clipboard. The link is the same pairing address as the QR, with
`&ro=1`: the key stays in the fragment (`#`), which never goes to the relay.

- Whoever opens the link becomes a **guest** device ("Guest: <tab title>") in the paired list and
  sees only that tab. The workspace list it receives has only that session, without a path.
- The desktop is what enforces "read-only": a guest can only `Hello`, `Ping`, list workspaces and
  subscribe to that session. Keys, paste, starting an agent, approvals and any other action return
  the `read_only` error. The web app only hides the controls.
- The link works once and expires together with the pairing code (`ORBIT_RELAY_PAIR_TTL_SECS`, 5
  minutes by default).
- Access ends by itself after 8 hours, when the tab is closed, with **Stop sharing this tab** in the
  palette, or with **Revoke** in the list.
- Guests receive neither push notifications nor the list of other sessions.
- Only one pairing offer exists at a time: asking for a link cancels an open QR, and vice versa.

<a id="tamanho-do-terminal-no-celular"></a>

### Terminal size on the phone

A terminal has a single size, on the computer. When you open a tab, the phone asks for what fits on
its screen, and the agent or shell redraws at that width.

- **It returns to the computer's size** when you leave the tab on the phone, switch tabs, put the
  device away or lose the connection, and also when you use the tab on the computer: typing,
  clicking, scrolling, switching to it or returning to the Orbit window.
- **With several devices**, the last one that opened or used the tab wins. When it leaves, the
  previous device's size returns.
- **The phone's keyboard** covers lines but does not change the size. Rotating the device or
  changing the font does.
- **Guests** of a sharing link see the tab at the size it is.
- Orbit Server has no window of its own: with no other device on the tab, it stays at the last size.

In the protocol, the host announces the `resize` and `release_size` capabilities. The device sends
`resize` (20 to 500 columns, 5 to 200 rows) before `subscribe`, so the screen already arrives at the
right width, and `release_size` when leaving. Anyone else following the tab receives the new size in
their own output (`CSI 8 ; rows ; cols t`). A host without `resize` behaves as before, with the
screen at the computer's width.

<a id="conversa-com-o-agente-no-celular"></a>

### Conversation with the agent on the phone

In an agent tab, the phone shows the conversation as messages: what you asked, what the agent
answered and, in one line, what it did in between ("Read parser.rs · ran cargo test (failed)"; tap to
see each step). The **Conversation | Terminal** selector switches views, and the keys stay in both.

- **Where it comes from:** the history the CLI itself writes on the computer (Claude Code, Codex and
  Qwen Code), and only that of the conversation in that tab. When Orbit does not know which one it
  is, or it is still empty, the phone shows the terminal, without the selector. In Qwen Code, since
  Orbit installs no hooks in the tab, switching conversations inside it (`/clear`, `/new`, `/reset`,
  `/resume`) does not update the id followed by the Conversation view; open the new conversation
  from the past conversations list or use the terminal. Antigravity does not publish its history
  format, and Orbit does not read GitHub Copilot's or OpenCode's here yet: those are always the
  terminal.
- **Permissions, questions and plans** of the tab appear above the keys, with the answers Orbit can
  give ([Agent requests](#agent-requests)). There is no "always allow": that rule can only be
  created in the terminal. Requests from other tabs stay on the usual sheet. If the agent asks for
  permission without telling Orbit, the conversation shows the way to the terminal.
- **The terminal stays at the computer's size** while the conversation is on screen.
- **Limits:** the 60 most recent messages (up to 48 KB), with up to 8,000 characters each. The text
  appears when the CLI writes it, usually at the end of each answer, not letter by letter.
- **Guests** of a sharing link only see the terminal.

In the protocol, the host announces the `chat` capability; without it, the phone shows the terminal,
as before.

| Message | Response |
| --- | --- |
| `read_chat` (`session_id`, `revision` of the last response) | `chat`: `revision`, `items` and `earlier`. Without `revision`, there is no conversation to show; without `items`, nothing changed |

Each item is `user` or `agent` (`text`, and `cut` if truncated) or `actions` (`actions` with `what`,
`subject` and `failed`, and `more` if there were more than 60). The device sends neither a path nor a
conversation id: the host is what knows which one belongs to the tab.

### Photos and files from the phone

The clip next to the message field, in a terminal or agent tab, opens the camera, the gallery or the
phone's files. Each file uploads right away and stays above the field until you send the message: the
text and the files go to the tab together.

- **In an agent**, a photo goes into the message as an image (tested with Claude Code) and other
  files go as a path, which the agent reads. **In a shell**, the paths go quoted into the command; a
  file without text only types the path, without Enter.
- Sending before the file finishes holds the message, which goes by itself when the last one
  arrives. If the connection drops midway, the upload continues where it stopped.
- Up to 6 files per message, up to 20 MB each. Large photos are resized on the phone (2400 px on the
  longest side, JPEG) before uploading.
- The file travels over the same encrypted channel as other messages: the relay sees neither content
  nor name.
- On the computer it can only land in the `uploads` folder, inside Orbit's configuration folder (on
  `orbit-server`, inside `/var/lib/orbit-server`), with permission for your user only. The computer
  chooses the name (`date-time-name`); from the sent name only letters, digits, `.`, `-` and `_`
  remain. Files disappear after 7 days, or earlier if the folder exceeds 500 MB.
- Guests of a sharing link do not send files.
- **On the wide screen** the clip is at the top of the window, and you can also drop files onto the
  terminal or paste a copied image. There is no message field there: when the upload finishes, the
  files go in where you are typing, without Enter.
- The button appears with up to date relay and Orbit. The old relay already forwards the files; it
  just lacks the new screen.

In the protocol, the host announces the `uploads` capability. The phone sends `upload_chunk` (96 KiB
per chunk, two at a time) and the host replies `upload_progress` with how much it has; an out of
order chunk is ignored, and an empty chunk only asks where to resume. `input_with_files` pastes the
text and the paths into the session, without Enter.

### Request queue from the phone

Usage is in `docs/QUEUE.md`. In the protocol, the host announces the `queue` capability. The phone
sends `watch_queue` on each connection, and the host replies `queue_state` (requests, pause reason
and open agents) and repeats it when something changes. `queue_add` carries a `request_id` chosen by
the phone: if repeated, the host confirms with `queue_added` without adding again. `queue_remove`
only applies to what is still waiting, and `queue_pause` states the desired state (`paused`), so two
taps in a row do not cancel each other.

Diff comments (`docs/REVIEW.md`) go through this queue, with no message of their own.
`git_status_result` gained `root`, the folder paths are relative to.

### Flow

The host announces the `flow` capability. After `watch_flow` it sends `flow_state`: what needs the
person, the Orchestrator runs, the open agents and the queue. It sends the view again when something
changes, at most once per second for each device, until `unwatch_flow` or the connection ends. Costs
are integers in micro-dollars (`cost_micros`). A view over 180 KiB is cut and marked `truncated`.
Devices that came in through a share link are refused.

With `session_metrics`, which only the desktop announces, `request_session_metrics` returns the
context, prompt cache and cost of each agent. A client that puts `session_metrics` in its own `hello`
gets this shorter message instead of a whole `flow_state` when only the metrics changed.

Orbit Server runs no Orchestrator, so its `runs` is always empty. The types are in
`crates/orbit-core/src/flow.rs`.

### Flow control

A host that announces `flow_control` (today only the desktop) lets a paired device drive the
Orchestrator. The web app shows the controls in the Flow view only for such a host and only to
paired owners: with any other host, and in a share link, the view stays read-only.

In the web app:

- **New run** asks for the project, the task (up to 8 KiB), the mode, the planning agent and optional
  budget caps. The cost cap is typed in US dollars and sent as whole micro-dollars. A form sent again
  before the reply keeps its `request_id`.
- A plan waiting for review has **Approve plan** and **Stop**, on the attention card and on the run.
  A running run has **Stop**. Stopping asks for a second tap.
- Tapping a step opens its details and its diff. **Rerun step** appears for a finished step of the
  current run whose dependencies succeeded.
- Once the host answers `SKIPS_PERMISSIONS` for a run, the app offers only **Stop** for it.

Budgets are best effort. `max_nodes`, `max_tokens` and `max_cost_micros` are checked before each
step is dispatched, so steps already running are not cut and token and cost totals can end above the cap. Token
and cost totals only include what the agent CLIs report.

| Message | Reply | What it does |
| --- | --- | --- |
| `flow_start` (`workspace_id`, `task`, optional `mode`, `agent`, `max_cost_micros`, `max_tokens`, `max_nodes`) | `flow_started` (`run_id`, `ok`, `error`) | Plans a new run in that project |
| `flow_control` (`run_id`, `action`, optional `node_id`) | `flow_control_ack` (`ok`, `error`) | `approve_plan`, `stop` or `rerun` (of `node_id`) |
| `read_flow_node` (`run_id`, `node_id`) | `flow_node_details` | Result, files, tests and end of the output of a step |
| `read_flow_diff` (`run_id`, `node_id`) | `flow_diff` | Patch of a step |

Every message carries a `request_id` that the reply echoes; a repeated `flow_start` with the same id
returns the run already started instead of starting another. `mode` is `sequential` (one step at a
time), `parallel` or `squad`; without it the mode set on the computer applies. The task takes at most
8 KiB. `error` is a code from `orbit_core::remote::flow_errors`, such as `WORKSPACE_NOT_FOUND`,
`ORCHESTRATOR_BUSY` or `CANNOT_RERUN`; a refused `flow_node_details` also has an empty `status`.
Long details and patches are cut to fit one relay frame and marked `truncated`.

Security guarantees:

- Share links are refused (`read_only`) for all four messages.
- A run started from a device **always waits for plan approval**, whatever the computer is set to.
- No message can skip agent permissions: the protocol has no such field, the run is started without
  them, and a run that does skip them can be stopped from a device but not approved or rerun.
- The project must be named. An unknown `workspace_id` is an error, never the project on screen.
- A step is found only by `run_id` and `node_id` among the runs the host knows. No path or git
  revision comes from the device.
- Patches have secrets masked and leave out the content of credential files such as `.env`.

The older `send_orchestrator_task` message is unchanged on the host: it follows the mode set on the
computer and does not force plan approval. The web app sends it only to hosts without `flow_control`.
With `flow_control`, the Orchestrator task field on the project's **Graph** tab opens the **New run**
form instead, and it no longer queues a follow-up while a run is active.

### Activity metrics

A desktop host announces `activity_metrics`. `get_activity_metrics` (`project` or `null`,
`metric`: `contributions`, `lines`, `tokens` or `cost`, `days`: 14 or 30) is answered with
`activity_metrics_result`: the host's `today`, a 53-week heatmap with streaks, the daily and
12-month series, and up to 20 projects. `project` and `metric` are echoed so a client can drop
stale replies; an unknown project gets `invalid_payload`. Guests are refused. The reply stays
under 12 KiB. `orbit-server` does not record activity yet, and the web app has no screen for it.

### Worktrees from the phone

Usage is in `docs/WORKTREES.md`. The host announces the `worktrees` capability. The phone sends
`list_worktrees` and the host replies `worktrees_result`: the worktrees, the PR and tests of each and
the agent open in it, which may be in another project. `no_prs` says why there are no PRs (`cli` or
`remote`). The fix request goes through `queue_add`.

### Skills and agents from the phone

Usage is in `docs/LIBRARY.md`. The host announces the `library` capability; without it, the tab does
not appear. The host code is in `orbit-core/src/remote_library.rs`, the same on the computer and on
Orbit Server.

| The phone sends | The host replies |
| --- | --- |
| `list_library` | `library`: items, places where a new one fits, files with errors |
| `read_library_item` (`id`, optional `file`) | `library_text` with the text and the `revision` |
| `save_library_item` (`id`, `file`, `content`, `revision`) | `library_done`, `library_text` and `library` |
| `create_library_item` (`place`, `name`, `description`) | `library_done` with the new `id` and `library` |
| `delete_library_item` (`id`) | `library_done` and `library` |

- **No path comes from the phone.** It returns the `id` from the list, and the host reads the
  folders again to find the item. The `id` changes if the item moves or becomes a link.
- **Links pointing outside** the project (or the user folder) are neither read nor written. Deleting
  a link removes only the link.
- **Nothing is overwritten**: `save_library_item` carries the `revision` of the text read, and the
  host refuses (`changed`) if the file changed. It also refuses if the file is open on the computer
  with unsaved changes (`unsaved`). Line endings and file permissions are preserved.
- **Deleting goes to the system trash.** Without a trash, nothing is deleted (`trash`).
- **MCP and hooks** are only shown, without the values of passwords and keys.
- **Guests** (single tab link) receive `read_only` in all these messages. On Orbit Server, what
  changes is recorded in the access log.

### Past conversations from the phone

Usage is in `docs/CONVERSATIONS.md`. The host announces the `conversations` capability; without it,
the button does not appear. The host code is in `orbit-core/src/remote_conversations.rs`, the same on
the computer and on Orbit Server.

| The phone sends | The host replies |
| --- | --- |
| `list_conversations` (`query`, `everywhere`) | `conversations`: up to 100, newest first |
| `resume_conversation` (`id`, `skip_permissions` on the server) | `workspaces` and `session_started`, or `conversation_refused` with the reason |

- **Neither a path nor a CLI id comes from the phone.** It returns the `id` from the list, and the
  host rereads the files to find the conversation. The `id` changes if the conversation moves folder.
- **On Orbit Server** only conversations from project folders and `allowed_roots` are included, and
  every resume is recorded in the access log.
- **A new search stops the previous one** from the same device, and `partial` says reading the texts
  stopped due to time.
- **Guests** (single tab link) receive `read_only` in both messages.

### Model and worktree when opening an agent

The host announces the `agent_options` capability; without it, the phone form stays as it was.

| The phone sends | The host replies |
| --- | --- |
| `list_agent_options` | `agent_options`: installed agents, the models of each, the default model and `worktree` |
| `start_agent` with `model` and `isolate` | `workspaces` and `session_started`, or `error` |

- **The host checks everything again.** A model outside its list is refused (`model_unavailable`)
  and nothing opens. The list has the catalog, the models other tabs already use and, for Claude,
  those from Settings > Agents.
- **`isolate` only says yes or no.** The branch name, the folder, the copied files and the setup
  command are the computer's (`docs/WORKTREES.md`). If git fails, the agent does not open
  (`worktree_failed`).
- **`worktree`** is `true` in a project with git, `false` without, and is not sent by Orbit Server,
  which does not create worktrees and refuses `isolate`.
- **Guests** (single tab link) receive `read_only` in both messages.

### Hidden projects

A project hidden on the computer comes in `workspaces` with `hidden: true` (the field is left out
otherwise). The phone puts those in a closed **Hidden** group after the others, and keeps in sight
the ones with something running, waiting or just finished. Opening one on the phone does not change
the computer; a new terminal or agent started in it does bring it back to the computer's list. Orbit
Server and guests never receive the field.

### Wide screen (desktop in the browser)

From 900px wide the PWA swaps the phone layout for a desktop layout: a sidebar with projects and
sessions, tabs on top and an interactive xterm.js terminal (`vendor/xterm.mjs` +
`vendor/addon-fit.mjs`, loaded only in this mode). The terminal size is sent with `resize` when the
host announces the `resize` capability (Orbit Server); with the desktop, the terminal follows the
size of the computer's tab. The computer announces `close_session`: the tab closes and can be
reopened with Ctrl+Shift+T. v2 actions (`open_shell`, `close_session`, `create_workspace`,
`skip_permissions`, `access_log`) only appear when the host announces the matching capability.
Shortcuts: Alt+T new terminal, Alt+W close, Alt+[ / Alt+] switch tab, Alt+K go to session.

The local lock (Settings) is only a convenience protection for this browser: the identity is still in
IndexedDB and whoever controls the relay controls the PWA code (see `docs/SERVER.md`).

### Files

`remote.json` in Orbit's configuration directory (the same as `config.toml`): desktop identity
(private key), paired devices, where to send each phone's notifications and the `push_notifications`
preference.

## Limits and what is not persisted

- The relay keeps everything only in memory: pending codes, connections and the list of authorized
  devices the desktop sends on connect. Restarting the relay does not lose pairings (the desktop
  resends the list), it only drops connections.
- Pairing offers and their secrets live only in the memory of the desktop process; closing Orbit or
  losing the connection invalidates the QR on screen.
- E2EE sessions are ephemeral (new keys on each connection). No message is stored for later delivery.
- One relay instance per domain (no cluster or shared state).

## Troubleshooting

- **Stuck on "Connecting" / an unreachable relay error**: test `curl https://YOUR-RELAY/healthz`;
  check DNS, the certificate and whether the proxy forwards `Upgrade`/`Connection` (nginx above).
- **Connects and drops every ~60s**: proxy timeout shorter than the relay ping; raise
  `proxy_read_timeout`/idle timeout.
- **QR opens `http://localhost:8787`**: `ORBIT_RELAY_PUBLIC_URL` was not set.
- **Phone receives `pair_rejected`**: QR expired/cancelled, scanned twice, or a URL without the `ps`
  parameter (partially copied). Generate a new QR.
- **`pair_code_expired` / `pair_too_many_attempts`**: generate a new code.
- **`max_devices_reached`**: raise `ORBIT_RELAY_MAX_DEVICES` or revoke devices.
- **Lost the computer / suspected leak**: revoke all devices and delete `remote.json` (generates a new
  identity; pair again).

## Pending work

- Optional native TLS in the relay: today it listens on plain HTTP/WebSocket and expects a reverse
  proxy terminating TLS in front (`crates/orbit-relay/src/config.rs`).
- Metrics in the relay: the only observation route is `/healthz`
  (`crates/orbit-relay/src/server.rs`); there is no metrics endpoint.
