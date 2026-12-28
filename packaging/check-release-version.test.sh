#!/usr/bin/env bash
# Tests for packaging/check-release-version.sh with fake repos in a temporary
# folder: matching tag, tag that differs from Cargo.toml, CHANGELOG without the
# section, empty section, invalid tag and a version outside
# [workspace.package] being ignored.
#
# Usage: bash packaging/check-release-version.test.sh
set -uo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
check="$script_dir/check-release-version.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

failures=0

# Builds a minimal repo: $1 = folder, $2 = Cargo.toml version,
# $3 = CHANGELOG.md body.
make_repo() {
    mkdir -p "$1"
    cat >"$1/Cargo.toml" <<EOF
[workspace]
members = ["apps/orbit"]

[workspace.package]
version = "$2"
edition = "2021"
EOF
    printf '%s\n' "$3" >"$1/CHANGELOG.md"
}

# $1 = case name, $2 = expected exit code, $3 = expected output fragment,
# rest = script arguments.
run_case() {
    local name="$1" expected_code="$2" expected_text="$3"
    shift 3
    local output code
    output="$(bash "$check" "$@" 2>&1)"
    code=$?
    if [[ "$code" -ne "$expected_code" ]]; then
        echo "FAILED: $name (exit code $code, expected $expected_code)"
        echo "  output: $output"
        failures=$((failures + 1))
    elif [[ "$output" != *"$expected_text"* ]]; then
        echo "FAILED: $name (output without '$expected_text')"
        echo "  output: $output"
        failures=$((failures + 1))
    else
        echo "ok: $name"
    fi
}

changelog_ok='# Changelog

## [Unreleased]

## [1.2.3] - 2026-01-01

### Added
- New thing.
'

make_repo "$tmp/ok" "1.2.3" "$changelog_ok"
run_case "matching tag" 0 "ok: tag v1.2.3" v1.2.3 "$tmp/ok"

run_case "tag differs from Cargo.toml" 1 "does not match Cargo.toml" v1.2.4 "$tmp/ok"

make_repo "$tmp/no-section" "1.2.3" '# Changelog

## [Unreleased]

- Not released yet.
'
run_case "CHANGELOG without the section" 1 "has no '## [1.2.3]' section" v1.2.3 "$tmp/no-section"

make_repo "$tmp/empty-section" "1.2.3" '# Changelog

## [1.2.3] - 2026-01-01

## [1.2.2] - 2025-12-01

- Previous version.
'
run_case "empty section" 1 "is empty" v1.2.3 "$tmp/empty-section"

run_case "invalid tag" 2 "invalid tag" 1.2.3 "$tmp/ok"
run_case "tag without patch" 2 "invalid tag" v1.2 "$tmp/ok"
run_case "no arguments" 2 "Usage:"
run_case "missing root" 2 "not found" v1.2.3 "$tmp/does-not-exist"

# A similar version does not match: [1.2.30] is not the v1.2.3 section, and the
# dot of the version is not a regex wildcard ([1x2x3] does not match either).
make_repo "$tmp/similar" "1.2.3" '# Changelog

## [1.2.30] - 2026-01-02

- Another version.

## [1x2x3] - 2026-01-01

- Not even a version.
'
run_case "similar section does not match" 1 "has no '## [1.2.3]' section" v1.2.3 "$tmp/similar"

# Pre-release: tag and Cargo.toml with a suffix, section with the same suffix.
make_repo "$tmp/pre" "1.3.0-beta.1" '# Changelog

## [1.3.0-beta.1] - 2026-01-01

- Beta.
'
run_case "matching pre-release" 0 "ok: tag v1.3.0-beta.1" v1.3.0-beta.1 "$tmp/pre"

# Only [workspace.package] counts: a stray version = in an earlier section
# must not be read as the workspace version.
mkdir -p "$tmp/other-section"
cat >"$tmp/other-section/Cargo.toml" <<'EOF'
[workspace]
members = ["apps/orbit"]

[profile.release]
version = "9.9.9"

[workspace.package]
version = "1.2.3"
EOF
printf '%s\n' "$changelog_ok" >"$tmp/other-section/CHANGELOG.md"
run_case "ignores version outside workspace.package" 0 "ok: tag v1.2.3" v1.2.3 "$tmp/other-section"

if [[ "$failures" -ne 0 ]]; then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases passed"
