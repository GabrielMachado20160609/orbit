# Contributing to Orbit

This guide summarizes how to build, test and open a pull request. The commands
below are the same ones CI runs (`.github/workflows/ci.yml`) and the ones the
[README](README.md) documents; if anything here differs from them, CI and the
README win.

Before touching the code, it is worth reading:

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): boundaries between the crates and the overall design;
- the "Workspace layout" section of the [README](README.md): where each part lives (`crates/`, `apps/orbit`, `apps/orbit-server`, `docs/`, `packaging/`, `vendor/`);
- the document in `docs/` for the area you are going to change (for example
  [docs/REMOTE.md](docs/REMOTE.md) for phone access and
  [docs/I18N.md](docs/I18N.md) for interface strings).

## Prerequisites

- Rust **stable** toolchain, with the `rustfmt` and `clippy` components (the
  ones CI installs):

  ```bash
  rustup component add rustfmt clippy
  ```

- Node.js **22**, only for the phone app tests
  (`crates/orbit-relay/web/tests/`), as in CI.
- On Linux (Debian/Ubuntu), the headers for windowing, fonts and the embedded
  browser. The list is the same one CI installs:

  ```bash
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends \
    pkg-config \
    libfontconfig1-dev \
    libxkbcommon-dev \
    libwayland-dev \
    libx11-dev \
    libxcursor-dev \
    libxrandr-dev \
    libxi-dev \
    libwebkit2gtk-4.1-dev \
    libgtk-3-dev
  ```

  Without `libgtk-3-dev` and `libwebkit2gtk-4.1-dev` the app build stops at
  `pkg-config`, because the embedded browser (`browser` feature, on by
  default) depends on WebKitGTK. To build without the embedded browser, use
  `--no-default-features` (see below).

## Build and run

Run the desktop app in development mode:

```bash
cargo run --package orbit
```

Build the release binary:

```bash
cargo build --release --package orbit
```

Without the embedded browser (no WebView2/WebKitGTK dependency):

```bash
cargo build --release --package orbit --no-default-features
```

The executable is written to `target/release/orbit` (or `orbit.exe` on
Windows). On Windows, CI builds with the browser feature explicitly enabled:
`cargo build --release --package orbit --features browser`.

## Checks and tests

Before opening the PR, run the same three commands as the CI `check` job:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

If your change touches the phone app (`crates/orbit-relay/web/`), also run the
Node tests that CI runs:

```bash
node --test crates/orbit-relay/web/tests/uploads.test.mjs
node --test crates/orbit-relay/web/tests/queue.test.mjs crates/orbit-relay/web/tests/review.test.mjs crates/orbit-relay/web/tests/worktrees.test.mjs crates/orbit-relay/web/tests/library.test.mjs crates/orbit-relay/web/tests/conversations.test.mjs crates/orbit-relay/web/tests/agent-options.test.mjs
node --test crates/orbit-relay/web/tests/i18n.test.mjs
node --test crates/orbit-relay/web/tests/crypto.test.mjs crates/orbit-relay/web/tests/push.test.mjs crates/orbit-relay/web/tests/notices.test.mjs crates/orbit-relay/web/tests/ui.test.mjs crates/orbit-relay/web/tests/term.test.mjs crates/orbit-relay/web/tests/fit.test.mjs crates/orbit-relay/web/tests/chat.test.mjs crates/orbit-relay/web/tests/approvals.test.mjs
```

On Windows, CI also runs two subsets that only make sense there (ConPTY, files
locked by another program, CRLF and long paths):

```bash
cargo test --package orbit-pty
cargo test --package orbit-core -- request_undo agent_race agent_library
```

If a check cannot run on your machine (for example, a missing system library
on Linux), say so in the PR description instead of leaving it out: what was
tested and what was not.

## Opening a pull request

1. Start from an up-to-date `main` and create a branch for your change.
2. Keep the PR small and focused on a single change. If the work is larger than
   one PR can hold, deliver a first part that stands on its own and describe
   the rest in the description.
3. Before opening it, check that the same change is not already in an open PR
   or a recent commit on `main`, to avoid duplicate work.
4. Run the checks above.
5. In the description, say what changed, how to test it, which files were
   touched and what was not tested.
6. Do not include secrets (keys, tokens, passwords) in the code or in the
   description.

CI runs on every pull request: formatting, Clippy and tests on Linux (`check`
job), the Windows build, the Linux build, and the `orbit-relay` and
`orbit-server` builds. Release and publishing jobs only run on `v*` tags. A new
push to a PR cancels the previous run of the same PR, so the result that counts
is the one for the latest commit on the branch.
