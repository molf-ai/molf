#!/bin/sh
set -eu
app="$(cd "$(dirname "$0")/App" && pwd)"
catalog="$app/Localizable.xcstrings"
work="${DERIVED_FILE_DIR:-${TMPDIR:-/tmp}}/strings-gate"
rm -rf "$work"
mkdir -p "$work"
find "$app" -name '*.swift' -not -path "$app/Bindings/*" > "$work/sources"
xargs xcrun xcstringstool extract --SwiftUI --modern-localizable-strings --legacy-localizable-strings -o "$work" < "$work/sources"
failed=0
for data in "$work"/*.stringsdata; do
  [ -e "$data" ] || continue
  source=$(plutil -extract source raw "$data")
  for table in $(plutil -extract tables raw "$data"); do
    count=$(plutil -extract "tables.$table" raw "$data")
    i=0
    while [ "$i" -lt "$count" ]; do
      key=$(plutil -extract "tables.$table.$i.key" raw "$data")
      line=$(plutil -extract "tables.$table.$i.location.startingLine" raw "$data")
      echo "$source:$line: error: \"$key\" is shown as a literal; name it by a key of Localizable.xcstrings"
      failed=1
      i=$((i + 1))
    done
  done
done
for key in $(xcrun xcstringstool print "$catalog"); do
  if ! echo "$key" | grep -qE '^[a-z][A-Za-z0-9]*$'; then
    echo "$catalog: error: key \"$key\" is not lowerCamelCase, so it has no symbol"
    failed=1
  elif ! xargs grep -qE "\\.$key\\b" < "$work/sources"; then
    echo "$catalog: error: \"$key\" is shown nowhere"
    failed=1
  fi
done
exit $failed
