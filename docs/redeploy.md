# 从源码升级与回退

[首次部署](deployment.md) · [备份与离线恢复](backup-restore.md) · [NAS 离线迁移](nas-lan.md)

下面的流程保留现有 Compose 实例的数据、密钥环和 HTTPS 身份。维护前先固定正在运行的版本、构建新应用及网关，并在隔离副本上演练。停写后再进行冷备、迁移和验收。使用预构建 NAS 镜像的实例，请以新包的完整提交号和对应镜像替代本地构建，保持预构建配置最后加载。

## 升级前处理语音服务

- **原地更新**　保持来源、密钥、密钥环和专属根证书的两个挂载不变。已有数据库重启时保持初始管理员密码为空。
- **已有语音工厂**　迁移 0053 自动补入 Breeze TTS 2，保留现有模型设置。新模型默认不向用户开放。需要启用时，请先[单独安装并试读](factory.md#1-先在工厂端试读)，等该来源的任务全部结束后再开放权限。
- **迁移 0055 与升级风险**　迁移 0055 仅在 `tts_factory_attempts` 和 `tts_factory_deletions` 上新增两个轻量部分索引，用于消除高排队或单槽轮询期间的队列扫表与写锁争用，不改动表结构、历史迁移、业务数据或来源版本。升级仍须遵循停写与冷备流程：旧版二进制会在启动校验阶段拒绝包含未知迁移编号的数据库，切勿让旧版 API 或后台进程混连已迁移的数据库；如需回退，请按[回退流程](#回退)同时恢复升级前的冷备快照与旧版镜像。
- **迁到另一台服务器**　先按[语音工厂任务与清理检查](factory.md#更换根证书)处理所有在途和待删除的工作。完成前保留原地址、凭据和字节完全一致的证书文件。停用来源会撤销工作，不适合用来暂停接单。
- **离线恢复**　新数据库会隔离复制的工厂任务并清掉远端删除队列。清理由原站点负责。任何使用真实副本的演练，都要在启动 API 与后台进程前阻断外部服务访问，包含已排队录音的自动转写。

## 迁移 0034 之前的实例

迁移 0034 移除了通过 Colab 和 Google Drive 交换批次的旧功能。它删除旧连接、模型设置、暂存池和批次记录，保留已发布音频、来源标签、个人声音与播放状态。历史标签不能再发起远端任务，普通批量生成不受影响。

### 检查旧任务

先在旧版本上关闭新的提交入口，只让维护人员和需要完成工作的账号访问。数据库迁移位于 0025–0033 时，在隔离 Linux 容器里用只读 SQLite 连接执行以下**两条**查询。即使第一条没有结果，也要执行第二条。

```sql
SELECT u.rowid AS account, j.status, count(*) AS jobs
FROM colab_staged_jobs j LEFT JOIN users u ON u.id = j.owner_id
WHERE j.status IN ('pending_batch','dispatched','running_remote')
GROUP BY j.owner_id, j.status;

SELECT u.rowid AS account, b.status, b.cleanup_pending, count(*) AS batches
FROM colab_batches b LEFT JOIN users u ON u.id = b.owner_id
WHERE b.status IN ('uploading','waiting_colab','running_colab')
   OR b.cleanup_pending = 1
GROUP BY b.owner_id, b.status, b.cleanup_pending;
```

账号行号仅在同一快照内与 `users.rowid` 私下核对，复制后可能改变。迁移按账号报告任务和不重复的批次数。待清理可能与活动状态重叠，不要直接相加。失败的批次也可能还有未完成任务。日志中请勿记录密钥、正文、样音或远端路径。

1. 用旧版取回未收结果，或在所有者许可下取消。核对每份音频，停止外部运行器，与所有者确认失败上传、待删除文件和交换文件都已处理。重跑两条查询。任一仍有记录就暂停升级，切勿手工清标记。
2. 停止旧网关、API、所有后台进程和其他写入者。做[冷备](#停写与冷备)，保留原设置、密钥环和镜像编号。核对校验和，在禁用外联的独立卷中恢复同一份快照。迁移前后比对音频数量、摘要、播放、续听位置和账号隔离。验收期间保持停写。
3. 归档恢复被阻止时，也需在全新隔离卷中用旧版本处理。启动后台前先核实远端状态，取得已经排空的快照。失败时[回退](#回退)整套匹配的数据和镜像，切勿让旧后台进程访问迁移后的数据库。
4. 本地删除不会撤销 Google 授权，也不会清除云端文件和老备份。由对应账号所有者复查授权、撤销访问并移除残留文件。保留期内继续保护旧密钥和备份。

## 记录当前版本

以下示例在 Docker 主机的同一个 Bash 会话内分段执行。**每步确认成功再继续**。从当前版本的部署目录开始，改成实例实际使用的项目名、环境文件和全部叠加文件，使用绝对路径并保持原顺序。

目录部署使用下方示例。命名卷部署把 `site_files` 改成 `site_files=(-f "$old/compose.override.yml")`。只依赖叠加文件和默认值时，`site_env` 可为 `/dev/null`。原先由终端设置的环境变量也要保留。

```bash
old=$(pwd -P)
project=taleshelf
site_env="$old/.env"
site_files=(-f "$old/compose.storage.yaml")
umask 077
release=$(mktemp -d "$HOME/taleshelf-redeploy.XXXXXXXX")
previous() {
  docker compose -p "$project" --env-file "$site_env" \
    -f "$old/compose.yaml" "${site_files[@]}" "$@"
}
previous config --quiet
previous ps -a
```

先核对实例身份和后台数量，包括手动启动的写入者。检查数据库、媒体、备份、密钥环，以及网关的 `/data` 和 `/config`。保留原主机名、端口、来源地址和 Caddy 证书颁发机构。

```bash
api_id=$(previous ps -q api)
gateway_id=$(previous ps -q gateway)
docker inspect --format '{{range .Mounts}}{{println .Type .Source .Destination}}{{end}}' \
  "$api_id" "$gateway_id"
```

构建前，用**正在运行的容器使用的镜像编号**固定旧版本。确认每个后台进程与 API 使用同一镜像。若失败，先处理清单差异，同时保留旧源码和配置。

```bash
pin_previous() {
  local app_id gateway_image_id worker_id
  app_id=$(docker inspect --format '{{.Image}}' "$api_id") || return
  gateway_image_id=$(docker inspect --format '{{.Image}}' "$gateway_id") || return
  worker_ids=$(previous ps -q worker) || return
  [ -n "$worker_ids" ] || return 1
  for worker_id in $worker_ids; do
    [ "$(docker inspect --format '{{.Image}}' "$worker_id")" = "$app_id" ] || return 1
  done
  worker_count=$(printf '%s\n' "$worker_ids" | wc -l | tr -d ' ')
  old_app="$project-app:previous-${app_id#sha256:}"
  old_gateway="$project-gateway:previous-${gateway_image_id#sha256:}"
  docker image tag "$app_id" "$old_app" &&
    docker image tag "$gateway_image_id" "$old_gateway"
}
pin_previous
```

## 构建与演练

在部署用 Git 仓库或另一份干净的[听书架源码](https://github.com/leoli-dev/tale-shelf)中执行。核对 `origin` 指向目标仓库，检查待部署提交。本例选择 `origin/main`，用精确提交的归档作为构建目录。归档只含跟踪文件，请确认里面没有私有配置或数据。

```bash
git fetch origin
candidate_sha=$(git rev-parse --verify 'origin/main^{commit}')
candidate="$release/source"
mkdir "$candidate"
git archive --output="$release/source.tar" "$candidate_sha"
tar -xf "$release/source.tar" -C "$candidate"
new_app="$project-app:release-$candidate_sha"
new_gateway="$project-gateway:release-$candidate_sha"
docker build --target runtime -t "$new_app" "$candidate"
docker build --target gateway -t "$new_gateway" "$candidate"
docker image inspect --format '{{.Id}}' "$new_app" "$new_gateway"
```

两份镜像都应构建成功。保存 `source.tar` 和镜像编号以便回退。对外分享前先检查[再分发要求](deployment.md#再分发)。应用镜像供初始化、迁移、API 与全部后台进程共用，网关镜像包含对应 Caddy 配置。明确指定五个服务的镜像，并在站点配置之后加载。

```bash
write_images() {
  cat > "$1" <<EOF
services:
  init-volumes: {image: "$2"}
  migrate: {image: "$2"}
  api: {image: "$2"}
  worker: {image: "$2"}
  gateway: {image: "$3"}
EOF
}
write_images "$release/previous-images.yml" "$old_app" "$old_gateway"
write_images "$release/candidate-images.yml" "$new_app" "$new_gateway"
docker image save -o "$release/previous-images.tar" "$old_app" "$old_gateway"
```

Linux 目录模式选用新版本的目录叠加文件，命名卷复用自己的私有配置。复核自定义配置和网关文件，将它们与版本记录一并保护。Compose 默认按第一个配置文件解析相对路径。归档目录与原目录不同，自定义挂载源请使用绝对路径，或明确指定匹配布局的 `--project-directory`。

```bash
candidate_files=(-f "$candidate/compose.storage.yaml")
# 命名卷模式请改用 candidate_files=(-f "$old/compose.override.yml")
# 其他生效的自定义叠加文件按原顺序追加，使用绝对路径。
next() {
  docker compose -p "$project" --env-file "$site_env" \
    -f "$candidate/compose.yaml" "${candidate_files[@]}" \
    -f "$release/candidate-images.yml" "$@"
}
back() { previous -f "$release/previous-images.yml" "$@"; }
next config --quiet
next config --images
next config > "$release/candidate-compose.rendered.yaml"
```

**渲染后的配置可能含密钥和密码**，仅在受保护目录内查看。逐一对比数据库、媒体、备份、密钥环、Caddy 和自定义挂载。任何路径变化都必须符合预期，目标目录也应存在。

### 先在副本上迁移

用经过验证的旧冷备恢复临时状态目录，或用兼容的旧镜像完成[离线恢复](backup-restore.md#恢复到-linux-目录)。仅测试迁移时只需状态副本。`trial_state` 必须是**副本的绝对路径**，属主 UID 为 10001。

```bash
docker run --rm --network none \
  --mount "type=bind,src=$trial_state,dst=/data/state" "$new_app" migrate
```

全流程演练使用独立 Compose 项目、新存储、单独的密钥环和 Caddy 卷，以及不同的回环端口和匹配的 `TALESHELF_ORIGIN`。用候选镜像、虚构账号、示例书和测试音频按[首次部署](deployment.md)验收。若使用了真实数据库副本，在启动任何后台进程前阻断出站访问，以免排队任务产生费用或发送用户内容。

## 停写与冷备

在网关封闭访问，验收前保持外部客户端无法写入。停止所有使用同一存储的后台进程，包括扩容副本、独立容器、导入工具和备份任务。确认有空间容纳挂载目录的全部内容。保存原始配置、叠加文件、挂载的配置文件和源码版本，保留原权限。

以下假设密钥环位于 `/run/secrets`。单独挂载证书、密钥或网关配置时，也要备份真实路径。下面会创建受保护的部署记录。

```bash
previous stop gateway api worker
previous ps -a
mkdir -m 700 "$release/cold"
install -m 0600 "$site_env" "$release/cold/deployment.env"
previous config > "$release/cold/previous-compose.rendered.yaml"
```

用固定好的旧应用镜像和 `--volumes-from …:ro` 以只读方式挂载已停止容器的目录。保存完整的 SQLite 目录（含可能存在的 WAL、SHM）、媒体、备份暂存区、原密钥和 Caddy 身份。

```bash
cold_archive() {
  local container=$1 archive=$2
  shift 2
  docker run --rm --network none --user 0:0 --entrypoint /bin/sh \
    --volumes-from "$container:ro" \
    --mount "type=bind,src=$release/cold,dst=/snapshot" \
    "$old_app" -ec 'umask 077; archive=$1; shift
      tar -C / -cpf "/snapshot/$archive" "$@"
      tar -tf "/snapshot/$archive" >/dev/null
      cd /snapshot
      sha256sum "$archive" > "$archive.sha256"
      sha256sum -c "$archive.sha256"' sh "$archive" "$@"
}
cold_archive "$api_id" app.tar data/state data/media data/backups run/secrets
cold_archive "$gateway_id" gateway.tar data config
```

两个命令都成功、校验和正确，并已有受保护的恢复副本后继续。冷备保留文件系统布局。应用的 `restore` 命令只接收另一种[可移植归档格式](backup-restore.md)。

## 迁移与切换

保持 API、网关和后台进程停止。按顺序运行初始化与迁移，确认退出成功后再启动相同版本的其他服务。迁移报错时保持停写，先查明原因或回退。

```bash
next up --no-deps --no-build --pull never --force-recreate \
  --abort-on-container-exit --exit-code-from init-volumes init-volumes
next up --no-deps --no-build --pull never --force-recreate \
  --abort-on-container-exit --exit-code-from migrate migrate
next up -d --no-deps --no-build --pull never --force-recreate \
  --scale "worker=$worker_count" --wait --wait-timeout 120 api worker
next up -d --no-deps --no-build --pull never --force-recreate --wait gateway
next ps -a
next images
next logs --tail=100 migrate api worker gateway
```

维持访问限制，完成以下核对。

- 使用原先信任的根证书，从配置的地址做 [HTTPS 检查](deployment.md#启动检查)，应返回 204。确认 API 和所有后台进程健康，镜像编号与固定版本一致。
- 登录后检查 **阅览室** 或 **星轨琉璃** 主题、明暗模式和阅读颜色。没有单独选择的账号沿用有效的旧站点设置，缺失时采用阅览室。管理员只能改自己的显示偏好。
- 打开既有书籍和章节，播放一份已保存音频，检查续听进度。注意后台启动后可能继续之前的排队任务。

通过后开放访问，记录提交、镜像编号、源码路径、Compose 文件序列、快照和后台数量。之后使用新版本对应的 Compose 命令。

## 回退

先停止网关、API 与所有后台进程，保留失败版本的数据和日志。旧应用、旧网关、源码和配置必须对应。**只回退镜像不会撤销数据库迁移。** 如果结构已变、迁移中断或兼容性不确定，在旧程序打开 SQLite 前把完整冷备恢复到全新存储。只有已确认结构和新版本写入的数据都向后兼容，才能复用现状。

恢复快照会回到停写时刻。切换后产生的导入、编辑、播放记录和音频要另存冷备，用兼容程序单独提取或核对。已经发生的外部计费无法通过回退撤销。

以下方式适用于两种存储模式。使用空间充足的本地 Linux 文件系统解压到新目录，保留原挂载。在同一 Bash 会话内执行，或从受保护的记录中重新设置变量。旧镜像标签缺失时先运行 `docker image load -i "$release/previous-images.tar"`。

```bash
next stop gateway api worker
next ps -a
recovery=$(mktemp -d "$HOME/taleshelf-recovered.XXXXXXXX")
mkdir "$recovery/app" "$recovery/gateway"
docker run --rm --network none --user 0:0 --entrypoint /bin/sh \
  --mount "type=bind,src=$release/cold,dst=/snapshot,readonly" \
  --mount "type=bind,src=$recovery,dst=/recovery" \
  "$old_app" -ec 'cd /snapshot
    sha256sum -c app.tar.sha256 gateway.tar.sha256
    tar --numeric-owner -xpf app.tar -C /recovery/app
    tar --numeric-owner -xpf gateway.tar -C /recovery/gateway'
```

解压成功后，把以下内容保存为 `$release/recovered-storage.yml`。旧密钥环和 Caddy 证书来自快照。保留 `back` 函数中原有的站点配置。若已修改，先恢复旧文件。自定义路径按原部署调整。

```yaml
services:
  init-volumes:
    volumes:
      - &state "${TALESHELF_RECOVERED_DIR:?请设置恢复目录}/app/data/state:/data/state"
      - &media "${TALESHELF_RECOVERED_DIR}/app/data/media:/data/media"
      - &backups "${TALESHELF_RECOVERED_DIR}/app/data/backups:/data/backups"
  migrate:
    volumes: [*state]
  api:
    volumes:
      - *state
      - *media
      - *backups
      - &keys "${TALESHELF_RECOVERED_DIR}/app/run/secrets:/run/secrets:ro"
  worker:
    volumes: [*state, *media, *backups, *keys]
  gateway:
    volumes:
      - "${TALESHELF_RECOVERED_DIR}/gateway/data:/data"
      - "${TALESHELF_RECOVERED_DIR}/gateway/config:/config"
```

```bash
export TALESHELF_RECOVERED_DIR="$recovery"
recovered() { back -f "$release/recovered-storage.yml" "$@"; }
recovered config --quiet
recovered up -d --no-build --pull never --force-recreate \
  --scale "worker=$worker_count" --wait --wait-timeout 120
```

再次完成 HTTPS、账号和应用检查再开放访问。只要恢复目录仍在使用，就保留这个叠加配置。验证恢复完成前，保留更新前归档及失败版本的数据。
