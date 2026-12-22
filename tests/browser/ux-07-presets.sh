#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set the external design root}"
: "${EVIDENCE_DIR:?Set an empty external evidence directory}"
mkdir -p "$EVIDENCE_DIR"
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence must be empty' >&2; exit 2; }
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT" TALESHELF_SMOKE_SOURCE="$root"
project=taleshelf-ux07-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/compose.mock-tts.yml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/tts-09.compose.yaml -f $root/tests/browser/ux-07.compose.yaml"
cleanup(){
 code=$?; trap - EXIT HUP INT TERM
 $compose logs --no-color > "$EVIDENCE_DIR/services.log" 2>&1 || true
 $compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
 docker ps -aq --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-containers.txt"
 docker volume ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-volumes.txt"
 docker network ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-networks.txt"
 for kind in containers volumes networks; do [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1; done
 printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" rev-parse 'HEAD^{tree}' > "$EVIDENCE_DIR/source-tree.txt"
git -C "$root" status --porcelain > "$EVIDENCE_DIR/source-status.txt"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/source.patch"
$compose config > "$EVIDENCE_DIR/compose-resolved.yaml"
$compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-ux07-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
docker inspect $($compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do case "$binding" in *' {}'|*' null') ;; *) echo 'Unexpected host binding' >&2; exit 1;; esac; done < "$EVIDENCE_DIR/port-bindings.txt"
docker network inspect "${project}_default" --format '{{.Internal}}' > "$EVIDENCE_DIR/internal-network.txt"
[ "$(cat "$EVIDENCE_DIR/internal-network.txt")" = true ]
printf 'focused=%s\n' "${UX07_FOCUSED:-0}" > "$EVIDENCE_DIR/mode.txt"
if [ "${UX07_FOCUSED:-0}" = 0 ]; then
 docker run --rm --name "$project-thorium" --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-ux07-thorium node /source/tests/browser/ux-07-presets.cjs
fi
mkdir "$EVIDENCE_DIR/repairs"
repair_browser(){
 docker run --rm --name "$project-thorium" --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e PHASE="$1" -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR/repairs:/evidence" taleshelf-ux07-thorium node /source/tests/browser/ux-07-repairs.cjs
}
repair_browser setup
$compose stop api worker
docker run --rm --network none -v "${project}_state:/data/state" -v "$root:/source:ro" -v "$EVIDENCE_DIR/repairs:/evidence" python:3.13-slim python3 -I /source/tests/browser/ux-07-repair-seed.py
$compose up -d --wait --wait-timeout 120 api worker
repair_browser verify
