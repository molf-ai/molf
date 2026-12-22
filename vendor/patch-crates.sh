#!/usr/bin/env bash
# Builds vendor/crates/<name> for every crate in vendor/patches/crates.toml:
# the `.crate` at the pinned version and checksum, unpacked, with
# vendor/patches/<name>/*.patch, if any, applied in name order. Cargo takes the
# result through `[patch.crates-io]` and cannot resolve the workspace without
# it. The dev shell runs this on entry; a stamp of the pin and the patches
# makes that free when nothing moved, and a moved patch never builds stale.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum | cut -d' ' -f1; else shasum -a 256 | cut -d' ' -f1; fi
}

awk '/^\[/ { gsub(/[][]/, ""); name = $0 }
     /^version/ { gsub(/"/, "", $3); version = $3 }
     /^checksum/ { gsub(/"/, "", $3); print name, version, $3 }' "$here/patches/crates.toml" |
  while read -r name version checksum; do
    dest="$here/crates/$name"
    # A crate may have none. The `+` form: macOS's bash 3.2 calls an empty
    # array unbound.
    patches=("$here/patches/$name"/*.patch)
    [ -e "${patches[0]}" ] || patches=()
    stamp="$({ echo "$version $checksum"; cat ${patches[@]+"${patches[@]}"} "$here/patches/lints.toml"; } | sha256)"
    if [ "$(cat "$dest/.patched" 2>/dev/null || true)" = "$stamp" ]; then
      continue
    fi

    # Cargo's own download when it has one; crates.io otherwise.
    crate="$(ls "${CARGO_HOME:-$HOME/.cargo}"/registry/cache/*/"$name-$version.crate" 2>/dev/null | head -1 || true)"
    if [ -z "$crate" ]; then
      crate="$(mktemp)"
      trap 'rm -f "$crate"' EXIT
      curl -fsSL "https://static.crates.io/crates/$name/$name-$version.crate" -o "$crate"
    fi
    if [ "$(sha256 <"$crate")" != "$checksum" ]; then
      echo "vendor/patch-crates.sh: $name $version: checksum mismatch in $crate" >&2
      exit 1
    fi

    rm -rf "$dest"
    mkdir -p "$dest"
    tar -xzf "$crate" -C "$dest" --strip-components=1
    for patch in ${patches[@]+"${patches[@]}"}; do
      patch -d "$dest" -p1 -s <"$patch"
    done
    cat "$here/patches/lints.toml" >>"$dest/Cargo.toml"
    echo "$stamp" >"$dest/.patched"
    echo "vendor/crates/$name: $version, ${#patches[@]} patch(es)"
  done

# What an earlier pin had built here, as its stamp says, and this one does not
# name.
for built in "$here"/crates/*/.patched; do
  [ -e "$built" ] || continue
  dest="${built%/.patched}"
  if ! grep -qxF "[${dest##*/}]" "$here/patches/crates.toml"; then
    rm -rf "$dest"
    echo "vendor/crates/${dest##*/}: no longer pinned, removed"
  fi
done
