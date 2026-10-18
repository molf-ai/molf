#!/bin/sh
set -eu
root="$(cd "$(dirname "$0")" && pwd)"
catalog="$root/Shared/Localizable.xcstrings"
work="${DERIVED_FILE_DIR:-${TMPDIR:-/tmp}}/strings-gate"
rm -rf "$work"
mkdir -p "$work"
find "$root/Shared" "$root/iOS" "$root/Widget" -name '*.swift' -not -path "$root/Shared/Bindings/*" > "$work/sources"
xargs xcrun xcstringstool extract --SwiftUI --modern-localizable-strings --legacy-localizable-strings -o "$work" < "$work/sources"
failed=0
xcrun xcstringstool print "$catalog" | sort -u > "$work/keys"
: > "$work/literal"
for data in "$work"/*.stringsdata; do
  [ -e "$data" ] || continue
  source=$(plutil -extract source raw "$data")
  for table in $(plutil -extract tables raw "$data"); do
    count=$(plutil -extract "tables.$table" raw "$data")
    i=0
    while [ "$i" -lt "$count" ]; do
      key=$(plutil -extract "tables.$table.$i.key" raw "$data")
      if grep -qxF "$key" "$work/keys"; then
        echo "$key" >> "$work/literal"
      else
        line=$(plutil -extract "tables.$table.$i.location.startingLine" raw "$data")
        echo "$source:$line: error: \"$key\" is shown as a literal; name it by a key of Localizable.xcstrings"
        failed=1
      fi
      i=$((i + 1))
    done
  done
done
{ xargs cat < "$work/sources" | grep -oE '\.[a-z][A-Za-z0-9]*' | cut -c2-; cat "$work/literal"; } | sort -u > "$work/named"
while read -r key; do
  case "$key" in
    [a-z]*[!A-Za-z0-9]* | [!a-z]*)
      echo "$catalog: error: key \"$key\" is not lowerCamelCase, so it has no symbol"
      failed=1
      ;;
  esac
done < "$work/keys"
for key in $(comm -23 "$work/keys" "$work/named"); do
  echo "$catalog: error: \"$key\" is shown nowhere"
  failed=1
done
exit $failed
