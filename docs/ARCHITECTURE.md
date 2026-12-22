# Orbit Architecture

Orbit is structured as a Cargo workspace with focused packages (the core three below, plus `orbit-term`, `orbit-host`, `orbit-api`, `orbit-remote-client` and `orbit-relay`). The goal is to keep the initial implementation 100% local, fast, and native while preserving clean seams for future remote execution and agent orchestration.

## Crate Boundaries

```text
+-------------------------------------------------------+
|  apps/orbit (Iced 0.13 Native Desktop UI)             |
|  - Dark theme, sidebar, block list, command composer  |
|  - Polls active PTY sessions and updates domain state |
+--------------------------+----------------------------+
                           |
                           v
              +---------------------------+
              | crates/orbit-host         |
              | - SessionHost (PTY owner) |
              | - ShellSpec / AgentSpec   |
              | - remote::dispatch        |
              | - RemoteProtocolState     |
              +-------------+-------------+
                           |
           +---------------+---------------+
           |                               |
           v                               v
+---------------------+         +-----------------------+
| crates/orbit-core   |         | crates/orbit-pty      |
| - Workspace         |         | - portable-pty spawn  |
| - Session / Kind    |         | - Default OS shell    |
| - CommandBlock      |         | - Reader thread/mpsc  |
| - BlockStatus       |         | - OSC 133 vte parser  |
| - OrbitEvent        |         +-----------------------+
+---------------------+
```

### 1. `crates/orbit-core`

Pure Rust domain logic with zero OS, PTY, or GUI dependencies:

- **`Workspace`**: groups sessions under a working directory (`cwd`).
- **`Session` & `SessionKind`**: distinguishes interactive `Shell` sessions from `Agent` sessions and owns the ordered list of `CommandBlock`s.
- **`CommandBlock` & `BlockStatus`**: captures each command, its accumulated output, timestamps, and lifecycle (`Pending`, `Running`, `Succeeded`, `Failed(i32)`).
- **`OrbitEvent`**: serializable event enum (`serde`) describing prompt, command, output, exit, and error transitions. `Session::apply_event` applies events deterministically.

### 2. `crates/orbit-pty`

Local execution engine built on `portable-pty` and `vte`:

- **`default_shell()`**: detects `pwsh.exe` / `powershell.exe` / `cmd.exe` on Windows and `$SHELL` / `/bin/bash` / `/bin/sh` on Unix systems.
- **`LocalPtySession`**: opens a native PTY, spawns the shell in the session working directory, writes commands and interrupts (`Ctrl+C`), supports resizing, and runs a dedicated reader thread pushing parsed `PtyEvent`s over an `mpsc` channel.
- **`Osc133Parser`**: wraps `vte::Parser` to decode OSC 133 semantic markers (`A` prompt start, `B` command start, `C` command executed, `D;exit_code` command finished) and strip raw ANSI CSI sequences into clean text chunks.

### 3. `crates/orbit-host`

Headless session lifecycle and remote protocol engine shared by the desktop app and `orbit-server` (Orbit Server, Phase 0a + 0b). Depends only on `orbit-core`, `orbit-pty`, `base64` and `chrono`: **no Iced, no tokio** (`cargo tree -p orbit-host | grep -iE 'iced|tokio'` must stay empty).

