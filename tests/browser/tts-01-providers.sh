#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external TaleShelf assets/design directory}"
EVIDENCE_DIR=${EVIDENCE_DIR:?请指定仓库外的空目录}
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-tts01-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml -f $root/tests/browser/tts-01.compose.yaml"
network_override=$(mktemp)
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.42.0/24}" > "$network_override"
compose="$compose -f $network_override"
cleanup(){ $compose down --volumes --remove-orphans; rm -f "$network_override"; }
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-tts01-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
bindings=$(docker inspect "$($compose ps -q gateway)" --format '{{json .HostConfig.PortBindings}}')
printf 'Gateway host port bindings: %s\n' "$bindings"
[ "$bindings" = '{}' ] || [ "$bindings" = 'null' ]
docker run --rm --network "$project"_default --shm-size=1g -e LANG=C.UTF-8 -e LC_ALL=C.UTF-8 -e NODE_PATH=/work/node_modules -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-tts01-thorium node /source/tests/browser/tts-01-providers.cjs
