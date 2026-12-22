#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external TaleShelf assets/design directory}"
EVIDENCE_DIR=${EVIDENCE_DIR:?请指定仓库外的空目录}
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-core03-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml"
network_override=
if [ -n "${CI_SMOKE_NETWORK_SUBNET:-}" ]; then
 network_override=$(mktemp)
 printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "$CI_SMOKE_NETWORK_SUBNET" > "$network_override"
 compose="$compose -f $network_override"
fi
cleanup(){ $compose down --volumes --remove-orphans; if [ -n "$network_override" ]; then rm -f "$network_override"; fi; }
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-core03-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
docker run --rm --network "$project"_default --shm-size=1g -e LANG=C.UTF-8 -e LC_ALL=C.UTF-8 -e NODE_PATH=/work/node_modules -e EVIDENCE_DIR=/evidence -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-core03-thorium node /source/tests/browser/core-03-import.cjs
