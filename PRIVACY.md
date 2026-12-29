# Orbit Privacy Policy

**Effective date:** December 23, 2026  
**Applies to:** Orbit desktop application (`orbit`), Orbit Server (`orbit-server`), Orbit Remote relay (`orbit-relay`), and the Orbit Remote mobile web app  
**Publisher:** Caio Pracideli ([https://github.com/cpracideli/orbit](https://github.com/cpracideli/orbit))

## Summary

Orbit is a local-first, open-source (MIT) terminal workspace. It collects **no telemetry, analytics, advertising data, or crash reports**, and the publisher does not operate any central server or receive user data.

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

---

## 1. Data Accessed and Collected Locally

To function as a desktop terminal, editor, and workspace manager, Orbit accesses and processes the following data **locally on your device**:

- **Workspaces and files:** folders, source files, editor buffers, Git status, and local Obsidian vault Markdown notes that you explicitly open or configure.
- **Terminal sessions and history:** shell commands, exit codes, command block outputs, scrollback buffers, and searchable command history.
- **Configuration and integrations:** application settings, themes, keyboard shortcuts, custom agent definitions, SSH host aliases (passwords are never stored), and optional project integrations (such as Azure DevOps Boards or Docker status) that you configure.
- **Device identity and pairing (Orbit Remote):** if you enable Orbit Remote, Orbit generates a static X25519 key pair (`desktop_id` derived from the public key) and stores metadata about paired devices (device name, public key, pairing timestamp).

Orbit does **not** collect personal data for the publisher and includes no third-party tracking SDKs.

---

## 2. Local Persistence

All desktop data is stored strictly on your machine inside the Orbit configuration directory:

- **Windows:** `%APPDATA%\Orbit`
- **Linux / macOS:** `~/.config/orbit`
- **Custom override:** `$ORBIT_CONFIG_DIR`

Persisted files include:

- `config.toml` — user preferences, configured Obsidian vault paths, themes, SSH host definitions (without passwords), custom agents, and keybindings.
- `state.json` — workspaces, tabs, splits, finished command blocks, and optional project-to-vault links (`linked_vaults`).
- `scrollback/<session-id>.ansi` — saved terminal screen and history when scrollback restoration is enabled.
- `remote.json` — Orbit Remote desktop X25519 identity key and paired devices list (created with `0600` permissions on Unix, only when Orbit Remote is configured).
- `agent_queue.json`, `agent-conversations.json` and `agent-races.json` — requests waiting for agents, the conversation of each agent tab, and tasks sent to several agents.
- `request-undo/` — copies of repository files taken before each request to an agent, so the request can be undone; kept for 7 days.
- `uploads/` — photos and files sent from a paired phone or browser; kept for 7 days.
- `themes/`, `links.toml`, `snippets.toml`, and orchestrator run history files.
- `activity.json` — a local daily record of commits made through Orbit, agent turns, lines changed by editor saves, commits and agent requests, and agent token counts with estimated cost, per project. It stores project folder names (plus the parent folder name when two projects share one) and truncated SHA-256 hashes of paths; no plain file paths, file contents, commit messages, prompts, branches or e-mail addresses. The hashes are pseudonyms, not anonymization, because a path can be guessed. It leaves the computer only when one of your paired devices asks for the daily totals (end-to-end encrypted, never to guests). It keeps up to 800 days, and is created with `0600` permissions on Unix. You can export it as CSV or JSON from the Activity tab (daily totals and project folder names only: no hashes or internal counters); the exported file is an ordinary file that you control.

When using the optional Orbit Remote mobile web app (PWA), the mobile device's X25519 identity and paired desktop entries are stored locally in the browser's **IndexedDB**.

---

## 3. Data Processing

- **Local execution:** terminal emulation, file browsing, code editing, LSP diagnostics, global search, and Obsidian note indexing run entirely on your machine.
- **User-invoked AI tools:** when you explicitly launch a local AI CLI agent (`claude`, `codex`, `agy`, `copilot`, `opencode`, `qwen`, or a custom CLI), run the Orchestrator, or trigger Block AI / "Fix with agent", Orbit passes the relevant prompt/command context to the local CLI binary you selected. If—and only if—you explicitly map an Obsidian vault to a workspace (`linked_vaults`), Orbit also passes reference note context from that vault to those local AI invocations. Any external transmission performed by a third-party AI CLI is governed by that tool's own configuration and privacy policy.

---

## 4. Network Transmission and Sharing

Orbit does **not** sell, rent, or share user data with the publisher or third parties. Outbound network connections occur only in the following cases:

1. **Optional update check and verified self-update:** Orbit Desktop and `orbit-server` query the public GitHub Releases API (`https://api.github.com/repos/cpracideli/orbit/releases/latest`) to check whether a newer version is available. Checking for an update only queries the GitHub API and downloads nothing else. Only when you (or a paired owner via Orbit Remote) start an update does the host download the release binary, `SHA256SUMS`, and `SHA256SUMS.asc` from `https://github.com/cpracideli/orbit/releases/download/` and verifies the embedded PGP release key signature, `RELEASE_VERSION` binding, and SHA-256 checksum before installing. You can disable remote self-updates with `ORBIT_NO_REMOTE_UPDATE=1`, or disable all update checks and remote updates with `ORBIT_NO_UPDATE_CHECK=1`.
2. **User-triggered link preview:** pressing `Shift+click` on an HTTP/HTTPS URL fetches preview metadata directly from that URL.
3. **Optional Orbit Remote (disabled by default):** when configured, the desktop app opens outbound WebSocket (`WSS`) connections to the `orbit-relay` URL you specify. All terminal output, session state, commands, and approvals are **end-to-end encrypted** (`X25519` + `HKDF-SHA256` + `ChaCha20-Poly1305`) between your desktop and paired mobile device.
4. **Pull request checks:** for open projects hosted on GitHub, Orbit asks GitHub for the state of your pull requests through the GitHub CLI (`gh`) you installed and signed in to. Without `gh`, no request is made.
5. **Optional user-configured integrations:** connections to services you explicitly configure (for example, Azure DevOps Boards, SSH hosts, or websites opened in the optional integrated browser).

---

## 5. Orbit Remote Relay and Web Push Processors

- **Self-hosted relay (`orbit-relay`):** the Orbit publisher does not run a hosted relay service. You (or an administrator you choose) deploy and control `orbit-relay`. The relay keeps pairing and connection state **in memory only** and forwards encrypted envelopes without access to session keys or plaintext content. Like any network proxy, the relay operator can observe transport metadata (IP addresses, connection timestamps, payload sizes, and public desktop/device IDs).
- **Web Push notifications (optional, opt-in):** if you enable push notifications in the Orbit Remote mobile PWA, your browser registers a push subscription with your browser or OS push provider (such as Mozilla Autopush, Google FCM, or Apple APNs). Your computer (or your `orbit-server`) stores that subscription and sends VAPID-authenticated Web Push messages straight to that push service, only for alerts you enabled. The text is encrypted for your browser (RFC 8291): the push service sees the device address, time, size, urgency and a code for the tab, not the text. With an older app or web version, your self-hosted `orbit-relay` sends a generic message without text instead. Push delivery is subject to the push provider's privacy policy.

---

## 6. Data Retention and Deletion

- **Desktop data:** retained locally until you modify or delete it. You can delete all persisted settings, workspace state, command history, scrollback, and remote keys at any time by removing `%APPDATA%\Orbit` (Windows) or `~/.config/orbit` (Linux/macOS), or by deleting individual files inside that directory.
- **Paired devices:** you can revoke any paired mobile device immediately from **Settings > Remote**, which invalidates its access on the desktop.
- **Mobile PWA data:** clearing site data for the Orbit Remote origin in your browser removes the IndexedDB identity, paired desktop records, and push subscription.
- **Relay state:** `orbit-relay` stores state in memory only; stopping or restarting the relay clears all active pairings. Push subscriptions kept on your computer or `orbit-server` are removed when you revoke the device.

---

## 7. Consent and User Controls

You remain in full control of all optional features:

- **Disable update checks:** set the environment variable `ORBIT_NO_UPDATE_CHECK=1` (disables both update checks and remote self-updates).
- **Disable remote self-updates only:** set the environment variable `ORBIT_NO_REMOTE_UPDATE=1` on Orbit Desktop or `orbit-server`.
- **Disable terminal scrollback persistence:** turn off **Restore scrollback** in **Settings > Terminal** (`restore_scrollback = false` in `config.toml`).
- **Pull request checks:** turn off **Notify PR checks** in Settings, under Notifications (`notify_pr_checks = false` in `config.toml`).
- **Activity record:** set `enabled = false` under `[activity]` in `config.toml` to stop recording, and use **Clear activity** in the Activity tab (or delete `activity.json`) to erase what was recorded. Exported files are not affected.
- **Request copies for undo:** turn off, or delete everything saved, in **Settings > Agents > Undo requests** (`request_undo = false` in `config.toml`).
- **Orbit Remote:** disabled by default; requires explicitly configuring a relay URL and approving a single-use QR pairing code containing an out-of-band pairing secret. You can disconnect or revoke devices at any time.
- **Web Push notifications:** strictly opt-in via browser permission prompt and revocable at any time in browser/OS notification settings or **Settings > Remote**.
- **AI Obsidian vault context:** disabled by default per project; enabled only when you explicitly toggle a vault as AI reference for a workspace, and removable with one click at any time.

---

## 8. Policy Updates and Contact

Changes to this policy will be published in this file in the public Orbit repository. For privacy questions or security reports, please open an issue at [https://github.com/cpracideli/orbit/issues](https://github.com/cpracideli/orbit/issues).
