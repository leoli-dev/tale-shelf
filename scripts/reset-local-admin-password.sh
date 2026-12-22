#!/bin/sh
set -eu

if [ "$#" -ne 0 ]; then
    printf '用法 %s\n适用于命名卷部署。先在 .env 设置 TALESHELF_BOOTSTRAP_ADMIN_PASSWORD，详见 docs/deployment.md。\n' "$0" >&2
    exit 2
fi

cd "$(dirname "$0")/.."
exec docker compose -p "${COMPOSE_PROJECT_NAME:-taleshelf}" --env-file .env \
  -f compose.yaml -f compose.override.yml run --rm --no-deps -T --pull never --entrypoint /bin/sh api -ec '
  test -n "${TALESHELF_BOOTSTRAP_ADMIN_PASSWORD:-}" || { echo "请在 .env 设置初始密码并检查私有叠加配置，详见 docs/deployment.md。" >&2; exit 1; }
  printf "%s\n" "$TALESHELF_BOOTSTRAP_ADMIN_PASSWORD" | taleshelf admin reset-password
'
