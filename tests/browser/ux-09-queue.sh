#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set external design root}"
: "${EVIDENCE_DIR:?Set empty external evidence directory}"
mkdir -p "$EVIDENCE_DIR"
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || exit 2
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT" TALESHELF_SMOKE_SOURCE="$root"
project=taleshelf-ux09-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml -f $root/tests/browser/tts-02.compose.yaml"
printf 'networks:\n  default:\n    internal: true\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.209.0/24}" > "$EVIDENCE_DIR/network.yaml"
compose="$compose -f $EVIDENCE_DIR/network.yaml"
cleanup(){
 code=$?; trap - EXIT HUP INT TERM
 $compose logs --no-color > "$EVIDENCE_DIR/services.log" 2>&1 || true
 $compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
 for kind in container volume network; do docker "$kind" ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-$kind.txt"; [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1; done
 printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/source.patch"
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
$compose build migrate gateway
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-ux09-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
# Freeze all worker work for reproducible historical and active UI specimens.
$compose stop worker
bindings=$(docker inspect "$($compose ps -q gateway)" --format '{{json .HostConfig.PortBindings}}')
printf '%s\n' "$bindings" > "$EVIDENCE_DIR/port-bindings.txt"
[ "$bindings" = '{}' ] || [ "$bindings" = null ]
browser(){ docker run --rm --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence -e PHASE="$1" -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-ux09-thorium node /source/tests/browser/ux-09-queue.cjs; }
browser setup
$compose stop api
docker run --rm --network none -v "${project}_state:/data/state" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /source/tests/browser/ux-09-seed.py
$compose up -d --wait --wait-timeout 120 api
browser verify
$compose up -d --wait --wait-timeout 120 worker
browser live
browser overlap
