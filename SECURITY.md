# Security Policy

## Reporting a vulnerability

Do not open a public issue or disclose details of a security vulnerability
before it is fixed. Use GitHub's private vulnerability reporting: open the
**Security** tab of this repository and choose **Report a vulnerability**, or
go to <https://github.com/cpracideli/orbit/security/advisories/new>.

If the button does not appear or the link does not open, open an issue asking
only for a private contact, without any details of the vulnerability.

In your report, include what helps reproduce and assess the impact:

- description of the vulnerability and expected impact;
- version of Orbit (and `orbit-relay` or `orbit-server`, if involved) or the
  commit tested;
- steps to reproduce, with a minimal proof of concept when possible;
- operating system and how the relay or server was configured.

Do not include real secrets in the report: private keys, the contents of
`remote.json`, `identity.json`, or `devices.json`, pairing QR images, full
pairing links, or tokens from other services. Test only on your own
installation and your own devices.

## Supported versions

Keep Orbit, `orbit-relay`, and `orbit-server` up to date: security fixes are
published in new releases, and older releases may not receive backports. When
updating a server, deploy `orbit-relay` of the same version first, because it
serves the web app.

## Security model (summary)

This is a summary of the model documented in [docs/REMOTE.md](docs/REMOTE.md)
(Orbit Remote, relay, and mobile web app) and [docs/SERVER.md](docs/SERVER.md)
(Orbit Server). Details, threat assumptions, and limits live in those
documents; if anything differs, those documents and the code take precedence.

### Connections and relay

- Desktop and `orbit-server` only open outbound connections (`wss://`) to
  `orbit-relay`. No port is opened on the desktop and the server opens no TCP
  listener, so remote access works behind NAT or firewalls that allow HTTPS.
- The relay only forwards encrypted envelopes. It authenticates peers by proof
  of possession of their static X25519 key, enforces single-use pairing codes,
  limits, and rate limits, and never receives session keys or plaintext. Relay
  state lives in memory only.
- A malicious or compromised relay cannot read message contents and cannot pair
  its own device, because it does not know the pairing secret. It can deny
  service, drop connections, and observe metadata (IPs, timestamps, sizes, and
  public IDs).
- The relay speaks plain HTTP/WebSocket and expects a reverse proxy terminating
  TLS in front of it. Do not expose the relay without HTTPS.

### Cryptography and pairing

- Sessions between host and phone are end-to-end encrypted with X25519,
  HKDF-SHA256, and ChaCha20-Poly1305, using per-direction keys, session-bound
  associated data, and a monotonic counter to protect against replay and
  reordering.
- Desktop, server, and phone each hold a static X25519 key; the public ID is a
  hash of the public key.
- Pairing uses a single-use 8-character code with short expiration (5 minutes
  by default) plus a random 32-byte `pairing_secret` kept only in host memory
  and in the QR code shown on screen. The secret is never sent to the relay: it
  travels in the URL fragment (`#`), which browsers do not send in HTTP
  requests. Seeing the code without the QR secret is not enough to pair, and
  the offer is consumed on each attempt.
- Anyone who photographs the QR code while it is on screen can pair before you.
  Do not share QR images or paste full pairing URLs into chats or URL
  shorteners. The paired devices list shows name and date, and **Revoke**
  removes access immediately.
- Each host + phone pair has a 16-digit safety number derived from both public
  keys for optional comparison on both devices. Different numbers indicate
  substituted keys: forget the host and pair again.
- A tab share link creates a read-only guest. The host enforces this, not the
  web app: the guest can only list and subscribe to that session, and any other
  action returns `read_only`. The link is single-use, expires with the pairing
  code, and guest access ends automatically after 8 hours, when the tab closes,
  or upon revocation.

### Local keys and files

- On desktop, `remote.json` stores the private key and paired devices with
  `0600` permissions on Linux and macOS. Anyone who can read that file can
  impersonate the desktop to already paired devices. Protect the OS account; to
  reset the identity, delete the file and pair all devices again.
- On `orbit-server`, `identity.json`, `devices.json`, and `push.json` are
  created with `0600` permissions, and the server refuses to start if they are
  more permissive. Keep encrypted backups off the machine.
- The phone identity lives in browser IndexedDB. The web app's local lock is a
  convenience layer for that browser only.
- Files uploaded from the phone land in a dedicated `uploads` folder with
  host-chosen filenames and are removed after 7 days or when the folder exceeds
  500 MB. Read-only guests cannot upload files.

### Orbit Server

