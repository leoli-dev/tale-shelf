#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to external assets/design directory}"
EVIDENCE_DIR=${EVIDENCE_DIR:?请指定仓库外的空目录}
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-tts02-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml -f $root/tests/browser/tts-02.compose.yaml"
network_override=$(mktemp)
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.62.0/24}" > "$network_override"
compose="$compose -f $network_override"
cleanup(){ $compose logs --no-color worker > "$EVIDENCE_DIR/worker.log" 2>&1 || true; docker rm -f "$project-monitor" >/dev/null 2>&1 || true; $compose down --volumes --remove-orphans; rm -f "$network_override"; }
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-tts02-thorium "$root/tests/browser"
$compose up -d --scale worker=2 --wait --wait-timeout 120
bindings=$(docker inspect "$($compose ps -q gateway)" --format '{{json .HostConfig.PortBindings}}')
printf 'Gateway host port bindings: %s\n' "$bindings"
[ "$bindings" = '{}' ] || [ "$bindings" = 'null' ]
docker inspect $($compose ps -q worker) --format '{{.Id}} {{.State.Status}} {{.Config.Image}}' > "$EVIDENCE_DIR/worker-containers.txt"
docker run -d --rm --name "$project-monitor" --network none -v "$project"_state:/data/state:ro -v "$project"_media:/data/media:ro -v "$root/tests/browser/tts-02-monitor.py:/monitor.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /monitor.py monitor >/dev/null
browser(){ docker run --rm --network "$project"_default --shm-size=1g -e LANG=C.UTF-8 -e LC_ALL=C.UTF-8 -e NODE_PATH=/work/node_modules -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -e PHASE="$1" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-tts02-thorium node /source/tests/browser/tts-02-queue.cjs; }
if [ "${TTS02_MAINTENANCE_ONLY:-0}" = 1 ]; then
  browser maintenance
  $compose logs --no-color worker > "$EVIDENCE_DIR/worker.log"
  docker run --rm --network none -v "$project"_state:/data/state:ro -v "$project"_media:/data/media:ro -v "$root/tests/browser/tts-02-monitor.py:/monitor.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /monitor.py maintenance
  exit 0
fi
browser seed
# SIGKILL stops both actual worker processes during a pending chunk, without a graceful boundary.
$compose stop -t 0 worker
docker run --rm --network none -v "$project"_state:/data/state:ro -v "$project"_media:/data/media:ro -v "$root/tests/browser/tts-02-monitor.py:/monitor.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /monitor.py snapshot
$compose up -d --scale worker=2 worker
browser recover
$compose logs --no-color worker > "$EVIDENCE_DIR/worker.log"
docker run --rm --network none -v "$project"_state:/data/state:ro -v "$root/tests/browser/tts-02-monitor.py:/monitor.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /monitor.py verify
browser focused
docker run --rm --network none -v "$project"_state:/data/state:ro -v "$project"_media:/data/media:ro -v "$root/tests/browser/tts-02-monitor.py:/monitor.py:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /monitor.py fixes
