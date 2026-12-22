#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../.." && pwd)
: "${DESIGN_ROOT:?Set DESIGN_ROOT to external assets/design}"
: "${EVIDENCE_DIR:?Set EVIDENCE_DIR to an empty external directory}"
mkdir -p "$EVIDENCE_DIR"
EVIDENCE_DIR=$(CDPATH= cd -- "$EVIDENCE_DIR" && pwd)
repository=$(dirname "$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)")
case "$EVIDENCE_DIR/" in "$repository/"*) echo 'Evidence must be outside the repository' >&2; exit 2;; esac
[ -z "$(ls -A "$EVIDENCE_DIR")" ] || { echo 'Evidence must be empty' >&2; exit 2; }
export TALESHELF_SMOKE_SOURCE="$root" TALESHELF_DESIGN_ROOT="$DESIGN_ROOT"
project=taleshelf-core06-$(date +%s)-$$
image=taleshelf-core06-thorium:local
override="$EVIDENCE_DIR/network.yaml"
printf 'networks:\n  default:\n    ipam:\n      config:\n        - subnet: "%s"\n' "${CI_SMOKE_NETWORK_SUBNET:-10.231.161.0/24}" > "$override"
compose() {
 docker compose --env-file "$root/.env.example" -p "$project" -f "$root/compose.yaml" -f "$root/compose.mock-tts.yml" -f "$root/ci/smoke.compose.yaml" -f "$root/tests/browser/tts-09.compose.yaml" -f "$override" "$@"
}
restored() {
 docker compose --env-file "$root/.env.example" -p "$project" -f "$root/compose.yaml" -f "$root/compose.mock-tts.yml" -f "$root/ci/smoke.compose.yaml" -f "$root/tests/browser/tts-09.compose.yaml" -f "$override" -f "$EVIDENCE_DIR/restore.yaml" "$@"
}
cleanup() {
 code=$?; trap - EXIT HUP INT TERM
 compose logs --no-color api worker > "$EVIDENCE_DIR/services.log" 2>&1 || true
 compose down --volumes --remove-orphans > "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1
 for suffix in restore-state restore-media restore-backups; do docker volume rm "$project-$suffix" >> "$EVIDENCE_DIR/teardown.log" 2>&1 || code=1; done
 docker ps -aq --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-containers.txt"
 docker volume ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-volumes.txt"
 docker network ls -q --filter "label=com.docker.compose.project=$project" > "$EVIDENCE_DIR/remaining-networks.txt"
 for kind in containers volumes networks; do [ ! -s "$EVIDENCE_DIR/remaining-$kind.txt" ] || code=1; done
 printf 'exit_code=%s\nproject=%s\n' "$code" "$project" > "$EVIDENCE_DIR/cleanup.txt"
 exit "$code"
}
trap cleanup EXIT HUP INT TERM
git -C "$root" rev-parse HEAD > "$EVIDENCE_DIR/source-sha.txt"
git -C "$root" diff --binary HEAD > "$EVIDENCE_DIR/source.patch"
printf '%s\n' "$project" > "$EVIDENCE_DIR/project.txt"
compose config > "$EVIDENCE_DIR/compose-resolved.yaml"
compose build migrate gateway mock-tts
docker build -f "$root/tests/browser/Dockerfile" --target https-audio -t "$image" "$root/tests/browser"
docker volume create "$project-restore-state" >/dev/null
docker volume create "$project-restore-media" >/dev/null
docker volume create "$project-restore-backups" >/dev/null
compose up -d --wait --wait-timeout 120
docker inspect $(compose ps -q) --format '{{.Name}} {{json .HostConfig.PortBindings}}' > "$EVIDENCE_DIR/port-bindings.txt"
while IFS= read -r binding; do case "$binding" in *' {}'|*' null') ;; *) echo "Unexpected host binding: $binding" >&2; exit 1;; esac; done < "$EVIDENCE_DIR/port-bindings.txt"
docker network inspect "${project}_default" --format '{{.Internal}}' > "$EVIDENCE_DIR/internal-network.txt"
[ "$(cat "$EVIDENCE_DIR/internal-network.txt")" = true ]
browser() {
 docker run --rm --network "${project}_default" --shm-size=1g -e NODE_PATH=/work/node_modules -e EVIDENCE_DIR=/evidence -e "PHASE=$1" -e "SOURCE_SHA=$(git -C "$root" rev-parse HEAD)" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" -v "$DESIGN_ROOT:/design:ro" "$image" node /source/tests/browser/core-06-backup.cjs
}
browser seed
compose stop api worker
docker run --rm --network none -v "${project}_state:/data/state" -v "$root:/source:ro" -v "$EVIDENCE_DIR:/evidence" python:3.13-slim python3 -I /source/tests/browser/core-06-migrated-seed.py
compose up -d --wait --wait-timeout 120 api worker
browser backup
compose stop api worker gateway
docker run --rm --network none --user root --entrypoint /bin/sh -v "$project-restore-state:/restore/state" -v "$project-restore-media:/restore/media" "${project}-app:local" -c 'chown 10001:10001 /restore/state /restore/media'
archive=$(cat "$EVIDENCE_DIR/archive-name.txt")
restore_attempt() {
 if docker run --rm --network none -v "$EVIDENCE_DIR:/archive:ro" -v "$project-restore-state:/restore/state" -v "$project-restore-media:/restore/media" "${project}-app:local" restore --archive "/archive/$archive" --state /restore/state --media /restore/media > "$EVIDENCE_DIR/restore-$1.json" 2> "$EVIDENCE_DIR/restore-$1.stderr"; then
  printf '0\n' > "$EVIDENCE_DIR/restore-$1.exit"
 else
  printf '1\n' > "$EVIDENCE_DIR/restore-$1.exit"
 fi
}
# Two ordinary valid offline CLI invocations share the same fresh targets.
# Exactly one may publish; the loser must preserve that successful restore.
restore_attempt one &
first=$!
restore_attempt two &
second=$!
wait "$first"
wait "$second"
one=$(cat "$EVIDENCE_DIR/restore-one.exit")
two=$(cat "$EVIDENCE_DIR/restore-two.exit")
[ "$((one + two))" = 1 ]
if [ "$one" = 0 ]; then winner=one; else winner=two; fi
cp "$EVIDENCE_DIR/restore-$winner.json" "$EVIDENCE_DIR/restore-counts.json"
# Reuse the original keyring separately; it is absent from the backup archive.
docker run --rm --network none --user root --entrypoint /bin/sh -v "${project}_state:/original:ro" -v "$project-restore-state:/restored" "${project}-app:local" -c 'cp /original/synthetic-master-ring /restored/synthetic-master-ring && chown 10001:10001 /restored/synthetic-master-ring && chmod 600 /restored/synthetic-master-ring'
printf 'volumes:\n  state:\n    external: true\n    name: %s-restore-state\n  media:\n    external: true\n    name: %s-restore-media\n  backups:\n    external: true\n    name: %s-restore-backups\n' "$project" "$project" "$project" > "$EVIDENCE_DIR/restore.yaml"
restored up -d --force-recreate --wait --wait-timeout 120
browser restored
restored stop api worker gateway
docker run --rm --network none -v "$project-restore-state:/data/state:ro" -v "$project-restore-media:/data/media:ro" -v "$EVIDENCE_DIR:/evidence" "$image" python3 -I -c 'import sqlite3,json,hashlib,pathlib,subprocess; p=sqlite3.connect("file:/data/state/app.sqlite?mode=ro",uri=True); rows=p.execute("select file_path,byte_size from audio_renditions").fetchall(); assert len(rows)==2; results=[]
for name,size in rows:
 f=pathlib.Path("/data/media")/name; assert f.stat().st_size==size; subprocess.run(["ffmpeg","-v","error","-i",str(f),"-f","null","-"],check=True); results.append({"path":name,"sha256":hashlib.sha256(f.read_bytes()).hexdigest(),"decode":"PASS"})
expected=json.loads(pathlib.Path("/evidence/migrated-storage.json").read_text()); f=json.loads(pathlib.Path("/evidence/fixture.json").read_text()); actual={"preset":p.execute("SELECT * FROM tts_presets WHERE id=?",("core06-private",)).fetchone(),"default":p.execute("SELECT * FROM book_tts_defaults WHERE book_id=?",(f["book"],)).fetchone(),"model":p.execute("SELECT * FROM tts_models WHERE id=?",(f["model"]["id"],)).fetchone()}; assert json.loads(json.dumps(actual))==expected; pathlib.Path("/evidence/restored-audio.json").write_text(json.dumps({"audio":results,"migration_storage_unchanged":True},indent=2))'
printf 'backup, checksum, Range, offline restore, revoked session, two-section playback, full FFmpeg decode PASS\n' > "$EVIDENCE_DIR/result.txt"
