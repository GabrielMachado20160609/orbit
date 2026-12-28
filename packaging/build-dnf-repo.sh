#!/usr/bin/env bash
# Builds the Orbit dnf repository for GitHub Pages.
#
# Usage: packaging/build-dnf-repo.sh <file.rpm> <output-dir>
#
# Requires rpmsign, createrepo_c and gpg. The private signing key comes from the
# RPM_SIGNING_KEY variable (ASCII-armored key, no passphrase). The RPM is signed,
# so is the repository metadata (repomd.xml), and the public key is published
# alongside as RPM-GPG-KEY-orbit, so that dnf can verify both.
set -euo pipefail

rpm_file=${1:?missing .rpm file argument}
out=${2:?missing output directory argument}

if [ -z "${RPM_SIGNING_KEY:-}" ]; then
  echo "RPM_SIGNING_KEY is not set; without the key the repository is not published." >&2
  exit 1
fi

script_dir=$(cd "$(dirname "$0")" && pwd)
export GNUPGHOME
GNUPGHOME=$(mktemp -d)
trap 'rm -rf "$GNUPGHOME"' EXIT

printf '%s\n' "$RPM_SIGNING_KEY" | gpg --batch --quiet --import
key_id=$(gpg --batch --with-colons --list-secret-keys | awk -F: '/^sec/ { print $5; exit }')
if [ -z "$key_id" ]; then
  echo "RPM_SIGNING_KEY does not contain a private key." >&2
  exit 1
fi

repo="$out/rpm"
mkdir -p "$repo/x86_64"
version=$(rpm -qp --queryformat '%{VERSION}-%{RELEASE}.%{ARCH}' "$rpm_file")
target="$repo/x86_64/orbit-$version.rpm"
cp "$rpm_file" "$target"

rpmsign --addsign \
  --define "_gpg_name $key_id" \
  --define "_gpg_path $GNUPGHOME" \
  "$target"

gpg --batch --armor --export "$key_id" > "$repo/RPM-GPG-KEY-orbit"

# Check the signature with the published public key, as dnf will.
rpmdb=$(mktemp -d)
rpm --dbpath "$rpmdb" --import "$repo/RPM-GPG-KEY-orbit"
rpm --dbpath "$rpmdb" --checksig "$target" | tee /dev/stderr | grep -q "signatures OK"
rm -rf "$rpmdb"

createrepo_c --quiet "$repo"
gpg --batch --yes --armor --detach-sign --local-user "$key_id" \
  --output "$repo/repodata/repomd.xml.asc" "$repo/repodata/repomd.xml"

cp "$script_dir/orbit.repo" "$repo/orbit.repo"
touch "$out/.nojekyll"
echo "dnf repository ready at $repo (orbit-$version)."
