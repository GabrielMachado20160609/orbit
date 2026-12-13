#!/bin/sh
# Builds target/orbit-linux-x86_64.AppImage from target/release/orbit.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

BIN="target/release/orbit"
OUT="target/orbit-linux-x86_64.AppImage"
APPDIR="target/AppDir"
TOOL="target/appimagetool-x86_64.AppImage"
TOOL_URL="${APPIMAGETOOL_URL:-https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage}"

[ -x "$BIN" ] || { echo "missing $BIN (run cargo build --release --package orbit)" >&2; exit 1; }

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps"

install -m 755 "$BIN" "$APPDIR/usr/bin/orbit"
cp packaging/orbit.desktop "$APPDIR/orbit.desktop"
cp packaging/orbit.desktop "$APPDIR/usr/share/applications/orbit.desktop"
cp assets/icons/orbit.svg "$APPDIR/orbit.svg"
cp assets/icons/orbit.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/orbit.svg"
ln -s orbit.svg "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "${0}")")"
exec "${HERE}/usr/bin/orbit" "$@"
RUN
chmod 755 "$APPDIR/AppRun"

if [ ! -x "$TOOL" ]; then
  curl -fsSL --retry 3 -o "$TOOL" "$TOOL_URL"
  chmod +x "$TOOL"
fi

rm -f "$OUT"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUT"
chmod +x "$OUT"

# Validate the produced image.
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
( cd "$TMP" && "$ROOT/$OUT" --appimage-extract >/dev/null )
R="$TMP/squashfs-root"
for f in AppRun orbit.desktop orbit.svg; do
  [ -e "$R/$f" ] || { echo "AppImage missing $f" >&2; exit 1; }
done
[ -x "$R/AppRun" ] || { echo "AppRun not executable" >&2; exit 1; }
[ -x "$R/usr/bin/orbit" ] || { echo "usr/bin/orbit missing or not executable" >&2; exit 1; }
ls -l "$OUT"
echo "AppImage OK: $OUT"
