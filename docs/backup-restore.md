# 整站备份与离线恢复

[项目首页](../README.md) · [部署](deployment.md) · [升级与回退](redeploy.md) · [安全说明](../SECURITY.md)

> **归档包含所有账号的数据，未加密。** 请像保护原服务器一样保护它。异地副本应另行加密。主密钥环与归档分开保存。校验和用于发现内容损坏，不能替代访问控制。

## 创建备份

管理员在 **管理 → 备份** 创建备份，完成后同时下载 `<名称>.tar` 和 `<名称>.tar.sha256`，保留原文件名。可删除完成或失败的记录，并设置保留最近 1–30 份成功归档，默认 7 份。清理异步执行。后台独立于语音合成槽位一次处理一份备份，已有排队或运行中的任务时再次请求返回 409。

容器内目录是 `/data/backups`。使用[目录挂载](deployment.md#linux-目录)时对应 `TALESHELF_BACKUP_DIR`，使用命名卷时对应 `backups` 卷。归档是未压缩的 tar。除保留的历史归档外，磁盘还需容纳 SQLite 快照、媒体副本和最终归档。

### 归档里有什么

| 内容 | 范围 |
| --- | --- |
| 数据库 | 通过 `VACUUM INTO` 创建完整在线快照，含账号、密码摘要、会话、书稿与修订、书签、进度、偏好、导入和任务记录、来源、模型、声音、加密凭据、设置及备份元数据。工厂已发布的质检报告也在数据库中。 |
| 媒体 | 快照引用的封面、已发布音频、个人参考录音和已发布对齐结果对应的 JSON、SRT 与 VTT。 |
| 清单 | 每个文件的 SHA-256 和数量。清单最多 16 MiB，超限时创建失败，以免发布无法读取的归档。 |
| 另行准备 | 主密钥环、配置、环境变量、TLS 证书与私钥不在归档内。其他备份和日志也不包含在内。 |
| 暂存数据 | 未引用媒体、原始上传、临时片段和试听音频不打包。相关数据库元数据仍可能在快照中。 |

快照之后发布的音频进入下一份备份。复制期间推迟物理删除和孤立音频清理。被引用文件缺失或路径不安全会导致任务失败。失败或中断后可重新申请。后台下次运行时尝试回收自己创建的暂存与未提交归档。

恢复书籍和音频本身无需主密钥环。要解密服务凭据，请单独恢复配套密钥环，或在恢复后更换服务密钥。发布升级还应按[停写与冷备](redeploy.md#停写与冷备)另存全部目录和配置，尤其是尚无在线备份接口的早期结构。API 与后台进程应使用同一版本。

## 恢复前先确认

- 使用相同或已确认兼容的新版本应用镜像。归档早于数据库迁移 0034 时，先做[远端批处理检查](redeploy.md#迁移-0034-之前的实例)。恢复程序在暂存区运行迁移，发现未解决的工作会拒绝发布。
- 这是**离线恢复**。目标必须是两个已创建的空目录或空卷。请保留原卷和配置，以便回退。禁止把运行中的数据库或媒体目录当作恢复目的地。包括单独拉起的后台进程在内，全部写入者都要停止。
- 下文 `ts` 表示该实例原有的 Compose 命令，请保持项目名、环境文件、叠加顺序和镜像版本。参阅[部署](deployment.md)和[候选版本演练](redeploy.md#构建与演练)。
- `APP_IMAGE` 填兼容的运行镜像，例如首页安装的 `taleshelf-app:local`。`BACKUP_DIRECTORY` 填两个下载文件所在目录的绝对路径，`BACKUP_FILE` 只填 tar 文件名。两个文件都要允许容器 UID 10001 读取。

## 恢复到 Docker 命名卷

将以下三个卷名换成**从未使用**的名称。`docker volume create` 可能返回已存在的卷，运行前应先核对。

```sh
ts stop gateway api worker
docker volume create taleshelf-restored-state
docker volume create taleshelf-restored-media
docker volume create taleshelf-restored-backups
# 只用 root 设置空卷的属主。恢复操作使用应用账号。
docker run --rm --network none --user root --entrypoint /bin/sh \
  -v taleshelf-restored-state:/restore/state \
  -v taleshelf-restored-media:/restore/media \
  "$APP_IMAGE" -c 'chown 10001:10001 /restore/state /restore/media'
docker run --rm --network none \
  -v "$BACKUP_DIRECTORY:/archive:ro" \
  -v taleshelf-restored-state:/restore/state \
  -v taleshelf-restored-media:/restore/media \
  "$APP_IMAGE" restore --archive "/archive/$BACKUP_FILE" \
  --state /restore/state --media /restore/media
```

成功后核对命令行返回的用户、书、章、节、正文版本、成品和参考声音数量。适用版本还会输出 `factory_reports`。在仓库以外的私有目录创建 `restore-volumes.yaml`，卷名与刚才保持一致。

```yaml
volumes:
  state:
    external: true
    name: taleshelf-restored-state
  media:
    external: true
    name: taleshelf-restored-media
  backups:
    external: true
    name: taleshelf-restored-backups
```

执行 `ts -f /absolute/path/restore-volumes.yaml up -d --wait`，保留原有的密钥环配置。重新登录，复核书籍数、正文和音频。后续命令也要带上该叠加文件。若需回退，停止全部写入者，撤掉恢复叠加文件并使用原卷启动。

**请勿对原项目运行 `down --volumes`。** 恢复会清除备份历史，所以示例使用新备份卷。原备份卷连同原数据库和媒体卷一并保留。复用旧备份卷时，未知归档不会被自动删除。

## 恢复到 Linux 目录

[三盘 NAS 迁移](nas-lan.md)请用对应挂载命令。恢复完成前保持目标为空，不要提前运行 `init-volumes`，它会创建 `media/tmp`。先保存原始 `.env`，使用[目录模式的 `ts`](deployment.md#构建和启动)。

```sh
ts stop gateway api worker
sudo install -d -m 0750 -o 10001 -g 10001 \
  /srv/taleshelf-restored/state /srv/taleshelf-restored/media \
  /srv/taleshelf-restored/backups
docker run --rm --network none \
  --mount "type=bind,src=$BACKUP_DIRECTORY,dst=/archive,readonly" \
  --mount type=bind,src=/srv/taleshelf-restored/state,dst=/restore/state \
  --mount type=bind,src=/srv/taleshelf-restored/media,dst=/restore/media \
  "$APP_IMAGE" restore --archive "/archive/$BACKUP_FILE" \
  --state /restore/state --media /restore/media
```

成功后将 `.env` 中的 `TALESHELF_STATE_DIR`、`TALESHELF_MEDIA_DIR` 和 `TALESHELF_BACKUP_DIR` 指到新目录，`TALESHELF_SECRETS_DIR` 仍指向原密钥环。执行 `ts up -d --wait`，重新登录并检查书籍、播放和来源配置。回退时先停写，再切回保存的配置和数据。

## 恢复后发生哪些变化

所有旧会话都会失效。进行中的语音任务会取消，防止意外重发计费请求。待上传、试听、临时片段、删除队列和备份历史会清理。正在进行的逐词对齐可能重新排队。做演练时请在启动后台进程前阻断对外访问。

恢复来的工厂任务尝试标记为 `restored`，复制的远端清理队列被丢弃。**原站点仍负责原有远端任务和删除**。已发布音频和报告保留。接单前另行挂载[语音工厂公共证书](factory.md#安装工厂的公共证书)。

## 校验与中断处理

恢复程序拒绝非空目标和符号链接。它先锁定规范化的目标目录，再判断是否为空。共享任何一个目标的并发恢复会失败，不能替代运行中应用的停写。目标文件系统必须支持 Linux 目录锁和 `renameat2(RENAME_NOREPLACE)`。

1. 检查归档校验和，拒绝不安全、重复或非普通文件的条目。
2. 验证每份文件摘要、SQLite 完整性、清单计数和准确的媒体引用，在唯一的暂存目录里迁移数据库。
3. 先同步所有媒体文件和目的目录，最后以禁止覆盖的原子改名发布数据库。发布前失败只回滚本次创建的文件和空目录。
4. 数据库改名成功后不再删除输出。随后若同步数据库目录或打印计数失败，持久性或完成状态可能不确定，已经发布的数据会保留。

恢复并非跨卷事务。断电、进程中止或存储错误后，都不要在半成品目录上重试。保留原始卷，隔离本轮两个新目标，另建一对全新空目标重试。确认失败目录无保留价值后再处理。程序不会扫描并删除目标卷里不属于本次操作的内容。

### 备份暂存清理

创建 `tmp/<UUID>` 前，后台将暂存目录的归属写入持久队列。发布完成、重启、历史记录删除或清理失败都不会抹掉尚未完成的清理责任。独占清理进程跳过活动中的构建，只有删除成功或确认已不存在，且父目录同步完成后才确认清理。

旧版完成和失败记录只回填一次。暂存与归档每轮各尝试最多 100 项，持续出错的项目移到队尾，发现失败归档时跳过已排队文件。复用卷上的未知暂存或归档不会被批量清除。

### 锁争用与停机恢复

- **暂时锁争用**：SQLite 写锁或连接池暂时繁忙（如 `SQLITE_BUSY` / `SQLITE_LOCKED`，日志记录 `op=backup_maintenance err_kind=sqlite sqlite_code=5`）只会延后到下一轮重试，不会把尚未领取的 `queued` 备份误标为初始化失败；真实的目录或锁文件故障仍会标为失败并提示检查存储与日志。
- **有序停机与重启恢复**：后台收到 `SIGTERM`/`SIGINT` 时会停止领取新备份（已写但未提交的领取会回滚）、退出可中断的媒体锁和 SQLite 写锁等待，并在文件/分块或 tar 条目读取边界直接中止进行中的归档组装并释放锁（不承诺瞬时退出，整体受 Compose 默认 30 秒停机宽限约束）。未开始的 `queued` 备份保持排队；已进入 `running` 且尚未发布完成的备份在下次持锁运行时标为 `备份中断，请重新备份` 并回收已知暂存与未提交归档。日志字段见[后台进程停止、恢复与日志](deployment.md#后台进程停止恢复与日志)。

## 如何验证

[Rust 测试](development.md#完整检查)覆盖备份校验、离线恢复、错误处理与发布。[浏览器回归场景](../tests/browser/README.md)中的 `core-06-backup.sh` 使用合成数据和临时卷。将真实归档用于灾难恢复前，先用副本完整演练。
