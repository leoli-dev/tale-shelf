#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to the external assets/design directory}"
: "${EVIDENCE_DIR:?Set EVIDENCE_DIR to an empty external directory}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
repository=$(dirname "$common")
case "$EVIDENCE_DIR/" in "$repository/"*) echo 'Evidence must be outside the repository and its worktrees' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence directory must be empty' >&2; exit 2; }
case "${RECORD_VIDEO:-1}" in 0|1) ;; *) echo 'RECORD_VIDEO must be 0 or 1' >&2; exit 2;; esac

export TALESHELF_SMOKE_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-ux03-$(date +%s)-$$
image=taleshelf-ux03-thorium:local
override="$EVIDENCE_DIR/network.yaml"
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.162.0/24}" > "$override"
compose() {
  docker compose --env-file "$root/.env.example" -p "$project" \
    -f "$root/compose.yaml" -f "$root/compose.mock-tts.yml" \
    -f "$root/ci/smoke.compose.yaml" -f "$root/tests/browser/tts-09.compose.yaml" -f "$override" "$@"
}
cleanup() {
  code=$?
  trap - EXIT HUP INT TERM
  docker rm -f "$project-browser" >/dev/null 2>&1 || true
  docker rm -f "$project-artifacts" >/dev/null 2>&1 || true
  compose logs --no-color api worker mock-tts > "$EVIDENCE_DIR/services.log" 2>&1 || true
  compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
  docker ps -aq --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-containers.txt"
  docker volume ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-volumes.txt"
  docker network ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-networks.txt"
  for kind in containers volumes networks; do
    [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1
  done
  printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
  if [ -f "$EVIDENCE_DIR/report.md" ]; then
    printf '\n进程退出码 %s，最后运行阶段 %s。详见 steps.txt 和清理记录。\n' "$code" "${stage:-setup}" >> "$EVIDENCE_DIR/report.md"
  fi
  exit "$code"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/working-tree.patch"
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
printf 'worktree=%s\nDESIGN_ROOT=%s\nEVIDENCE_DIR=%s\nRECORD_VIDEO=%s\ncommand=sh tests/browser/ux-03-book.sh\n' \
  "$root" "$DESIGN_ROOT" "$EVIDENCE_DIR" "${RECORD_VIDEO:-1}" > "$EVIDENCE_DIR/commands.txt"
compose config > "$EVIDENCE_DIR/compose-resolved.yaml"
compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target https-audio -t "$image" "$root/tests/browser"
compose up -d --wait --wait-timeout 120
docker inspect $(compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do
  case "$binding" in *' {}'|*' null') ;; *) echo "Unexpected host binding: $binding" >&2; exit 1;; esac
done < "$EVIDENCE_DIR/port-bindings.txt"
docker network inspect "${project}_default" --format '{{.Internal}}' > "$EVIDENCE_DIR/internal-network.txt"
[ "$(cat "$EVIDENCE_DIR/internal-network.txt")" = true ]
browser() {
  docker run --rm --name "$project-browser" --network "${project}_default" --shm-size=1g \
    -e NODE_PATH=/work/node_modules -e LANG=C.UTF-8 -e EVIDENCE_DIR=/evidence \
    -e "PHASE=$1" -e "RECORD_VIDEO=${RECORD_VIDEO:-1}" -e "SOURCE_SHA=$(git -C "$root" rev-parse HEAD)" \
    -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" \
    "$image" node /source/tests/browser/"$1".cjs
}
stage=ux-03-book
browser ux-03-book
for file in summary.json checks.json formal-followup-390.json formal-followup-1440.json b2-focus-390.json b2-focus-1440.json; do
  [ -s "$EVIDENCE_DIR/$file" ] || { echo "Incomplete UX-03 evidence: missing $file" >&2; exit 1; }
done
case "$(cat "$EVIDENCE_DIR/checks.json")" in
  *'affected CORE-04 collapsed keyboard/cross-chapter and B2 pointer/focus suites at both widths/themes'*) ;;
  *) echo 'Incomplete UX-03 evidence: final affected CORE-04 check is absent' >&2; exit 1 ;;
esac
printf 'ux-03-book PASS\n' >> "$EVIDENCE_DIR/steps.txt"
