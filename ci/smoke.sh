#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
project=${CI_PROJECT:-taleshelf-core01-smoke-$(date +%s)-$$}
case "$project" in taleshelf-*smoke*) ;; *) echo 'Unsafe smoke project name' >&2; exit 2;; esac
compose="docker compose -p $project -f $root/compose.yaml -f $root/compose.mock-tts.yml -f $root/ci/smoke.compose.yaml"
export TALESHELF_SMOKE_SOURCE=${CI_SOURCE:-$root}
network_override=
if [ -n "${CI_SMOKE_NETWORK_SUBNET:-}" ]; then
  network_override=$(mktemp)
  printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "$CI_SMOKE_NETWORK_SUBNET" > "$network_override"
  compose="$compose -f $network_override"
fi
cleanup(){ $compose down --volumes --remove-orphans; if [ -n "$network_override" ]; then rm -f "$network_override"; fi; }
trap cleanup EXIT HUP INT TERM
$compose build migrate gateway mock-tts
$compose up -d --wait --wait-timeout 120
docker inspect $($compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}'
for container in $($compose ps -q); do
  binding=$(docker inspect "$container" --format '{{json .HostConfig.PortBindings}}')
  [ "$binding" = '{}' ] || [ "$binding" = 'null' ] || { echo 'Unexpected published port' >&2; exit 1; }
done
cat "$root/ci/smoke.py" "$root/ci/minimax-smoke.py" "$root/ci/xai-smoke.py" "$root/ci/voicestudio-smoke.py" "$root/ci/tts16-smoke.py" "$root/ci/stt-smoke.py" | docker run --rm -i --user 10001:10001 --network "$project"_default -v "$project"_state:/stt-fixture-state -v "$project"_media:/stt-fixture-media python:3.13-slim python3 -I -
