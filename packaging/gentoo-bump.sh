#!/usr/bin/env bash
# Legt das Gentoo-ebuild für eine veröffentlichte Version an (Kopie des neuesten) und trägt die
# Prüfsummen der beiden Distfiles ins Manifest ein: Quelltext-Archiv des Tags und Crate-Archiv
# aus dem Release. Aufruf nach dem Release:  packaging/gentoo-bump.sh 0.2.0
# Liegt das Crate-Archiv schon lokal vor, kann es mit CRATES_TARBALL=PFAD übergeben werden.
# Braucht: curl, b2sum, sha512sum.
set -euo pipefail

v=${1:?Version angeben, z. B. 0.2.0}
repo=${GITHUB_REPOSITORY:-zerox80/qemu-manager}
root=$(cd "$(dirname "$0")/.." && pwd)
dir=$root/app-emulation/qemu-manager
ebuild=$dir/qemu-manager-$v.ebuild

if [[ ! -e $ebuild ]]; then
	latest=$(ls "$dir"/qemu-manager-*.ebuild | sort -V | tail -n 1)
	cp "$latest" "$ebuild"
	echo "neu: ${ebuild#"$root"/} (aus ${latest##*/})"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

src=qemu-manager-$v.tar.gz
crates=qemu-manager-$v-crates.tar.xz
curl -fsSL -o "$tmp/$src" "https://github.com/$repo/archive/refs/tags/v$v.tar.gz"
if [[ -n ${CRATES_TARBALL:-} ]]; then
	cp "$CRATES_TARBALL" "$tmp/$crates"
else
	curl -fsSL -o "$tmp/$crates" "https://github.com/$repo/releases/download/v$v/$crates"
fi

manifest=$dir/Manifest
touch "$manifest"
for f in "$src" "$crates"; do
	grep -v "^DIST $f " "$manifest" > "$tmp/Manifest" || true
	printf 'DIST %s %s BLAKE2B %s SHA512 %s\n' "$f" "$(stat -c %s "$tmp/$f")" \
		"$(b2sum "$tmp/$f" | cut -d' ' -f1)" "$(sha512sum "$tmp/$f" | cut -d' ' -f1)" >> "$tmp/Manifest"
	sort -o "$manifest" "$tmp/Manifest"
done
echo "Manifest aktualisiert: ${manifest#"$root"/}"
