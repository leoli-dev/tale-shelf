# NAS 内网迁移与验收

[中文首页](../README.md) · [首次安装](deployment.md) · [备份与恢复](backup-restore.md) · [升级与回退](redeploy.md)

适用于已有 TaleShelf 实例迁往专用 Debian amd64 VM，使用 rootful Docker Engine、Compose 插件、Python 3 和 util-linux。目标为系统盘加两块独立 ext4 数据盘，固定私网 IPv4 和内网 DNS。新装空库走首次安装流程。以下命令分阶段执行，任一步失败都先停下排查。迁移不需要开发 override 或 mock 服务。

## 在构建机准备发布包

从已审核且包含部署文件的提交构建。Bash 中执行，保留镜像 ID 和完整提交号。VM 无须编译或拉取镜像。
先把提交解压到独立空目录，再让 Docker 读取目录中的 `.dockerignore`。
构建只包含已提交的内容。打包前检查提交中没有密钥、数据库、录音或私人文稿。

```bash
set -euo pipefail
umask 077
rev=$(git rev-parse --verify 'HEAD^{commit}')
out=$(mktemp -d)
build_dir=$(mktemp -d)
git archive "$rev" | tar -xf - -C "$build_dir"
for target in runtime gateway; do
  name=app
  if [ "$target" = gateway ]; then name=gateway; fi
  docker buildx build --platform linux/amd64 --load \
    --target "$target" -t "taleshelf-nas-$name:$rev" "$build_dir"
done
images=("taleshelf-nas-app:$rev" "taleshelf-nas-gateway:$rev")
docker image inspect --format '{{.Os}}/{{.Architecture}} {{.Id}}' "${images[@]}" > "$out/images.txt"
docker image save -o "$out/images.tar" "${images[@]}"
git archive -o "$out/config.tar" "$rev" compose.yaml compose.storage.yaml \
  compose.prebuilt.yaml .env.example deploy/check-nas.py \
  LICENSE NOTICE THIRD_PARTY_NOTICES.md licenses web/public/licenses web/public/fonts/noto-serif-sc/OFL.txt
printf '%s\n' "$rev" > "$out/revision"
printf '%s\n' "$out"
```

只把 `$out` 里的文件经可信 SSH 通道送到 VM 的新私有发布目录。`$build_dir` 是构建机上的临时源码副本，构建完成后可以清理。以下命令在 VM 发布目录执行。确认两次输出均为 linux/amd64 且 ID 一致。为镜像归档和加载后的镜像分别预留空间。

```bash
set -euo pipefail
umask 077
tar -xf config.tar
rev=$(cat revision)
docker image load -i images.tar
docker image inspect --format '{{.Os}}/{{.Architecture}} {{.Id}}' \
  "taleshelf-nas-app:$rev" "taleshelf-nas-gateway:$rev" | diff -u images.txt -
test ! -e .env
install -m 0600 .env.example .env
printf '%s\n' "$rev"
```

这份包用于自有设备之间迁移。`config.tar` 包含部署配置、检查工具和许可文件。对外分发镜像时，保留 [MITNC-1.0 许可证](../LICENSE) 中的版权、许可声明和第 2 节限制，并另行核对 FFmpeg 和系统软件包等的[第三方许可和源码义务](../THIRD_PARTY_NOTICES.md)。

## 准备磁盘和网络

先用 `lsblk -f` 核对两块数据盘的 UUID，按 UUID 写入 fstab。核对挂载后才创建子目录。不要把挂载点本身当应用目录，底层系统盘上也不要留同名子目录。数据库、媒体、备份工作区均使用本地文件系统。媒体和备份各自的 tmp 与其成品同盘。仅将已完成的备份和校验文件复制到异机。

```bash
# 先按实际 UUID 设置 MEDIA_UUID 和 BACKUP_UUID
test "$(findmnt -nro UUID -M /mnt/taleshelf-media)" = "${MEDIA_UUID:?}"
test "$(findmnt -nro UUID -M /mnt/taleshelf-backup)" = "${BACKUP_UUID:?}"
df -h / /mnt/taleshelf-media /mnt/taleshelf-backup
sudo install -d -m 0750 -o 10001 -g 10001 /var/lib/taleshelf/state \
  /mnt/taleshelf-media/media /mnt/taleshelf-backup/backups
sudo install -d -m 0750 -o 0 -g 10001 /etc/taleshelf/secrets
```

