#!/usr/bin/env bash
# Installs orbit-server on Linux by automating the steps in docs/SERVER.md
# (Installation): dedicated user, release binary with verified SHA256SUMS and
# signature, sample config.toml, and systemd unit.
#
# Usage: sudo bash packaging/install-server.sh [version]
#        sudo bash packaging/install-server.sh --update-helper-only
#   version is optional (e.g. 0.89.0 or v0.89.0); without it, the latest
#   release is used. It can also come from the ORBIT_VERSION variable.
#   --update-helper-only installs only the root systemd update helper units
#   (orbit-server-update.path and .service) without touching an existing
#   orbit-server.service, config.toml, or binary.
#
# Safe to run twice: it does not overwrite an existing config.toml and keeps
# the previous binary as orbit-server.anterior.
# It does not pair or start the service: it only shows the next commands.
set -euo pipefail

REPO="cpracideli/orbit"
SERVICE_USER="orbit"
BIN_PATH="/usr/local/bin/orbit-server"
CONFIG_DIR="/etc/orbit-server"
CONFIG_PATH="$CONFIG_DIR/config.toml"
UNIT_PATH="/etc/systemd/system/orbit-server.service"
UPDATE_PATH_UNIT="/etc/systemd/system/orbit-server-update.path"
UPDATE_SERVICE_UNIT="/etc/systemd/system/orbit-server-update.service"
PROJECTS_DIR="/home/orbit/projects"
UPDATE_HELPER_ONLY=0

die() {
    echo "error: $*" >&2
    exit 1
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    echo "Usage: sudo bash packaging/install-server.sh [version]"
    echo "       sudo bash packaging/install-server.sh --update-helper-only"
    echo "  version is optional (e.g. 0.89.0); without it, the latest release is installed."
    echo "  --update-helper-only  installs only the systemd update helper units without overwriting orbit-server.service."
    exit 0
fi

if [[ "${1:-}" == "--update-helper-only" ]]; then
    if [[ $# -gt 1 ]]; then
        die "--update-helper-only does not take additional arguments."
    fi
    UPDATE_HELPER_ONLY=1
fi

[[ "$(uname -s)" == "Linux" ]] || die "this installer only supports Linux."
[[ $EUID -eq 0 ]] || die "run with sudo: sudo bash packaging/install-server.sh"

if command -v curl >/dev/null; then
    download() { curl -fsSL -o "$2" "$1"; }
elif command -v wget >/dev/null; then
    download() { wget -q -O "$2" "$1"; }
else
    download() { die "neither curl nor wget was found; install one of them to download the release."; }
fi

# Repository files: use the local ones when the script runs from a clone;
# otherwise, download the same files from the main branch.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RAW_BASE="https://raw.githubusercontent.com/$REPO/main"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

fetch_repo_file() {
    # $1 = path in the repo, $2 = destination
    # Only trust local files when the script is in packaging/ (a clone);
    # loose in /tmp, ../ could contain files from another user.
    if [[ "${SCRIPT_DIR##*/}" == "packaging" && -f "$SCRIPT_DIR/../$1" ]]; then
        cp "$SCRIPT_DIR/../$1" "$2"
    else
        download "$RAW_BASE/$1" "$2" || die "could not download $1 from $RAW_BASE."
    fi
}

install_update_helper() {
    fetch_repo_file "packaging/orbit-server-update.path" "$TMP_DIR/orbit-server-update.path"
    fetch_repo_file "packaging/orbit-server-update.service" "$TMP_DIR/orbit-server-update.service"
    install -m 0644 "$TMP_DIR/orbit-server-update.path" "$UPDATE_PATH_UNIT"
    install -m 0644 "$TMP_DIR/orbit-server-update.service" "$UPDATE_SERVICE_UNIT"
}

if [[ $UPDATE_HELPER_ONLY -eq 1 ]]; then
    [[ -x "$BIN_PATH" ]] || die "$BIN_PATH was not found; install orbit-server first."
    install_update_helper
    if command -v systemctl >/dev/null; then
        systemctl daemon-reload
        systemctl enable --now orbit-server-update.path
    fi
    echo "Update helper units installed at $UPDATE_PATH_UNIT and $UPDATE_SERVICE_UNIT."
    echo "Existing $UNIT_PATH and $CONFIG_PATH were not modified."
    echo "No published release up to v0.108.0 includes apply-update: on those versions, update the"
    echo "orbit-server binary first (docs/SERVER.md, Manual update). Restarting an older published"
    echo "build does not enable remote updates and drops active sessions."
    echo "A build that supports remote updates detects the helper on the next update check,"
    echo "without a restart."
    exit 0
fi

case "$(uname -m)" in
    aarch64 | arm64) ASSET="orbit-server-linux-arm64" ;;
    x86_64 | amd64) ASSET="orbit-server-linux-x86_64" ;;
    *) die "unsupported architecture: $(uname -m) (expected arm64 or x86_64)." ;;
esac

VERSION="${1:-${ORBIT_VERSION:-}}"
if [[ -n "$VERSION" ]]; then
    BASE_URL="https://github.com/$REPO/releases/download/v${VERSION#v}"
else
    BASE_URL="https://github.com/$REPO/releases/latest/download"
fi

command -v gpg >/dev/null || die "gpg was not found; install gnupg to verify the release signature."
command -v sha256sum >/dev/null || die "sha256sum was not found; install coreutils."
if ! command -v curl >/dev/null && ! command -v wget >/dev/null; then
    die "neither curl nor wget was found; install one of them to download the release."
