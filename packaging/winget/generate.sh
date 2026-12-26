#!/usr/bin/env bash
# Gera os tres manifestos do winget (version, defaultLocale, installer) para uma
# release ja publicada do Orbit.
#
#   packaging/winget/generate.sh 0.70.0 [pasta-de-saida]
#
# Baixa o orbit-windows-x86_64.exe da release, calcula o SHA256 e le a data de
# publicacao na API do GitHub. A saida segue o layout do winget-pkgs:
#   <pasta>/manifests/c/cpracideli/Orbit/<versao>/
# Usado para o PR inicial ao microsoft/winget-pkgs e pela validacao no CI. As
# versoes seguintes sao enviadas pelo workflow .github/workflows/winget.yml, que
# parte do manifesto ja aceito.
set -euo pipefail

VERSION="${1:?uso: generate.sh <versao sem v> [pasta-de-saida]}"
VERSION="${VERSION#v}"
OUT_ROOT="${2:-winget-out}"

REPO="cpracideli/orbit"
ID="cpracideli.Orbit"
SCHEMA="1.28.0"
ASSET="orbit-windows-x86_64.exe"
TAG="v${VERSION}"
URL="https://github.com/${REPO}/releases/download/${TAG}/${ASSET}"

DIR="${OUT_ROOT}/manifests/c/cpracideli/Orbit/${VERSION}"
mkdir -p "${DIR}"

auth=()
if [ -n "${GH_TOKEN:-${GITHUB_TOKEN:-}}" ]; then
  auth=(-H "Authorization: Bearer ${GH_TOKEN:-${GITHUB_TOKEN:-}}")
fi

release_json="$(curl -fsSL "${auth[@]}" "https://api.github.com/repos/${REPO}/releases/tags/${TAG}")"
published="$(printf '%s' "${release_json}" | grep -m1 '"published_at"' | sed -E 's/.*"published_at": *"([0-9-]{10}).*/\1/')"
if [ -z "${published}" ]; then
  echo "Release ${TAG} nao encontrada ou ainda nao publicada" >&2
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
curl -fsSL -o "${tmp}/${ASSET}" "${URL}"
if command -v sha256sum >/dev/null 2>&1; then
  sha="$(sha256sum "${tmp}/${ASSET}" | cut -d' ' -f1)"
else
  sha="$(shasum -a 256 "${tmp}/${ASSET}" | cut -d' ' -f1)"
fi
sha="$(printf '%s' "${sha}" | tr '[:lower:]' '[:upper:]')"

cat >"${DIR}/${ID}.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.${SCHEMA}.schema.json

PackageIdentifier: ${ID}
PackageVersion: ${VERSION}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: ${SCHEMA}
EOF

cat >"${DIR}/${ID}.installer.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.${SCHEMA}.schema.json

PackageIdentifier: ${ID}
PackageVersion: ${VERSION}
InstallerType: portable
Commands:
- orbit
ReleaseDate: ${published}
Installers:
- Architecture: x64
  InstallerUrl: ${URL}
  InstallerSha256: ${sha}
ManifestType: installer
ManifestVersion: ${SCHEMA}
EOF

cat >"${DIR}/${ID}.locale.en-US.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.${SCHEMA}.schema.json

PackageIdentifier: ${ID}
PackageVersion: ${VERSION}
PackageLocale: en-US
Publisher: Caio Pracideli
PublisherUrl: https://github.com/cpracideli
PublisherSupportUrl: https://github.com/${REPO}/issues
PrivacyUrl: https://github.com/${REPO}/blob/main/PRIVACY.md
Author: Caio Pracideli
PackageName: Orbit
PackageUrl: https://github.com/${REPO}
License: MIT
LicenseUrl: https://github.com/${REPO}/blob/main/LICENSE
Copyright: Copyright (c) 2026 Caio Pracideli
CopyrightUrl: https://github.com/${REPO}/blob/main/LICENSE
ShortDescription: Terminal workspace with command blocks, AI agent control and remote access.
Description: |-
  Orbit is a native, open-source terminal workspace written in Rust. Each command becomes a
  block with its output, exit code and duration. It runs and tracks local AI coding agents
  (Claude Code, Codex, Antigravity, Copilot, OpenCode, Qwen Code), includes a code editor, a Git area, a file explorer, notes and a
  built-in browser, and can pair a phone for remote access through an optional, self-hosted,
  end-to-end encrypted relay. Orbit collects no telemetry.
Tags:
- ai-agents
- developer-tools
- git
- rust
- shell
- terminal
- terminal-emulator
ReleaseNotesUrl: https://github.com/${REPO}/releases/tag/${TAG}
Documentations:
- DocumentLabel: README
  DocumentUrl: https://github.com/${REPO}#readme
ManifestType: defaultLocale
ManifestVersion: ${SCHEMA}
EOF

echo "${DIR}"
