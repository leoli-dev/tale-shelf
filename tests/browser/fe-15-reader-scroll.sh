#!/bin/sh
set -eu
: "${FE15_BASE:?请指定可用的对比版本}"
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${EVIDENCE_DIR:?Set EVIDENCE_DIR outside the repository}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
repository=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
case "$EVIDENCE_DIR/" in "$repository/"*) echo 'Evidence must be outside the repository' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence directory must be empty' >&2; exit 2; }
export EVIDENCE_DIR FE15_SOURCE="$root"
export FE15_SOURCE_HEAD="$(git -C "$root" rev-parse HEAD)" FE15_SOURCE_TREE="$(git -C "$root" write-tree)"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/source.patch"
project="taleshelf-fe15-$(date +%s)-$$"
export FE15_BROWSER_IMAGE="taleshelf-fe15-thorium:$project"
compose() { docker compose -p "$project" -f "$root/tests/browser/fe-15-reader-scroll.compose.yaml" "$@"; }
cleanup() { code=$?; trap - EXIT HUP INT TERM; compose logs --no-color web baseline > "$EVIDENCE_DIR/services.log" 2>&1 || true; compose down -v --remove-orphans > "$EVIDENCE_DIR/cleanup.log" 2>&1 || true; exit "$code"; }
trap cleanup EXIT HUP INT TERM
# A source snapshot in an owned Docker volume, never a second Git worktree.
git -C "$root" archive "$FE15_BASE" | compose run --rm -T --no-deps --workdir /baseline baseline tar --skip-old-files -xf -
git -C "$root" rev-parse "$FE15_BASE" > "$EVIDENCE_DIR/baseline-sha.txt"
compose build browser
compose up -d web baseline
compose run --rm browser
