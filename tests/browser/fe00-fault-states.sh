#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${EVIDENCE_DIR:?Set EVIDENCE_DIR to an empty external directory}"
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external assets/design directory}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
repository=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
case "$EVIDENCE_DIR/" in "$repository/"*) echo 'Evidence must be outside repository' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence directory must be empty' >&2; exit 2; }
project=taleshelf-fe00-faults-$(date +%s)-$$
image=taleshelf-fe00-faults-thorium:local
export TALESHELF_SMOKE_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
printf 'services:\n  api:\n    environment:\n      TALESHELF_ORIGIN: https://gateway\n  gateway:\n    environment:\n      TALESHELF_HOST: gateway\nnetworks:\n  default:\n    internal: true\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.190.0/24}" > "$EVIDENCE_DIR/network.yaml"
compose() { docker compose --env-file "$root/.env.example" -p "$project" -f "$root/compose.yaml" -f "$root/compose.mock-tts.yml" -f "$root/ci/smoke.compose.yaml" -f "$root/tests/browser/tts-09.compose.yaml" -f "$EVIDENCE_DIR/network.yaml" "$@"; }
cleanup() {
 code=$?; trap - EXIT HUP INT TERM
 docker rm -f "$project-browser" >/dev/null 2>&1 || true
 compose logs --no-color > "$EVIDENCE_DIR/services.log" 2>&1 || true
 compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
 docker ps -aq --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-containers.txt"
 docker volume ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-volumes.txt"
 docker network ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-networks.txt"
 for kind in containers volumes networks; do [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1; done
 printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" diff HEAD > "$EVIDENCE_DIR/source.patch"
compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t "$image" "$root/tests/browser"
docker image inspect "$image" --format '{{.Id}}' > "$EVIDENCE_DIR/browser-image.txt"
compose up -d --wait --wait-timeout 120
docker inspect $(compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do case "$binding" in *' {}'|*' null') ;; *) exit 1;; esac; done < "$EVIDENCE_DIR/port-bindings.txt"
docker network inspect "${project}_default" --format '{{.Internal}}' > "$EVIDENCE_DIR/internal-network.txt"
[ "$(cat "$EVIDENCE_DIR/internal-network.txt")" = true ]
docker run --rm --name "$project-browser" --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e EVIDENCE_DIR=/evidence -e FE00_CATALOG_ONLY="${FE00_CATALOG_ONLY:-}" -e FE00_GENERATION_ONLY="${FE00_GENERATION_ONLY:-}" -e FE00_REGEN_ONLY="${FE00_REGEN_ONLY:-}" -e FE00_VIEWER_READER_ONLY="${FE00_VIEWER_READER_ONLY:-}" \
 -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" "$image" node /source/tests/browser/fe00-fault-states.cjs
