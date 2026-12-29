# Project Configuration and Layered Obsidian Links

Orbit can share project links, Azure DevOps settings, terminal link rules, and Obsidian vault links with a team through a committable `.orbit/project.toml` file at the root of a repository.

## File location and schema

Orbit looks for `.orbit/project.toml` at the nearest ancestor folder containing `.git`, or in the workspace folder itself when the project is not a Git repository.

```toml
schema_version = 1

[[links]]
name = "Board"
url = "https://dev.azure.com/acme/Portal/_boards"

[[links]]
name = "Architecture"
url = "obsidian://open?vault=Work&file=Projects/Portal/Architecture"

[azure_devops]
org = "acme"
project = "Portal"

[[link_rules]]
name = "Jira"
pattern = '\b(PORT-\d+)\b'
url = "https://acme.atlassian.net/browse/{1}"

[[vault_links]]
vault = "Work"            # configured vault folder name
scope = "folder"          # vault | folder | file
path = "Projects/Portal"  # omitted for scope = "vault"
```

### Fields

- `schema_version`: required, must be `1`. Files with a newer schema version or parse errors are never overwritten.
- `[[links]]`: project links shown in the Project Links modal and Command Palette. Allowed schemes: `https://`, `http://`, `obsidian://open`, and `obsidian://search` (non-HTTP schemes prompt for confirmation before opening).
- `[azure_devops]`: `org` and `project` plain names used for `AB#123` terminal link detection and Azure DevOps integration.
- `[[link_rules]]`: terminal link patterns specific to the repository. Rule templates must use a literal `http://` or `https://` host and are rechecked after capture expansion. Priority order: raw URLs, global `links.toml`, built-in rules, repository rules, file paths.
- `[[vault_links]]`: Obsidian reference links (`scope = "vault"`, `"folder"`, or `"file"`). `vault` names a configured vault by its folder name, never a local path. `path` is required for `folder` and `file` and forbidden for `vault`.

## Loading, merging, and saving

- **Auto-load:** Orbit loads `.orbit/project.toml` in the background when a project opens, activates, or when the file's modification time changes on disk. Opening a project never writes to the repository.
- **Never on the UI thread:** loading the file and scanning linked notes happen in the background. An agent tab opens at once and its agent starts when both are ready; Flow runs (desktop, phone, and API) and AI prompts about a terminal block wait the same way.
- **Merging:**
  - Links are merged by URL; repository link names take precedence over local duplicates.
  - Complete repository `[azure_devops]` settings take precedence over local ones.
  - Active vault links combine local links with approved repository links.
- **Saving from the UI:** in Git repositories (or wherever `.orbit/project.toml` already exists), edits are applied with `toml_edit` so existing comments and formatting are preserved, then written atomically (`0644` on Unix). Legacy local-only links remain badged **Only on this computer** with a **Move to repository** action.
- **Ambiguous vault names:** if two configured vaults share the same folder name, the link is shown as **Ambiguous** until you pick which vault to use on that computer (stored in local `state.json`).

## Layered Obsidian vault linking

You can link Obsidian reference content at three levels from the Notes sidebar (at the vault header, any folder row, or any note row; on a row, the actions appear while the pointer is over it, and an icon shows the state of a linked item):

- **Vault:** exposes the entire configured vault.
- **Folder:** exposes only that subfolder and its descendants.
- **File:** exposes only that single Markdown note.

Wider links cover narrower ones (covered links stay saved and display an **Included** badge without duplicating exposure). Whenever a project declares any vault link (even while pending approval or when all `[[vault_links]]` entries were rejected) or its `.orbit/project.toml` fails to load (invalid TOML, symlink, newer `schema_version`, or size/read error), remote notes and `orbit-server` never fall back to exposing all configured vaults; remote note listing, reading, and saving enforce folder and file scope.

## Multi-provider AI exposure

Every agent tab and every Flow run (planner, advisor, and worktree/code nodes) resolves the same `VaultAccess` and receives read-only access tailored to each CLI:

- **Environment variables** (set when non-empty):
  - `ORBIT_PROJECT_VAULTS`: whole vaults.
  - `ORBIT_PROJECT_VAULT_FOLDERS`: linked folders.
  - `ORBIT_PROJECT_VAULT_FILES`: linked files (real path for Claude Code and Codex; private staging copy path for other built-in providers).
  - Custom agents receive these environment variables only.
- **Single-file staging copies:** for providers that only grant directory-level access (Copilot, OpenCode, Qwen Code, Antigravity), Orbit copies linked files into `<config_dir>/vault-refs/<workspace_id>/` (`0700` directory, `0600` files on Unix) with collision-safe names (`<12-hex-sha256>-<stem>.md`) so linking one file never grants access to its parent folder or vault. Copies are refreshed on spawn and pruned on unlink, revocation, workspace removal, and background orphan cleanup.
- **Per-provider flags and settings:**
  - **Claude Code:** `--add-dir` for vaults and folders; inline `--settings` JSON merged with `Read(//abs/file)` for linked files and `Edit` denied on all linked paths; `--append-system-prompt` on new tabs.
  - **Codex:** never receives `--add-dir` (which is writable); receives context via `-c developer_instructions=...` on new tabs when the user has not set `developer_instructions`, or in the Flow prompt.
  - **GitHub Copilot:** `--add-dir` for linked directories and the copy folder, skipping any directory containing `.github`, `.claude`, or `.agents`; headless `Edit` steps receive context only.
  - **OpenCode:** merges `instructions` (`INDEX.md`) and version-matched `external_directory` allow / `edit` deny rules into `OPENCODE_CONFIG_CONTENT` (for V1 and V2; unknown versions get context only).
  - **Qwen Code:** `--include-directories` for linked directories and the copy folder, plus `--append-system-prompt` on new tabs.
  - **Antigravity:** `--add-dir` for linked directories and the copy folder containing `INDEX.md`.
- **Flow:** reference notes are injected once through the prompt (`with_vault_context`) without duplicating system prompts. Runs with `Unrestricted` permissions can bypass read-only vault policies; Orbit notes this in the Flow panel when linked vaults are active.

## Security model

`.orbit/project.toml` is treated as untrusted repository input:

- **Per-computer approval:** repository `[[vault_links]]` stay **Pending** until explicitly approved on each computer (keyed by repository root, vault name, scope, and path). Cloning an untrusted repository never silently exposes local notes to AI tools. Links created from Orbit's UI are pre-approved on that computer.
- **Orbit Server (`orbit-server`):** ignores repository `[[vault_links]]` unless the workspace entry sets `trust_repo_vault_links = true` in `config.toml`.
- **Path containment:** relative vault paths reject absolute paths, `\`, `:`, `~`, control characters, `..`, and hidden segments starting with `.`. Every target is canonicalized and verified to stay inside its configured vault with the expected file/directory type on every spawn.
- **Symlinks and limits:** symlinked `.orbit`, `.orbit/project.toml`, and staging folders are refused. Files are capped at 64 KiB, 100 links, 32 link rules, 32 vault links, 2048-byte URLs, 256-byte regex patterns (with a regex size limit), and 512-byte vault paths. No field in `.orbit/project.toml` can run commands, set environment variables, or register vaults.
