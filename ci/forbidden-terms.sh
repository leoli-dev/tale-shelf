#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
pattern='\b(cost|costs|price|pricing|budget|quota|quotas|funding|micros|currency|tariff|receipt|settlement|billing)\b'
hits=$(mktemp)
trap 'rm -f "$hits"' EXIT HUP INT TERM
grep -RniE "$pattern" src web/src api migrations > "$hits" || [ "$?" -eq 1 ]
if [ -s ci/forbidden-terms.allow ]; then
  while IFS=: read -r path regex; do
    [ -n "$path" ] && [ -n "$regex" ] || continue
    # Exceptions are scoped to a file and reviewed as source changes.
    awk -v p="$path:" -v r="$regex" 'index($0,p)!=1 || $0 !~ r' "$hits" > "$hits.next"
    mv "$hits.next" "$hits"
  done < ci/forbidden-terms.allow
fi
if [ -s "$hits" ]; then cat "$hits" >&2; exit 1; fi
echo 'Forbidden terms: passed'
