#!/usr/bin/env bash
# Monta o repositório dnf do Orbit para o GitHub Pages.
#
# Uso: packaging/build-dnf-repo.sh <arquivo.rpm> <pasta-de-saída>
#
# Precisa de rpmsign, createrepo_c e gpg. A chave privada de assinatura vem da
# variável RPM_SIGNING_KEY (chave armada em ASCII, sem senha). O RPM é assinado,
# os metadados do repositório (repomd.xml) também, e a chave pública sai junto
# como RPM-GPG-KEY-orbit, para o dnf conferir os dois.
set -euo pipefail

rpm_file=${1:?informe o arquivo .rpm}
out=${2:?informe a pasta de saída}

if [ -z "${RPM_SIGNING_KEY:-}" ]; then
  echo "RPM_SIGNING_KEY não está definida; sem a chave o repositório não é publicado." >&2
  exit 1
fi

script_dir=$(cd "$(dirname "$0")" && pwd)
export GNUPGHOME
GNUPGHOME=$(mktemp -d)
trap 'rm -rf "$GNUPGHOME"' EXIT

printf '%s\n' "$RPM_SIGNING_KEY" | gpg --batch --quiet --import
key_id=$(gpg --batch --with-colons --list-secret-keys | awk -F: '/^sec/ { print $5; exit }')
if [ -z "$key_id" ]; then
  echo "RPM_SIGNING_KEY não tem uma chave privada." >&2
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

# Confere a assinatura com a chave pública que vai junto, como o dnf fará.
rpmdb=$(mktemp -d)
rpm --dbpath "$rpmdb" --import "$repo/RPM-GPG-KEY-orbit"
rpm --dbpath "$rpmdb" --checksig "$target" | tee /dev/stderr | grep -q "signatures OK"
rm -rf "$rpmdb"

createrepo_c --quiet "$repo"
gpg --batch --yes --armor --detach-sign --local-user "$key_id" \
  --output "$repo/repodata/repomd.xml.asc" "$repo/repodata/repomd.xml"

cp "$script_dir/orbit.repo" "$repo/orbit.repo"
touch "$out/.nojekyll"
echo "Repositório dnf pronto em $repo (orbit-$version)."