同时核对 NAS 实际剩余容量和快照占用。备份先复制快照和媒体，再写未压缩 tar，之后异步清理。按保留 N 份估算峰值，至少规划 (N + 2) 份完整归档大小，另加一份 SQLite 快照、增长和清理延迟余量。迁入的归档也占空间。

专用 VM 可为 docker.service 添加以下 systemd drop-in，执行 `sudo systemctl daemon-reload`，在接流量前重启 VM 验证。缺盘会阻止整个 Docker 服务启动。Compose 的目录检查无法识别已存在但落在错误磁盘的目录。

```ini
[Unit]
RequiresMountsFor=/mnt/taleshelf-media /mnt/taleshelf-backup
AssertPathIsMountPoint=/mnt/taleshelf-media
AssertPathIsMountPoint=/mnt/taleshelf-backup
```

编辑 .env，填入 revision 的完整值作为 TALESHELF_RELEASE，保持初始管理员密码为空。示例地址需替换，使用 443 时 origin 省略端口。避免 shell 中同名变量覆盖配置。

```dotenv
TALESHELF_STATE_DIR=/var/lib/taleshelf/state
TALESHELF_MEDIA_DIR=/mnt/taleshelf-media/media
TALESHELF_BACKUP_DIR=/mnt/taleshelf-backup/backups
TALESHELF_SECRETS_DIR=/etc/taleshelf/secrets
TALESHELF_BIND_ADDRESS=192.168.1.20
TALESHELF_HTTPS_PORT=8443
TALESHELF_HOST=taleshelf.home.arpa
TALESHELF_ORIGIN=https://taleshelf.home.arpa:8443
TALESHELF_WORKER_SLOTS=1
```