- **`SessionHost`**: owns `HashMap<SessionId, LocalPtySession>` plus the kind of each session (`HostedKind::Shell`, `Agent(AgentKind)`, `CustomAgent { id }`). Methods: `spawn_shell`, `spawn_agent`, `write`, `resize`, `close`, `close_all`, `contains`, `ids`, `get`, `kind` and `drain() -> Vec<(SessionId, Vec<PtyEvent>)>`.
- **`ShellSpec` / `AgentSpec`**: everything needed to open a session (folder, shell, shell integration, environment, program and arguments, initial size and waker). Built by pure functions: `shell_spec`, `builtin_agent_spec` (resume arguments from `agent_resume::launch_args`, model/effort options, Claude defaults, status line, vaults and the agent folder in `PATH`) and `custom_agent_spec`.
- **`remote` (`HostBackend`, `RemoteProtocolState`, `dispatch`, `dispatch_or_passthrough`)**: pure remote protocol decision engine (credit windows, `CSI 8 ; rows ; cols t` size reports, guest read-only isolation, payload size/provider validations, `StartAgent` / `StartTerminal` / `Subscribe` / `Ack` / `Input` handling).
- The terminal emulator (`TerminalSession`) stays in `apps/orbit/src/terminal` because it still mixes the emulator with the Iced render cache; each `PtyEvent` is still handled by the app.

### 4. `crates/orbit-api`

Local HTTP API and MCP server for programs outside Orbit (see [API.md](API.md)). Depends only on `orbit-core`, `serde`, `serde_json` and `uuid`; blocking I/O on its own threads, no async runtime.

- **`server` / `discovery` / `http`**: listens on `127.0.0.1` at a random port, writes address and access code to `api.json` (0600) and refuses browsers, other hosts and requests without the code.
- **`catalog` / `flows` / `events`**: the tool list, the tools that wait (`run_command`, `wait_for`) and the bus that tells them something happened, so nothing polls the interface.
- **`mcp` / `client`**: `orbit mcp` speaks MCP over stdio and forwards each tool to the running app.
- What each tool does lives in `apps/orbit/src/app/api.rs`, which reuses the same methods as the buttons.

### 5. `apps/orbit`

Native desktop client built with **Iced 0.13**:

- Owns the workspace/session list (`orbit-core`) and keeps the live PTYs in a `SessionHost` (`orbit-host`); `drain_all_ptys` iterates `host.drain()`.
- Uses a lightweight periodic subscription (`40ms`) to drain non-blocking PTY events without stalling UI rendering.
- Keeps UI styling isolated in `theme.rs` with zero emojis and clear status indicators.
- Connects to paired Orbit Servers as a *device* (`servers.rs`, Orbit Server Phase 2a): one reconnecting `DeviceHandle` per server, identity and server list in `servers.json` (0600); server projects show in the sidebar with a cloud icon.
- Remote tabs (`remote_tabs.rs`, Phase 2b): a server session gets a local `SessionId` and a `TerminalSession`, so the regular terminal widget renders it; `write_to_pty` and `resize_session` go through the `SessionTransport` trait (`SessionHost` for local PTYs, `RemoteTabs` for `Input`/`Resize` to the server), and output arrives as ordered `TerminalOutput` with `Ack`.

## Preparing for Future Remote Support

> Orbit Remote (phone access) is now implemented in `crates/orbit-remote-client`, `crates/orbit-relay` and `apps/orbit/src/remote.rs`: the desktop connects outbound to a relay that only forwards end-to-end encrypted envelopes. See [REMOTE.md](REMOTE.md) for the design, threat model and deployment.

Because `orbit-core` is completely decoupled from `orbit-pty` and `apps/orbit`, adding remote workspaces later does not require rewriting the UI or domain model:

1. **Event-driven state**: `OrbitEvent` already derives `Serialize` and `Deserialize`, so the same event stream can travel over local channels, SSH tunnels, QUIC, or WebSockets.
2. **Swappable session transport**: `apps/orbit` interacts with sessions through command submission, interrupts, resize, and event draining. The `SessionTransport` trait (`apps/orbit/src/remote_tabs.rs`) lets `LocalPtySession` and a future `RemoteSession` (talking to an `orbit-daemon` on a remote host) to coexist side by side inside the same workspace UI.
3. **Headless daemon reuse**: `apps/orbit-server` reuses `orbit-core`, `orbit-pty`, `orbit-term`, `orbit-host` and `orbit-remote-client` directly on a remote Linux server (`aarch64` / `x86_64`) with zero Iced or graphics dependencies. See [SERVER.md](SERVER.md).
