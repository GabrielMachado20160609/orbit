#!/usr/bin/env bash
# Uninstalls orbit-server as installed by packaging/install-server.sh (or by
# the manual steps in docs/SERVER.md): stops and disables the systemd service
# and removes the unit and the binary.
#
# Usage: sudo bash packaging/uninstall-server.sh [--purge] [--yes] [--dry-run]
#   --purge    also deletes the configuration (/etc/orbit-server), the state
#              (/var/lib/orbit-server: identity, paired devices, push and
#              queue) and the update helper state
#              (/var/lib/orbit-server-update). Without --purge, they are left
#              intact for a reinstall.
#   --yes, -y  does not ask (non-interactive confirmation). With --purge, the
#              combination --purge --yes confirms the deletion.
#   --dry-run  only shows the plan; stops and deletes nothing.
#
# Without --yes, asks for confirmation in the terminal; with --purge, asks you
# to type DELETE. Safe to run twice: whatever is already gone is just reported.
# Never deletes the orbit user, /home/orbit, the projects or the agent logins,
# not even with --purge. Only touches the fixed paths below; if one of them is
# a symlink to somewhere else, refuses to delete the target.
#
# ORBIT_UNINSTALL_ROOT (tests): prefixes every path with that directory, does
# not call systemctl and does not require root. Do not use on a real install.
set -euo pipefail

PURGE=0
ASSUME_YES=0
DRY_RUN=0

usage() {
    echo "Usage: sudo bash packaging/uninstall-server.sh [--purge] [--yes] [--dry-run]"
    echo "  --purge    also deletes /etc/orbit-server, /var/lib/orbit-server and /var/lib/orbit-server-update"
    echo "  --yes, -y  does not ask (with --purge, confirms the deletion)"
    echo "  --dry-run  only shows the plan; stops and deletes nothing"
}

die() {
    echo "error: $*" >&2
    exit 1
}

for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        --yes | -y) ASSUME_YES=1 ;;
        --dry-run) DRY_RUN=1 ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown option: $arg" >&2
            usage >&2
            exit 2
            ;;
    esac
done