fi

echo "Downloading $ASSET from $BASE_URL ..."
download "$BASE_URL/$ASSET" "$TMP_DIR/$ASSET" || die "failed to download $ASSET."
download "$BASE_URL/SHA256SUMS" "$TMP_DIR/SHA256SUMS" || die "failed to download SHA256SUMS."
download "$BASE_URL/SHA256SUMS.asc" "$TMP_DIR/SHA256SUMS.asc" || die "failed to download SHA256SUMS.asc."
fetch_repo_file "docs/release-key.asc" "$TMP_DIR/release-key.asc"
fetch_repo_file "packaging/orbit-server.service" "$TMP_DIR/orbit-server.service"

# Signature first: SHA256SUMS is only trusted if its signature verifies
# against the project's public key (docs/release-key.asc).
echo "Verifying the SHA256SUMS signature ..."
mkdir -m 0700 "$TMP_DIR/gnupg"
gpg --homedir "$TMP_DIR/gnupg" --batch --quiet --import "$TMP_DIR/release-key.asc" \
    || die "could not import docs/release-key.asc."
gpg --homedir "$TMP_DIR/gnupg" --batch --verify "$TMP_DIR/SHA256SUMS.asc" "$TMP_DIR/SHA256SUMS" \
    || die "the SHA256SUMS signature is NOT valid; nothing was installed."

echo "Verifying the SHA-256 of $ASSET ..."
EXPECTED="$(awk -v asset="$ASSET" '$2 == asset { print $1 }' "$TMP_DIR/SHA256SUMS")"
[[ -n "$EXPECTED" ]] || die "$ASSET is not listed in the signed SHA256SUMS; nothing was installed."
ACTUAL="$(sha256sum "$TMP_DIR/$ASSET" | awk '{ print $1 }')"
[[ "$ACTUAL" == "$EXPECTED" ]] || die "the SHA-256 of $ASSET does not match; nothing was installed."

# Dedicated user, outside the docker group (Coolify controls Docker).
if id "$SERVICE_USER" >/dev/null 2>&1; then
    echo "User $SERVICE_USER already exists."
else
    echo "Creating user $SERVICE_USER ..."
    useradd -m -s /bin/bash "$SERVICE_USER"
fi
if id -nG "$SERVICE_USER" | tr ' ' '\n' | grep -qx docker; then
    die "user $SERVICE_USER is in the docker group; remove it from the group (gpasswd -d $SERVICE_USER docker) and run again."
fi

mkdir -p "$CONFIG_DIR"
# /home/orbit belongs to the orbit user: create the directory as that user,
# without a root chown (a symlink there would make root hand its target to orbit).
runuser -u "$SERVICE_USER" -- mkdir -p "$PROJECTS_DIR" \
    || die "user $SERVICE_USER could not create $PROJECTS_DIR; check the directory owner."

# Only keep the previous binary if it changed: running again does not erase the rollback.
if [[ -f "$BIN_PATH" ]] && ! cmp -s "$BIN_PATH" "$TMP_DIR/$ASSET"; then
    cp -p "$BIN_PATH" "$BIN_PATH.anterior"
    echo "Previous binary kept at $BIN_PATH.anterior."
fi
install -m 0755 "$TMP_DIR/$ASSET" "$BIN_PATH"
echo "Installed: $("$BIN_PATH" --version)"

if [[ -f "$CONFIG_PATH" ]]; then
    echo "$CONFIG_PATH already exists; left unchanged."
else
    cat >"$CONFIG_PATH" <<'EOF'
relay_url = "https://your-relay.example.com"
server_name = "Oracle ARM"
allowed_roots = ["/home/orbit/projects"]
# Optional: omit or set to 0 for no artificial session limit
# max_sessions = 0
# default_shell = "/bin/bash"
# Optional: the request queue resumes on its own after the server restarts (default: comes back paused)
# resume_queue_after_restart = true

[[workspace]]
name = "orbit"
path = "/home/orbit/projects/orbit"
EOF
    chown "root:$SERVICE_USER" "$CONFIG_PATH"
    chmod 0640 "$CONFIG_PATH"
    echo "Sample config created at $CONFIG_PATH (edit relay_url before starting)."
fi

install -m 0644 "$TMP_DIR/orbit-server.service" "$UNIT_PATH"
install_update_helper
if command -v systemctl >/dev/null; then
    systemctl daemon-reload
fi
echo "Unit installed at $UNIT_PATH (service not started)."
echo "Update helper units installed at $UPDATE_PATH_UNIT and $UPDATE_SERVICE_UNIT."

cat <<EOF

Next steps (docs/SERVER.md):
  1. Edit $CONFIG_PATH (relay_url, server_name, allowed_roots).
  2. Log in to the agents as the $SERVICE_USER user:
       sudo -iu $SERVICE_USER
       export CLAUDE_CONFIG_DIR=\$HOME/.claude
       claude login   # and codex login, agy auth login
       exit
  3. Start the service:
       sudo systemctl enable --now orbit-server orbit-server-update.path
       sudo systemctl status orbit-server
  4. Pair a device:
       sudo -u $SERVICE_USER ORBIT_SERVER_SOCKET=/run/orbit-server/orbit-server.sock orbit-server pair
EOF
