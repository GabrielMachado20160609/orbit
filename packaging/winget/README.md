# Orbit on winget

Package: `cpracideli.Orbit`, type `portable` (the release's own `orbit-windows-x86_64.exe`), command `orbit`.

The release also ships the installer `orbit-windows-x86_64-setup.exe` ([packaging/windows](../windows/README.md)), but winget stays with the portable build: the file address has not changed and the `installers-regex` of the automated submission ignores the installer.

Once accepted, installation looks like this:

```powershell
winget install --id cpracideli.Orbit --exact
winget upgrade --id cpracideli.Orbit --exact
```

## winget-pkgs requirements and how Orbit meets them

| Requirement | Status |
| --- | --- |
| Manifest in schema 1.28.0 (1.12.0 is still accepted) in three files: version, defaultLocale and installer | `generate.sh` generates all three in 1.28.0 |
| `InstallerUrl` at the author's own release address, with a unique URL per version (no "latest" link) | `https://github.com/cpracideli/orbit/releases/download/vX.Y.Z/orbit-windows-x86_64.exe` |
| `InstallerSha256` of the published file | computed from the download |
| Silent installation, no interaction | `portable`: winget copies the exe and creates the `orbit` command; there is no installer |
| Correct installer type (an exe without an installer is `portable`, not `exe`) | `InstallerType: portable` |
| Privacy policy, required because Orbit stores history, files and pairing data and can transmit data through the relay (policy 1.5.1) | `PRIVACY.md`, in `PrivacyUrl` |
| Correct license and metadata (policy 1.1) | MIT, `LicenseUrl`, short and long description, up to 16 tags |
| Unique identifier and one open PR per package and version | `cpracideli.Orbit`; the old PR (#504856) must be closed before the new one |
| Moniker, if any, must point to a single package | no `Moniker`: `orbit` is already used by `aHash97.Orbit` and `vantoan1511.Orbit` |
| Microsoft CLA signed by the account that opens the PR | already signed by the `cpracideli` account |
| Pass the antivirus and test installation of the validation pipeline | validated in this repository's CI (`Validate manifest` job); Microsoft's pipeline runs again on the PR |
| Code signing | not required by winget |

The built-in updater notices when Orbit runs from a winget folder (`...\WinGet\Packages\...` or `...\WinGet\Links\...`). In that case it does not replace the executable, because winget would then refuse the next update and uninstall (the hash no longer matches). Instead, it copies `winget upgrade --id cpracideli.Orbit --exact` and tells you in the status bar.

## First version (manual PR)

The automated submission only works after one version has been accepted into winget-pkgs, because it starts from the existing manifest.

```bash
packaging/winget/generate.sh 0.71.0 winget-out
# winget-out/manifests/c/cpracideli/Orbit/0.71.0/ has the three files
```

Copy the folder to the same path in a branch of the `cpracideli/winget-pkgs` fork and open the PR against `microsoft/winget-pkgs:master` with the title `New package: cpracideli.Orbit version 0.71.0`. On Windows, you can test first with `winget validate --manifest <folder>` and, after `winget settings --enable LocalManifestFiles`, with `winget install --manifest <folder>`. The `Validate manifest` job does this on a clean Windows on every PR that touches this folder.

## Following versions (automated)

The `WinGet` job in `ci.yml` runs after the `GitHub Release` job on each `v*` tag and calls `.github/workflows/winget.yml`, which uses [WinGet Releaser](https://github.com/vedantmgoyal9/winget-releaser) (Komac) to open the PR for the new version from the fork. It skips without failing when:

- the `WINGET_TOKEN` secret does not exist;
- the tag is a pre-release (has `-`, such as `v1.0.0-rc.1`);
- the package is not in winget-pkgs yet.

To resubmit a version: Actions > WinGet > Run workflow, with the tag.

What needs to exist, just once:

1. **Fork** `cpracideli/winget-pkgs` of `microsoft/winget-pkgs` (already exists).
2. **Classic GitHub token** with only the `public_repo` scope, stored as the `WINGET_TOKEN` secret under Settings > Secrets and variables > Actions of this repository. A fine-grained token does not work: Komac cannot open the PR with it. The `workflow` scope is optional and only prevents the fork sync from failing when Microsoft changes workflow files; without it, sync the fork with the "Sync fork" button when the submission complains. Give the token an expiry and renew it when it lapses.

Automated PRs go through the same validation pipeline, so each version shows up on winget after it finishes.
