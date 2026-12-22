#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${EVIDENCE_DIR:?Set an empty private evidence directory outside the repository}"
: "${DESIGN_ROOT:?Set the external assets/design directory}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
repository=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
case "$EVIDENCE_DIR/" in "$repository/"*) echo 'Evidence must be outside the repository' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence directory must be empty' >&2; exit 2; }
export EVIDENCE_DIR DESIGN_ROOT FE17_SOURCE="$root"
project="taleshelf-fe17-$(date +%s)-$$"
compose() { docker compose -p "$project" -f "$root/tests/browser/fe-17-word-follow.compose.yaml" "$@"; }
cleanup() {
 code=$?; trap - EXIT HUP INT TERM
 compose logs --no-color web > "$EVIDENCE_DIR/services.log" 2>&1 || true
 compose down -v --remove-orphans > "$EVIDENCE_DIR/cleanup.log" 2>&1 || code=1
 printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/source.patch"
compose config > "$EVIDENCE_DIR/compose-resolved.yaml"
compose build browser
compose up -d web
compose run --rm browser
