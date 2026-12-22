#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external assets/design directory}"
: "${EVIDENCE_DIR:?Set EVIDENCE_DIR to an empty external directory}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
case "$EVIDENCE_DIR/" in "$(dirname "$common")/"*) echo 'Evidence must be outside the repository' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence directory must be empty' >&2; exit 2; }
export TALESHELF_SMOKE_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT" TALESHELF_ENABLE_FAKE_TTS=1
project=taleshelf-ux05-$(date +%s)-$$
image=taleshelf-ux05-thorium:local
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.156.0/24}" > "$EVIDENCE_DIR/network.yaml"
compose(){ docker compose --env-file "$root/.env.example" -p "$project" -f "$root/compose.yaml" -f "$root/compose.mock-tts.yml" -f "$root/ci/smoke.compose.yaml" -f "$root/tests/browser/tts-09.compose.yaml" -f "$EVIDENCE_DIR/network.yaml" "$@"; }
cleanup(){
 code=$?;trap - EXIT HUP INT TERM
 compose logs --no-color > "$EVIDENCE_DIR/services.log" 2>&1 || true
 compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
 docker ps -aq --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-containers.txt"
 docker volume ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-volumes.txt"
 docker network ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-networks.txt"
 for kind in containers volumes networks;do [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1;done
 printf '%s\n' "$code" > "$EVIDENCE_DIR/exit.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" rev-parse HEAD^{tree} > "$EVIDENCE_DIR/source-tree.txt"
git -C "$root" status --porcelain > "$EVIDENCE_DIR/source-status.txt"
compose config > "$EVIDENCE_DIR/compose-resolved.yaml"
compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target shell-checks -t "$image" "$root/tests/browser"
compose up -d --wait --wait-timeout 120
for container in $(compose ps -q);do
 binding=$(docker inspect "$container" --format '{{json .HostConfig.PortBindings}}')
 printf '%s %s\n' "$container" "$binding" >> "$EVIDENCE_DIR/port-bindings.txt"
 [ "$binding" = '{}' ] || [ "$binding" = 'null' ] || { echo 'Unexpected host binding' >&2;exit 1; }
done
docker network inspect "${project}_default" --format '{{.Internal}}' > "$EVIDENCE_DIR/internal-network.txt"
[ "$(cat "$EVIDENCE_DIR/internal-network.txt")" = true ]
docker run --rm --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" "$image" node /source/tests/browser/ux-05-settings.cjs
if [ "${RUN_CORE05:-0}" = 1 ];then
 : "${AA_REFERENCE_DIR:=$DESIGN_ROOT/../implementation/ui-v2/acceptance/screenshots}"
 mkdir -p "$EVIDENCE_DIR/core05"
 docker run --rm --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence/core05 -e SOURCE_SHA="$(git -C "$root" rev-parse HEAD)" -e SOURCE_TREE_CLEAN="$(if [ -z "$(git -C "$root" status --porcelain)" ];then printf true;else printf false;fi)" -e AA_REFERENCE_SOURCE="$AA_REFERENCE_DIR" -e CORE05_REPORT_REFERENCE_MISMATCHES="${CORE05_REPORT_REFERENCE_MISMATCHES:-}" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" -v "$AA_REFERENCE_DIR:/aa-reference:ro" "$image" sh -ec 'node --test /source/tests/browser/core-05-evidence.test.cjs && node /source/tests/browser/core-05-reading.cjs'
fi
