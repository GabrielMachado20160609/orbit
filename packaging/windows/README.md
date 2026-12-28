# Orbit installer for Windows

`orbit.iss` builds `orbit-windows-x86_64-setup.exe` with [Inno Setup](https://jrsoftware.org/isinfo.php). It already comes in the GitHub Actions Windows image, produces a single file, installs without administrator rights, offers Portuguese and English and supports silent updates.

Each release publishes two files for Windows:

| File | For whom | How it updates |
| --- | --- | --- |
| `orbit-windows-x86_64-setup.exe` | regular installation | downloads the new version's installer and runs it silently |
| `orbit-windows-x86_64.exe` | portable | replaces its own executable |

The name `orbit-windows-x86_64.exe` must not change: it is what already installed versions and winget look for in the release.

## What the installer does

- Installs for the current user only, in `%LOCALAPPDATA%\Programs\Orbit`, without asking for administrator rights. The folder can be changed.
- Creates the Start menu shortcut and, if the person checks it, a desktop one.
- Appears in Settings > Installed apps, with the right version after each update.
- Uses the same settings as the portable build (`%APPDATA%\Orbit`).
- If `orbit://` addresses were already enabled in the app, they start opening the installed copy. If not, they stay disabled.

## What uninstalling does

- Asks to close Orbit, if it is open.
- Removes the program, the shortcuts and the `orbit://` registration, if it points to this copy.
- Leaves the settings in `%APPDATA%\Orbit` and the built-in browser data in `orbit.exe.WebView2`, in the program folder. To erase everything, remove both folders.

## How the app knows it was installed

`installed_by_setup` (`apps/orbit/src/update_install.rs`) compares the executable's folder with the one the installer wrote to the registry. That is why the `AppId` in `orbit.iss` must never change; a test checks that both sides match. The update verifies the release's SHA-256 and GPG signature before running the installer, as it already did with the portable build.

## Building and testing

```powershell
cargo build --release --package orbit
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /DAppVersion=0.82.0 packaging\windows\orbit.iss
# target\installer\orbit-windows-x86_64-setup.exe
```

The `Build Windows` job in `ci.yml` builds the installer on every PR and runs `test-installer.ps1`: it installs, opens, updates, uninstalls and checks what is left.

## Signing

The installer is not signed yet, so Windows shows the same warning as for the executable ("Windows protected your PC"). See [docs/CODE-SIGNING.md](../../docs/CODE-SIGNING.md).
