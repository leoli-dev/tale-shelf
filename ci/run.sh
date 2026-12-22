#!/bin/sh
set -eu
# Runs inside docker:cli; CI_SOURCE is an absolute path on the Docker host.
: "${CI_SOURCE:?Set CI_SOURCE to the absolute host checkout path}"
: "${CI_GIT_DIR:?Set CI_GIT_DIR to git rev-parse --absolute-git-dir}"
: "${CI_GIT_COMMON:?Set CI_GIT_COMMON to git rev-parse --path-format=absolute --git-common-dir}"
case "$CI_GIT_DIR" in
  "$CI_GIT_COMMON"|"$CI_GIT_COMMON"/*) gitdir="/repo-git${CI_GIT_DIR#"$CI_GIT_COMMON"}" ;;
  *) echo 'Git directory must be inside the mounted common directory' >&2; exit 2 ;;
esac
project="taleshelf-ci-$(cat /proc/sys/kernel/random/uuid | cut -c1-12)"
CI_CACHE_NAME=${CI_CACHE_NAME:-$project}
export CI_SOURCE CI_CACHE_NAME
compose="docker compose -p $project -f /tmp/taleshelf-source/ci/compose.yaml"
cleanup() {
  $compose down --remove-orphans || true
  docker volume rm "$project"_work "$project"_fixtures "$project"-smoke-input >/dev/null 2>&1 || true
  if [ "$CI_CACHE_NAME" = "$project" ]; then
    docker volume rm "$project"-registry "$project"-target >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT HUP INT TERM
case "${1:-all}" in all|rust|web|contract|smoke) group=${1:-all};; *) echo '用法  ci/run.sh [all|rust|web|contract|smoke]' >&2; exit 2;; esac
if [ "$group" != smoke ]; then
  docker volume create "$CI_CACHE_NAME-registry" >/dev/null
  docker volume create "$CI_CACHE_NAME-target" >/dev/null
fi
build_inputs='Cargo.toml Cargo.lock rust-toolchain.toml Dockerfile .dockerignore LICENSE NOTICE THIRD_PARTY_NOTICES.md licenses src migrations api tests web ci scripts compose.yaml compose.storage.yaml compose.prebuilt.yaml .env.example compose.mock-tts.yml deploy'
# Worktree bytes are used, but only indexed files may enter build contexts or workspace.
# Fail for new, unignored inputs rather than silently testing a partial working tree.
git -c safe.directory=/source --git-dir="$gitdir" --work-tree=/source ls-files --others --exclude-standard -- $build_inputs > /tmp/untracked
if [ -s /tmp/untracked ]; then
  echo 'Untracked build inputs: add them to the Git index before running checks:' >&2
  cat /tmp/untracked >&2
  exit 1
fi
mkdir /tmp/taleshelf-source
git -c safe.directory=/source --git-dir="$gitdir" --work-tree=/source ls-files -z --cached -- $build_inputs > /tmp/indexed
[ -s /tmp/indexed ] || { echo 'No indexed build inputs found' >&2; exit 1; }
xargs -0 -n 1 sh -ec '
  path="/source/$1"
  while [ "$path" != /source ]; do
    if [ -L "$path" ]; then echo "Symbolic links are not allowed in CI inputs: $1" >&2; exit 1; fi
    path=${path%/*}
  done
  [ -f "/source/$1" ] || { echo "Missing or non-regular CI input: $1" >&2; exit 1; }
  mkdir -p "/tmp/taleshelf-source/$(dirname "$1")"
  cp -P "/source/$1" "/tmp/taleshelf-source/$1"
' sh < /tmp/indexed
if [ -n "$(find /tmp/taleshelf-source -type l -print -quit)" ]; then
  echo 'Symbolic link found in CI snapshot' >&2; exit 1
fi
if [ "$group" != smoke ]; then
  tar -cf /tmp/taleshelf-source.tar -C /tmp/taleshelf-source .
  $compose run --rm -T prepare < /tmp/taleshelf-source.tar
fi
if [ "$group" = all ] || [ "$group" = rust ] || [ "$group" = contract ]; then
  $compose build rust
fi
if [ "$group" = all ] || [ "$group" = rust ] || [ "$group" = contract ]; then
  # Snapshots can predate cached Cargo fingerprints even when their contents
  # differ. Serialize users of this target across the entire Rust phase, then
  # invalidate only our own crate while keeping dependency and registry caches.
  # Optional opt-in parallelism cap for memory-constrained hosts: an empty
  # value would break cargo, so the flag is only added when set.
  set --
  if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
    set -- "$@" -e "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"
  fi
  if [ -n "${RUST_TEST_THREADS:-}" ]; then
    set -- "$@" -e "RUST_TEST_THREADS=$RUST_TEST_THREADS"
  fi
  $compose run --rm "$@" -e "CI_RUST_GROUP=$group" rust flock /target/.ci-rust-phase.lock sh -ec '
    cargo clean --locked -p taleshelf
    if [ "$CI_RUST_GROUP" = all ] || [ "$CI_RUST_GROUP" = rust ]; then
      sh ci/forbidden-terms.sh
      cargo fmt --all -- --check
      cargo check --locked
      cargo clippy --locked --all-targets -- -D warnings
      cargo test --locked
      cargo fmt --manifest-path tests/mock-tts/Cargo.toml -- --check
      cargo clippy --locked --manifest-path tests/mock-tts/Cargo.toml --all-targets -- -D warnings
      cargo test --locked --manifest-path tests/mock-tts/Cargo.toml
    fi
    if [ "$CI_RUST_GROUP" = all ] || [ "$CI_RUST_GROUP" = contract ]; then
      cargo test --locked export_contract_fixtures
    fi
  '
fi
if [ "$group" = all ] || [ "$group" = rust ]; then
  $compose run --rm python python3 -I tests/export_legacy_test.py
  (
    cd /tmp/taleshelf-source
    TALESHELF_RELEASE=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
    TALESHELF_BIND_ADDRESS=192.168.1.20 TALESHELF_HOST=taleshelf.home.arpa \
    TALESHELF_ORIGIN=https://taleshelf.home.arpa:8443 \
      docker compose --env-file .env.example -f compose.yaml -f compose.storage.yaml \
      -f compose.prebuilt.yaml config --format json > /tmp/nas-config.json
    $compose run --rm -T python python3 -I ci/nas-preflight.py < /tmp/nas-config.json
  )
fi
if [ "$group" = all ] || [ "$group" = contract ]; then
  $compose run --rm node sh -ec 'cd web; npm ci; npm run api:check; cd ../ci; npm ci --ignore-scripts; node contract.mjs'
fi
if [ "$group" = all ] || [ "$group" = web ]; then
  $compose run --rm node sh -ec '
    node --check scripts/api-index/reader.js
    node scripts/api-index/build.mjs > /dev/null
    cd web; npm ci; cd ..
    sh ci/fe-guard.sh
    node ci/fe-guard-test.mjs
    cd web
    npm run api:check -- /workspace/api/openapi.yaml
    npm run typecheck
    npm test
    npm run build
    cmp ../LICENSE dist/licenses/TaleShelf.txt
    cmp ../NOTICE dist/licenses/NOTICE.txt
  '
fi
if [ "$group" = all ] || [ "$group" = smoke ]; then
  CI_SOURCE=$CI_SOURCE CI_PROJECT=$project-smoke sh /tmp/taleshelf-source/ci/smoke.sh
fi