ROOT="${ORBIT_UNINSTALL_ROOT:-}"
if [[ -n "$ROOT" ]]; then
    # Test prefix: absolute, without ".." and never the real root.
    [[ "$ROOT" == /* ]] || die "ORBIT_UNINSTALL_ROOT must be an absolute path: $ROOT"
    [[ "$ROOT" != "/" ]] || die "ORBIT_UNINSTALL_ROOT cannot be /."
    case "/$ROOT/" in
        */../*) die "ORBIT_UNINSTALL_ROOT cannot contain ..: $ROOT" ;;
    esac
    ROOT="${ROOT%/}"
fi

# Fixed install paths (docs/SERVER.md and packaging/install-server.sh).
# Nothing here comes from an argument: only these known places are deleted.
BIN_PATH="$ROOT/usr/local/bin/orbit-server"
BIN_BACKUP="$ROOT/usr/local/bin/orbit-server.anterior"
BIN_PREVIOUS="$ROOT/usr/local/bin/orbit-server.previous"
UNIT_PATH="$ROOT/etc/systemd/system/orbit-server.service"
UPDATE_PATH_UNIT="$ROOT/etc/systemd/system/orbit-server-update.path"
UPDATE_SERVICE_UNIT="$ROOT/etc/systemd/system/orbit-server-update.service"
DROPIN_DIR="$ROOT/etc/systemd/system/orbit-server.service.d"
DROPIN_PATH="$DROPIN_DIR/claude.conf"
WANTS_LINK="$ROOT/etc/systemd/system/multi-user.target.wants/orbit-server.service"
UPDATE_WANTS_LINK="$ROOT/etc/systemd/system/multi-user.target.wants/orbit-server-update.path"
CONFIG_DIR="$ROOT/etc/orbit-server"
STATE_DIR="$ROOT/var/lib/orbit-server"
UPDATE_STATE_DIR="$ROOT/var/lib/orbit-server-update"
RUNTIME_DIR="$ROOT/run/orbit-server"

[[ "$(uname -s)" == "Linux" ]] || die "this uninstaller only supports Linux."
if [[ $DRY_RUN -eq 0 && -z "$ROOT" && $EUID -ne 0 ]]; then
    die "run with sudo: sudo bash packaging/uninstall-server.sh"
fi

# Refuse to delete through a symlink: the target may belong to another install.
refuse_symlink() {
    # $1 = path, $2 = description
    if [[ -L "$1" ]]; then
        die "$2 is a symlink ($1 -> $(readlink "$1")); refusing to delete the target. Remove it manually if that is what you want."
    fi
}

# Checks before any change: a known path with unexpected content stops the
# script instead of deleting blindly.
if [[ -e "$BIN_PATH" && ! -f "$BIN_PATH" && ! -L "$BIN_PATH" ]]; then
    die "$BIN_PATH exists but is not a file; leaving it alone."
fi
if [[ -f "$UNIT_PATH" && ! -L "$UNIT_PATH" ]] && ! grep -q 'orbit-server' "$UNIT_PATH"; then
    die "$UNIT_PATH does not look like the orbit-server unit; leaving it alone."
fi
if [[ $PURGE -eq 1 ]]; then
    refuse_symlink "$CONFIG_DIR" "the configuration directory"
    refuse_symlink "$STATE_DIR" "the state directory"
    refuse_symlink "$UPDATE_STATE_DIR" "the update helper state directory"
fi
refuse_symlink "$RUNTIME_DIR" "the runtime directory"

show_path() {
    # $1 = path, $2 = what happens to it
    if [[ -e "$1" || -L "$1" ]]; then
        echo "  $2: $1"
    else
        echo "  already absent: $1"
    fi
}

echo "orbit-server uninstall plan:"
if [[ -n "$ROOT" ]]; then
    echo "  (test prefix ORBIT_UNINSTALL_ROOT=$ROOT; systemctl will not be called)"
elif command -v systemctl >/dev/null; then
    echo "  stop and disable: orbit-server systemd service"
else
    echo "  systemctl was not found; only the files will be removed"
fi
show_path "$UNIT_PATH" "remove unit"
show_path "$UPDATE_PATH_UNIT" "remove update helper path unit"
show_path "$UPDATE_SERVICE_UNIT" "remove update helper service unit"
show_path "$DROPIN_PATH" "remove known drop-in"
show_path "$BIN_PATH" "remove binary"
show_path "$BIN_BACKUP" "remove previous binary (rollback)"
show_path "$BIN_PREVIOUS" "remove previous binary backup (self-update rollback)"
show_path "$RUNTIME_DIR" "remove runtime directory (socket)"
if [[ $PURGE -eq 1 ]]; then
    show_path "$CONFIG_DIR" "DELETE configuration (--purge)"
    show_path "$STATE_DIR" "DELETE state (--purge): identity, devices, push, queue"
    show_path "$UPDATE_STATE_DIR" "DELETE update helper state (--purge)"
else
    echo "  keep: $CONFIG_DIR (configuration; use --purge to delete)"
    echo "  keep: $STATE_DIR (state; use --purge to delete)"
fi
echo "  never deleted: orbit user, /home/orbit, projects and agent logins"

if [[ $DRY_RUN -eq 1 ]]; then
    echo "Dry run: nothing was stopped or deleted."
    exit 0
fi

# Confirmation: interactive by default; --yes is the non-interactive form.
if [[ $ASSUME_YES -eq 0 ]]; then
    [[ -t 0 ]] || die "no terminal to confirm; run again with --yes if you are sure."
    if [[ $PURGE -eq 1 ]]; then
        echo "--purge permanently deletes configuration and state (without the identity,"
        echo "every device has to pair again)."
        read -r -p "Type DELETE to confirm: " reply
        [[ "$reply" == "DELETE" ]] || die "confirmation does not match; nothing was done."
    else
        read -r -p "Continue? [y/N] " reply
        case "$reply" in
            y | Y | yes | Yes | YES) ;;
            *) die "canceled; nothing was done." ;;
        esac
    fi
fi

# Stop and disable the service before removing the unit and the binary.
if [[ -z "$ROOT" ]] && command -v systemctl >/dev/null; then
    systemctl stop orbit-server-update.path orbit-server-update.service >/dev/null 2>&1 || true
    systemctl disable orbit-server-update.path >/dev/null 2>&1 || true
    if systemctl is-active --quiet orbit-server; then
        echo "Stopping the orbit-server service ..."
        systemctl stop orbit-server || die "could not stop the service; nothing was removed."
    fi
    if systemctl is-active --quiet orbit-server; then
        die "the service is still active; nothing was removed."
    fi
    # disable also removes the multi-user.target.wants link. If the unit is
    # already gone, disable fails and the link is handled below.
    systemctl disable orbit-server >/dev/null 2>&1 || true
fi

remove_file() {
    # $1 = path, $2 = description. Symlink: deletes only the link.
    if [[ -L "$1" ]]; then
        rm -f -- "$1"
        echo "Removed (link only, target kept): $1"
    elif [[ -f "$1" ]]; then
        rm -f -- "$1"
        echo "Removed: $1"
    elif [[ -e "$1" ]]; then
        die "$2 exists but is neither a file nor a link: $1; leaving it alone."
    else
        echo "Already absent: $1"
    fi
}

remove_file "$UNIT_PATH" "the unit"
remove_file "$UPDATE_PATH_UNIT" "update helper path unit"
remove_file "$UPDATE_SERVICE_UNIT" "update helper service unit"
remove_file "$DROPIN_PATH" "the drop-in"
# The drop-in directory is only removed if empty: other people's drop-ins stay.
if [[ -d "$DROPIN_DIR" && ! -L "$DROPIN_DIR" ]]; then
    if rmdir -- "$DROPIN_DIR" 2>/dev/null; then
        echo "Removed: $DROPIN_DIR"
    else
        echo "Kept (has other files): $DROPIN_DIR"
    fi
fi
# Enable link that disable did not remove: only removed if it points to the unit.
if [[ -L "$WANTS_LINK" ]]; then
    case "$(readlink "$WANTS_LINK")" in
        "$UNIT_PATH" | ../orbit-server.service | /etc/systemd/system/orbit-server.service)
            rm -f -- "$WANTS_LINK"
            echo "Removed: $WANTS_LINK"
            ;;
        *)
            echo "Kept (points elsewhere): $WANTS_LINK -> $(readlink "$WANTS_LINK")"
            ;;
    esac
fi

if [[ -L "$UPDATE_WANTS_LINK" ]]; then
    case "$(readlink "$UPDATE_WANTS_LINK")" in
        "$UPDATE_PATH_UNIT" | ../orbit-server-update.path | /etc/systemd/system/orbit-server-update.path)
            rm -f -- "$UPDATE_WANTS_LINK"
            echo "Removed: $UPDATE_WANTS_LINK"
            ;;
        *)
            echo "Kept (points elsewhere): $UPDATE_WANTS_LINK -> $(readlink "$UPDATE_WANTS_LINK")"
            ;;
    esac
fi

if [[ -z "$ROOT" ]] && command -v systemctl >/dev/null; then
    systemctl daemon-reload || true
    systemctl reset-failed orbit-server orbit-server-update.path orbit-server-update.service >/dev/null 2>&1 || true
fi

remove_file "$BIN_PATH" "the binary"
remove_file "$BIN_BACKUP" "the previous binary"
remove_file "$BIN_PREVIOUS" "previous binary backup"

# Runtime is ephemeral (socket): systemd already removes it on stop; it is only
# left over if the service ran outside systemd. Symlinks were refused above.
if [[ -d "$RUNTIME_DIR" ]]; then
    rm -rf -- "$RUNTIME_DIR"
    echo "Removed: $RUNTIME_DIR"
else
    echo "Already absent: $RUNTIME_DIR"
fi

remove_dir_purge() {
    # $1 = exact expected path, $2 = description. rm -rf only on these three.
    case "$1" in
        "$ROOT/etc/orbit-server" | "$ROOT/var/lib/orbit-server" | "$ROOT/var/lib/orbit-server-update") ;;
        *) die "unexpected path for --purge: $1" ;;
    esac
    refuse_symlink "$1" "$2"
    if [[ -d "$1" ]]; then
        rm -rf -- "$1"
        echo "Deleted (--purge): $1"
    elif [[ -e "$1" ]]; then
        die "$2 exists but is not a directory: $1; leaving it alone."
    else
        echo "Already absent: $1"
    fi
}

if [[ $PURGE -eq 1 ]]; then
    remove_dir_purge "$CONFIG_DIR" "the configuration directory"
    remove_dir_purge "$STATE_DIR" "the state directory"
    remove_dir_purge "$UPDATE_STATE_DIR" "the update helper state directory"
else
    echo "Kept: $CONFIG_DIR and $STATE_DIR (a reinstall reuses them; --purge deletes them)."
fi

echo "Uninstall complete. The orbit user, /home/orbit and projects were not touched."
