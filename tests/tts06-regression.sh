#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
base=${EVIDENCE_DIR:?请指定仓库外的空目录}
mkdir -p "$base"
base=$(CDPATH= cd -- "$base" && pwd)
project="taleshelf-tts06-regression-$(date +%s)-$$"
override=$(mktemp)
printf '%s\n' 'services:' '  api:' '    environment:' '      TALESHELF_TTS_ALLOW_HTTP_HOSTS: catalog-fixture' '  worker:' '    environment:' '      TALESHELF_TTS_ALLOW_HTTP_HOSTS: catalog-fixture' 'networks:' '  default:' '    ipam:' '      config:' "        - subnet: ${CI_SMOKE_NETWORK_SUBNET:-10.231.124.0/24}" > "$override"
export TALESHELF_SMOKE_SOURCE="$root"
compose() {
    docker compose --env-file "$root/.env.example" -p "$project" -f "$root/compose.yaml" -f "$root/ci/smoke.compose.yaml" -f "$override" "$@"
}
cleanup() {
    compose logs --no-color worker > "$base/worker.log" 2>&1 || true
    compose down --volumes --remove-orphans
    rm -f "$override"
}
trap cleanup EXIT HUP INT TERM
compose build migrate gateway
compose up -d --wait --wait-timeout 120
for container in $(compose ps -q); do
    binding=$(docker inspect "$container" --format '{{json .HostConfig.PortBindings}}')
    printf '%s %s\n' "$container" "$binding"
    [ "$binding" = '{}' ] || [ "$binding" = 'null' ]
done
git rev-parse HEAD
docker run --rm -v "$base:/evidence" taleshelf-ci-rust:1.88.0 ffmpeg -v error -f lavfi -i anullsrc=r=24000:cl=mono -t 0.2 -c:a libmp3lame -y /evidence/synthetic.mp3
docker run --rm --network "${project}_default" --network-alias catalog-fixture -v "$root:/source:ro" -v "$base:/evidence:ro" python:3.13-slim python3 -u -I /source/tests/tts06-regression.py
