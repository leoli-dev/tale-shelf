#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external assets/design directory}"
: "${EVIDENCE_DIR:?Set an external evidence directory}"
mkdir -p "$EVIDENCE_DIR"
export TALESHELF_BROWSER_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT" TALESHELF_SMOKE_SOURCE="$root"
project=taleshelf-ux06-browser-$(date +%s)-$$
compose="docker compose --env-file $root/.env.example -p $project -f $root/compose.yaml -f $root/compose.mock-tts.yml -f $root/ci/smoke.compose.yaml -f $root/tests/browser/core-01.compose.yaml -f $root/tests/browser/ux-06.compose.yaml"
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
cleanup(){
  $compose logs --no-color > "$EVIDENCE_DIR/services.log" 2>&1 || true
  $compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1
  docker ps -a --filter "label=com.docker.compose.project=$project" --format '{{.Names}}' > "$EVIDENCE_DIR/remaining-containers.txt"
  docker volume ls --filter "label=com.docker.compose.project=$project" --format '{{.Name}}' > "$EVIDENCE_DIR/remaining-volumes.txt"
  docker network ls --filter "label=com.docker.compose.project=$project" --format '{{.Name}}' > "$EVIDENCE_DIR/remaining-networks.txt"
}
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t taleshelf-ux06-thorium "$root/tests/browser"
$compose up -d --wait --wait-timeout 120
docker inspect $($compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do case "$binding" in *' {}'|*' null') ;; *) echo "Unexpected host binding" >&2; exit 1;; esac; done < "$EVIDENCE_DIR/port-bindings.txt"
run_browser(){ docker run --rm --name "$project-thorium" --network "$project"_default --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" taleshelf-ux06-thorium node /source/tests/browser/ux-06-voice-language.cjs "$1"; }
run_browser setup
$compose stop worker api
docker run --rm --name "$project-seed" --network none -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$project"_state:/data/state python:3.13-slim python -I /source/tests/browser/ux-06-seed.py
$compose up -d --wait --wait-timeout 120 api worker
run_browser verify
