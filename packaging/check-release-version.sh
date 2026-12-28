#!/usr/bin/env bash
# Checks that a release tag (vX.Y.Z) matches the workspace version in
# Cargo.toml and that CHANGELOG.md has a non-empty section for it.
#
# Usage: bash packaging/check-release-version.sh <tag> [repo-root]
#   tag        e.g. v0.93.0 (pre-releases too: v0.94.0-beta.1)
#   repo-root  optional; default: the folder above this script
#
# Exits with 0 when everything matches, 1 when the tag differs from Cargo.toml
# or the CHANGELOG section is missing, and 2 on a usage error (invalid tag,
# missing file, version not found). CI runs this on v* tags (check job of
# .github/workflows/ci.yml), before any release is published.
set -euo pipefail

die() {
    echo "error: $*" >&2
    exit 1
}

usage() {
    echo "Usage: bash packaging/check-release-version.sh <tag> [repo-root]" >&2
    echo "  tag in the vX.Y.Z format, for example v0.93.0" >&2
    exit 2
}

tag="${1:-}"
[[ -n "$tag" ]] || usage
[[ $# -le 2 ]] || usage

if [[ ! "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?$ ]]; then
    echo "error: invalid tag: '$tag' (expected vX.Y.Z, e.g. v0.93.0)" >&2
    exit 2
fi
version="${tag#v}"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="${2:-$(dirname "$script_dir")}"
cargo_toml="$root/Cargo.toml"
changelog="$root/CHANGELOG.md"

[[ -f "$cargo_toml" ]] || { echo "error: $cargo_toml not found" >&2; exit 2; }
[[ -f "$changelog" ]] || { echo "error: $changelog not found" >&2; exit 2; }

# The version that counts is the one in [workspace.package]; the packages use
# version.workspace = true and dependencies have their own versions, so only
# the version = "..." line inside that section matters.
cargo_version="$(
    awk '
        /^\[workspace\.package\][[:space:]]*$/ { in_section = 1; next }
        /^\[/ { in_section = 0 }
        in_section && /^version[[:space:]]*=/ {
            line = $0
            sub(/^version[[:space:]]*=[[:space:]]*"/, "", line)
            sub(/".*$/, "", line)
            print line
            exit
        }
    ' "$cargo_toml"
)"

if [[ -z "$cargo_version" ]]; then
    echo "error: no version in [workspace.package] of $cargo_toml" >&2
    exit 2
fi

if [[ "$cargo_version" != "$version" ]]; then
    die "tag $tag does not match Cargo.toml: [workspace.package] version = \"$cargo_version\" (expected \"$version\"); fix the version or recreate the tag"
fi

# Section in the Keep a Changelog format: "## [X.Y.Z] - YYYY-MM-DD" (the date
# is optional here). The prefix is compared literally, without a regex, so the
# dots of the version do not match any character. The section needs some
# content before the next "## " heading.
section_state="$(
    awk -v heading="## [$version]" '
        index($0, heading) == 1 {
            rest = substr($0, length(heading) + 1)
            if (rest == "" || rest ~ /^[[:space:]]/) { found = 1; next }
        }
        found && /^## / { exit }
        found && /[^[:space:]]/ { content = 1 }
        END {
            if (!found) print "missing"
            else if (!content) print "empty"
            else print "ok"
        }
    ' "$changelog"
)"

case "$section_state" in
    ok) ;;
    empty)
        die "the '## [$version]' section of CHANGELOG.md is empty; describe the release changes or remove the tag"
        ;;
    *)
        die "CHANGELOG.md has no '## [$version]' section; add the release section (moving [Unreleased]) or recreate the tag"
        ;;
esac

echo "ok: tag $tag = Cargo.toml $cargo_version, with a '## [$version]' section in CHANGELOG.md"