在路由器或 Docker 转发路径限制来源，并从允许和禁止的网段分别验证。仅绑定内网 IP 不能限定访问者，参见 [Docker 防火墙说明](https://docs.docker.com/engine/network/packet-filtering-firewalls/)。不开放 WAN。VoiceStudio 支持本地 HTTP，无须额外 HTTP 例外。只允许 VM 访问 PC 服务端口，在受信任网络使用，核对原有来源、预设和 DNS，停用依赖 mock-tts 的测试来源。

## 离线演练与正式迁移

已接入 Speech Factory 的实例，请先在旧站点停止接收新任务，保持来源启用，等已有任务和远端清理完成。按[任务与清理查询](factory.md#更换根证书)复核。离线恢复会隔离复制过来的任务，清空复制的远端删除队列。远端清理仍由旧站点负责。

若使用 Factory 专属 CA，另行安全复制原有的公开证书包到新机的 `/etc/taleshelf/secrets/taleshelf_factory_ca.pem`，确保 API 和 worker 的 UID 10001 都能读取。不要复制 Factory 的 CA 私钥。此文件和网关用于浏览器访问的 Caddy CA 各有用途。

先用独立项目名、空目录和隔离网络演练。恢复真实数据时，在启动服务前阻断 API 和所有 worker 的外部服务访问，防止后台任务发送书稿、录音或产生费用。正式迁移前暂停写入、排空生成和导入，仅保留管理员访问以制作最后一次应用备份。下载 tar 和同名 .sha256，随后停止旧网关、API 和全部 worker，保留原实例及[冷备](redeploy.md#停写与冷备)。最终恢复必须重用最新归档，另选全新空目录。

将[冷备](redeploy.md#停写与冷备)的 app.tar、gateway.tar 及两份校验文件安全传到 VM 私有目录，设为 COLD_DIRECTORY。它们含密钥和用户数据，避免放在可共享目录。以下命令只适用于上述冷备格式和全新目标。若已单独迁入完整密钥环和 CA，跳过解包。不要重新生成原密钥环。

```bash
project=taleshelf
ts() {
  docker compose -p "$project" --env-file .env -f compose.yaml \
    -f compose.storage.yaml -f compose.prebuilt.yaml "$@"
}
ts config --quiet
ts config --images
APP_IMAGE="taleshelf-nas-app:$rev"
(cd "${COLD_DIRECTORY:?}" && sha256sum -c app.tar.sha256 && sha256sum -c gateway.tar.sha256)
docker run --rm --network none --pull never --user 0:0 --entrypoint /bin/sh \
  --mount "type=bind,src=$COLD_DIRECTORY,dst=/cold,readonly" \
  --mount type=bind,src=/etc/taleshelf/secrets,dst=/run/secrets \
  "$APP_IMAGE" -ec '
    cd /run/secrets
    tar --keep-old-files --strip-components=2 -xpf /cold/app.tar run/secrets/taleshelf_master_keys
    chown 10001:10001 taleshelf_master_keys
    chmod 0600 taleshelf_master_keys'
# 沿用旧 CA 时，在首次启动网关前执行
ts run --rm --no-deps -T --entrypoint /bin/sh gateway -ec '
  cd /
  test ! -e data/caddy/pki/authorities/local
  tar -xpf - data/caddy/pki/authorities/local
  test -s data/caddy/pki/authorities/local/root.key
  test -s data/caddy/pki/authorities/local/root.crt' < "$COLD_DIRECTORY/gateway.tar"
```

仅向客户端分发核对过指纹的 root.crt。若改用新 CA，重新安装信任。保持项目名不变，预检会读取 Compose 渲染结果，勿保存或公开其内容。预检不验证密钥能否解密，仍须测试原凭据。

```bash
ts config --format json | sudo python3 -I deploy/check-nas.py "$rev" "$MEDIA_UUID" "$BACKUP_UUID"
# BACKUP_DIRECTORY 为绝对路径，BACKUP_FILE 仅为 tar 文件名，两文件需 UID 10001 可读
docker run --rm --network none --pull never \
  --mount "type=bind,src=${BACKUP_DIRECTORY:?},dst=/archive,readonly" \
  --mount type=bind,src=/var/lib/taleshelf/state,dst=/restore/state \
  --mount type=bind,src=/mnt/taleshelf-media/media,dst=/restore/media \
  "$APP_IMAGE" restore --archive "/archive/${BACKUP_FILE:?}" \
  --state /restore/state --media /restore/media
```

恢复路径必须与 .env 一致。恢复前不要运行 up 或 init-volumes，它会创建 media/tmp，使空目录校验失败。恢复过程会检查完整性并迁移数据库，核对输出计数。失败时按[恢复指南](backup-restore.md)更换两处目标。所有会话失效，未完成的 TTS 任务取消，备份历史重置。旧版本迁入时，0026 和 0027 更新 VoiceStudio 绑定并清除共享目录中的私有声音，检查受影响的预设。

## 验收与回退

```bash
ts up -d --no-build --pull never --wait --wait-timeout 180
ts ps -a
ts cp gateway:/data/caddy/pki/authorities/local/root.crt ./taleshelf-root.crt
test "$(curl --silent --show-error --cacert ./taleshelf-root.crt \
  --resolve taleshelf.home.arpa:8443:192.168.1.20 -o /dev/null -w '%{http_code}' \
  https://taleshelf.home.arpa:8443/api/v1/health/live)" = 204
```

替换示例域名和地址。在允许普通客户端写入前逐项验证。

- init-volumes、migrate 退出 0，API 和 worker healthy，仅 gateway 发布 HTTPS。用原账号重新登录，核对书库、旧音频和进度。
- 有控制地放行目标 PC，使用原凭据测试连接、刷新目录并验证预设。用短 TXT 生成一节，在另一台内网设备和手机上拖动播放，确认音频 Range 返回 206。测试 PC 离线及恢复时队列行为。
- 核对三盘实际写入位置，观察生成、播放和单独完整备份的 CPU、内存及 I/O。验证异机副本可离线恢复。重启 VM，复查挂载、服务、DNS、证书和播放。
- 任一关键项失败，保持入口关闭，停止新项目，恢复原实例及原 DNS，验证后再开放。不要让旧镜像打开已升级的数据库。若已开放写入，先冻结并保全新数据，评估差异再回退，防止丢失新增记录。后续升级保留项目名、原 CA、密钥环和上一版镜像，遵循[升级指南](redeploy.md)的停写、冷备和回退步骤。