- Pairing can only be generated locally by running `orbit-server pair` on the
  machine itself over a `0600` Unix socket accessible only to the same user. No
  remote message can create a pairing.
- The server refuses to start as root (`UID == 0`). Run it under a dedicated
  user outside the `docker` group.
- Workspace, file, and note paths resolve symlinks and are rejected outside
  `allowed_roots`, the workspace, or the vault. Remote messages for skills,
  agents, and conversations never accept arbitrary paths from the phone: the
  phone returns a listed ID and the host re-reads its directories.
- `access.log` records pairing, revocation, connections, session opening and
  closing, and remote update checks/starts/results; it never logs terminal
  content.
- The example systemd unit applies `NoNewPrivileges=yes`,
  `ProtectSystem=strict`, `ProtectHome=read-only`, and `PrivateTmp=yes`, among
  other hardening options.

### Self-update and release verification

- **PGP + SHA-256 verification:** both Orbit Desktop and `orbit-server` verify
  downloaded releases fail-closed using the project's embedded PGP public key
  ([docs/release-key.asc](docs/release-key.asc)) over `SHA256SUMS.asc` and
  `SHA256SUMS`, require the binary's SHA-256 to match the signed checksum
  line, enforce a 256 MiB size cap, and validate the executable header (ELF +
  target architecture on Linux, PE on Windows). The process that downloads the
  release also requires the SHA-256 to match GitHub's asset digest; the root
  helper (`orbit-server apply-update`, below) verifies only against the
  PGP-signed `SHA256SUMS`.
- **Fixed HTTPS origin:** the repository (`cpracideli/orbit`) and release
  download prefix (`https://github.com/cpracideli/orbit/releases/download/v<version>/`)
  are compile-time constants, and redirects must remain HTTPS. Paired devices
  send only intent (`check_self_update` / `start_self_update`)—never a URL,
  version, asset name, channel, or path.
- **No downgrade or replay:** only strictly newer, non-prerelease versions are
  accepted. `SHA256SUMS` includes a signed `RELEASE_VERSION` entry bound to the
  release tag, preventing an older signed release from being replayed under a
  newer tag.
- **Root systemd helper without symlinks (`orbit-server`):** on standard
  systemd installs where `/usr/local/bin/orbit-server` is root-owned,
  `orbit-server-update.service` runs `orbit-server apply-update` as root with
  `PrivateNetwork=yes` and `NoNewPrivileges=yes`. It treats the unprivileged
  server's spool directory (`/var/lib/orbit-server/update`) as untrusted: it
  opens directories and files with `O_NOFOLLOW` (rejecting symlinks, pipes, and
  unexpected directories), caps read sizes, copies the binary into a root-only
  directory, repeats the full PGP + SHA-256 + `RELEASE_VERSION` + `--version`
  verification on its own copy, and automatically restores
  `orbit-server.previous` if the restarted service does not report the new
  version.
- **Guest block and opt-out:** read-only guest sessions are denied
  `CheckSelfUpdate` and `StartSelfUpdate`. On desktop, unsaved editor files
  always block remote updates. Setting `ORBIT_NO_REMOTE_UPDATE=1` (or
  `ORBIT_NO_UPDATE_CHECK=1`) disables remote self-updates.

### Mobile web app and notifications

- The web app (PWA) is served by the relay: whoever controls the relay controls
  the JavaScript delivered to the browser and could replace the code holding
  the device identity. Always run your own `orbit-relay`, kept up to date and
  behind HTTPS.
- Cryptography libraries and web fonts are served locally by the relay; nothing
  is loaded from a CDN.
- Push notifications are sent directly from the host to the browser's push
  service, encrypted for the device. The push service sees the device endpoint,
  time, size, urgency, and a tab code; the relay sees nothing. Only paired
  devices receive notifications, and revoking a device removes its
  subscription.

### What this model does not promise

- A paired owner device has broad access to terminals and agents on that host,
  including answering agent permission prompts and initiating verified remote
  updates. Pair only your own devices and revoke a lost device immediately.
  Allowing an agent prompt applies only to that request; permanent rules are
  only created in the terminal.
- Because the release signing key is stored as a GitHub Actions secret, release
  signatures protect against relay, network, and mirror tampering, not against
  a full compromise of the GitHub repository itself.
- The relay can deny service and observe metadata as described above, and
  whoever controls the relay controls the web app code.
- Anyone who can read the identity files (`remote.json`, `identity.json`) or
  controls the OS account running Orbit is outside the scope of this model.
