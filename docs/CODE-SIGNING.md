# Study: digital signature for orbit.exe (SmartScreen)

Status: proposal awaiting Caio's decision. Nothing was changed in CI. Implementation comes after the choice.

## Current situation

- The `Build Windows (orbit.exe)` job in `.github/workflows/ci.yml` produces an unsigned `orbit.exe`, and the `release` job publishes that file as `orbit-windows-x86_64.exe`. The same job packages this exe into the `orbit-windows-x86_64-setup.exe` installer, also unsigned. When adopting a certificate, sign `orbit.exe` first and then the installer.
- The repository is public and open source, under the MIT license (the `LICENSE` file has been at the root since PR #19), and belongs to a personal GitHub account (not an organization).
- The Winget submission is in `packaging/winget/`: the first PR is opened by hand and later versions go out automatically from CI (see `packaging/winget/README.md`). The old PR, microsoft/winget-pkgs #504856, was abandoned.
- Without a signature, Windows shows "Windows protected your PC" and the person has to click "Run anyway". Reputation starts from zero with each version. On Windows 11 with Smart App Control on, an unsigned executable with no reputation can be blocked outright.

## What signing solves and what it does not

- Signing does not remove the warning on day one. According to Microsoft's documentation, a new file can keep warning until it gathers reputation, which takes weeks and hundreds of clean installs. The difference is that, with the same identity always signing, later versions inherit the reputation of earlier ones.
- An EV certificate has not skipped SmartScreen since 2024. It behaves like OV, so paying more for EV only to avoid the warning is not worth it.
- Since June 2023 the private key of any OV or EV certificate has to live in hardware (USB token or cloud HSM). To sign in GitHub CI, in practice the key has to be in a cloud service.
- Only the Microsoft Store removes the warning completely, because the store signs the MSIX package with Microsoft's key.

## Comparison

List prices checked in December 2026, in US dollars, before taxes. They can change.

| Option | Cost per year | Individual in Brazil | Signing in CI | Name shown as publisher |
|---|---|---|---|---|
| Azure Artifact Signing (formerly Trusted Signing) | about US$ 120 (US$ 9.99 per month) | No. Individuals only in the US and Canada; organizations only in a list of countries where I did not find Brazil | Yes, official GitHub Actions action | Validated name of the person or company |
| SSL.com IV (individual) with eSigner | about US$ 370 (certificate US$ 129 plus eSigner from US$ 20 per month with 20 signatures) | Yes, validation with an official document; the page mentions no country restriction | Yes, eSigner has official CI integration | The person's full name |
| DigiCert with KeyLocker | from US$ 549 for the OV certificate alone, reseller price, plus KeyLocker; 1,000 signatures per year included | OV requires a company | Yes | Company name |
| Certum Open Source in the cloud (SimplySign) | about US$ 58 | Yes, individual certificate with the "Open Source Developer" prefix | Not officially. Access to the key uses a code generated in the phone app, so the normal way is signing by hand | "Open Source Developer" and the person's name |
| SignPath Foundation | free | Yes, for an open source project accepted by the foundation | Yes, GitHub Actions integration; each version needs manual approval in the SignPath dashboard | SignPath Foundation (the certificate is issued in the foundation's name) |
| Microsoft Store (MSIX) | free; the individual developer account has had no fee since September 2025 | Yes | Submission through Partner Center; certification of each update takes a few days | Microsoft signs; the store shows the account name |
| Winget | free | Yes | A PR to the winget-pkgs repository for each version, which can be automated | Signs nothing |

## Paperwork for each path

- **Azure Artifact Signing:** Azure account with a card, identity validation with a document and, for an organization, a D-U-N-S number, which can take weeks. Out of reach for an individual in Brazil today.
- **SSL.com IV:** purchase, submission of an official document, signed agreements and a confirmation call. The company says 3 to 5 days. After that, eSigner enrollment and a TOTP secret stored as a GitHub secret.
- **DigiCert:** company validation (company registration number and verification of address and phone). Only makes sense if Orbit starts being published by a company.
- **Certum Open Source:** purchase, submission of a personal document and activation of SimplySign with the phone app. Signing in CI requires working around the phone code, which is not a use documented by Certum.
- **SignPath Foundation:** a membership request reviewed by the foundation. The rules I read include: an OSI-approved license without commercial dual licensing (MIT works); a binary built from source in CI; all maintainers with two-factor authentication and defined roles (author, reviewer, approver); a "Code signing policy" section on the project website or README citing SignPath and the privacy policy; manual approval of each version; name and version metadata in the executable. The foundation decides whether to accept the project.
- **Microsoft Store:** free individual account, packaging Orbit as MSIX (with `runFullTrust`, because the app opens shells and reads user files), a store page with description and age rating, and certification on each update. The built-in update checker (`update_check.rs` and `update_install.rs`) would have to be turned off in the store version, because the store handles that.
- **Winget:** YAML manifest with the URL and hash of the GitHub Release executable, sent as a PR to winget-pkgs. The first PR is manual and later versions come out of the CI `WinGet` job (`packaging/winget/README.md`). It does not sign the binary. Installing through winget does not go through the browser, but I found no documentation saying it avoids SmartScreen or Smart App Control, so that needs testing.

## Recommendation

1. **Apply to the SignPath Foundation.** It is the viable path now: the project is open source, the MIT license is OSI-approved and already declared in the `LICENSE` file. It is free and signs in GitHub Actions. The cost is organizational: the signing policy section in the README (which the cycle maintains) and one approval click per version. The publisher shown on Windows will be "SignPath Foundation", not Caio's name, which also avoids exposing the full name in the executable.
2. **If SignPath refuses or takes long:** SSL.com IV with eSigner, around US$ 370 per year, is the simplest paid path that signs in CI without intervention. Certum is cheaper but forces signing by hand for every version.
3. **In parallel and for free:** publish to winget (manifest and automation in `packaging/winget/`), and evaluate the Microsoft Store later, because it is the only option that removes the warning completely, but it requires packaging as MSIX and keeping a separate build without the built-in updater.

Azure Artifact Signing would be the best cost and effort trade-off if Caio starts publishing through a company in one of the supported countries, or if Microsoft widens the country list.

## Checklist to apply to the SignPath Foundation

- [x] OSI-approved license, without commercial dual licensing (MIT, `LICENSE` file).
- [x] Public repository with the complete source code.
- [x] Windows binary built from the code on GitHub Actions (`Build Windows (orbit.exe)` job).
- [ ] Two-factor authentication on each maintainer's GitHub account.
- [x] "Code signing policy" section in the README citing the SignPath Foundation, who approves versions and the privacy policy.
- [x] Product name and description in `orbit.exe` metadata (already written by `apps/orbit/build.rs` with `winresource`; the version comes from Cargo.toml).
- [ ] Submit the membership form on the SignPath Foundation website.

## What changes in CI after the choice

- SignPath: a step after the Windows build sends `orbit.exe` as an artifact to SignPath (`signpath/github-action-submit-signing-request` action), waits for approval and downloads the signed file before the `release` job.
- SSL.com: a step with the official eSigner action in the Windows job, using four secrets (user, password, credential ID and TOTP secret).
- In either case: a timestamp on the signature, so the executable stays valid after the certificate expires, and a verification step with `signtool verify /pa`.

## Sources

- Microsoft, signing options for Windows apps: https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options
- Microsoft, SmartScreen reputation: https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation
- Account of signing up for Azure Artifact Signing (2026-11-19): https://www.williamjbowman.com/blog/2026/11/19/so-you-want-to-sign-up-for-azure-artifact-signing-formerly-trusted-signing/
- SignPath Foundation, terms: https://signpath.org/terms
- SSL.com, IV Code Signing: https://ssl.com/products/software-integrity/code-signing/iv/
- SSL.com, eSigner pricing: https://ssl.com/guide/esigner-pricing-for-code-signing/
- Signing costs in CI by volume (July 2026): https://codenote.net/en/posts/windows-code-signing-ci-cost-per-signing-volume-2026/
- Certum Open Source in the cloud: https://certum.store/open-source-code-signing-on-simplysign.html
- Microsoft Store with no fee for individual developers (2025-09-10): https://blogs.windows.com/windowsdeveloper/2025/09/10/free-developer-registration-for-individual-developers-on-microsoft-store/
