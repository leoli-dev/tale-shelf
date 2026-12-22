#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to external assets/design directory}"
EVIDENCE_DIR=${EVIDENCE_DIR:?请指定仓库外的空目录}
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-tts03-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml -f $root/tests/browser/tts-02.compose.yaml"
network_override=$(mktemp)
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.73.0/24}" > "$network_override"
compose="$compose -f $network_override"
cleanup(){ $compose logs --no-color worker > "$EVIDENCE_DIR/worker.log" 2>&1 || true; $compose down --volumes --remove-orphans; rm -f "$network_override"; }
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-tts03-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
bindings=$(docker inspect "$($compose ps -q gateway)" --format '{{json .HostConfig.PortBindings}}')
printf 'Gateway host port bindings: %s\n' "$bindings"
[ "$bindings" = '{}' ] || [ "$bindings" = 'null' ]
docker inspect $($compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do case "$binding" in *' {}'|*' null') ;; *) echo "Unexpected host binding: $binding" >&2; exit 1;; esac; done < "$EVIDENCE_DIR/port-bindings.txt"
docker run --rm --network "$project"_default --shm-size=1g -e TTS03_BASELINE_ONLY="${TTS03_BASELINE_ONLY:-0}" -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "${TTS03_BASELINE_ROOT:-$EVIDENCE_DIR}:/baseline:ro" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-tts03-thorium node /source/tests/browser/tts-03-section-audio.cjs
[ "${TTS03_BASELINE_ONLY:-0}" = 1 ] && exit 0
docker run --rm --network none -v "$project"_state:/data/state:ro -v "$project"_media:/data/media:ro -v "$root/tests/browser/tts-03-files.py:/verify.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /verify.py
