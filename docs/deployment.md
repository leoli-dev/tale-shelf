# 部署与日常运维

[首页](../README.md) · [升级与回退](redeploy.md) · [迁移到 NAS](nas-lan.md) · [不使用 Docker 的 Linux 环境](linux-native.md)

本页从一台空白 Linux 主机开始。需要可用的 Docker Engine、Compose 插件、Git 和 curl。首次构建要联网下载镜像与依赖。Rust、Node.js、SQLite、FFmpeg 都在容器内运行。只有 Caddy 发布 HTTPS 端口，默认只绑定回环地址。

## 取得源码

```sh
docker version
docker compose version
git clone https://github.com/leoli-dev/tale-shelf.git
cd tale-shelf
```

已经解压源码包时，直接进入其根目录。已有正式书库请先按[升级指南](redeploy.md)或 [NAS 离线迁移指南](nas-lan.md)操作，避免新建与原实例冲突的卷。

## 选择存储

| 方案 | 数据位置 | 叠加配置 |
| --- | --- | --- |
| [Docker 命名卷](#docker-命名卷) | Docker 管理数据库、媒体和备份，密钥环单独放在外部卷 | `compose.override.yml` |
| [Linux 目录](#linux-目录) | 自行指定磁盘和四个宿主机绝对路径 | `compose.storage.yaml` |

两种方案选一种。基础配置 `compose.yaml` 单独使用时不会挂载密钥环，也不会把初始密码传给 API。下文的 `ts` 是为所选方案定义的终端函数。每次新开终端都要重新定义，后续操作保持相同项目名和配置文件组合。注意同名 Shell 变量可能覆盖 `.env`。

## Docker 命名卷

新装时创建以下私有文件。若已有同名文件请先检查。此模式不使用四个 Linux 目录变量。

```sh
test -f .env || install -m 0600 .env.example .env
test -f compose.override.yml || install -m 0600 compose.override.yml.dist compose.override.yml
```

在 `.env` 设置 12–256 字符的 `TALESHELF_BOOTSTRAP_ADMIN_PASSWORD`。保留外层单引号，避免美元符号被替换。若其他设备也要访问，先设置[局域网和证书](#局域网和证书)。

**新实例只初始化一次密钥环**。外部卷在所有 Compose 项目间共享名称。多实例需在命令和叠加配置中一起修改外部卷名，并区分项目名和 HTTPS 端口。已有书库必须复用原始密钥环，跳过初始化。

```sh
docker volume create taleshelf-keyrings
docker run --rm -i --network none \
  --mount type=volume,src=taleshelf-keyrings,dst=/run/secrets \
  python:3.13-slim python3 -I - < deploy/init-keyring.py
```

[初始化程序](../deploy/init-keyring.py)创建属主 UID 10001、权限 0600 的 `taleshelf_master_keys`。已有文件会拒绝覆盖。失败时先检查卷和权限，成功后单独备份密钥环。

```sh
ts() { docker compose -p taleshelf --env-file .env -f compose.yaml -f compose.override.yml "$@"; }
ts config --quiet
ts build
ts up -d --wait --wait-timeout 120
ts ps -a
```

数据保存在本项目的 `state`、`media` 和 `backups` 卷中。保留这一定义的 `ts`，跳到[启动检查](#启动检查)，不要再套用下面的目录配置。

## Linux 目录

适合自己管理存储路径的主机，下面以常规的有根权限 Docker 为例。

```sh
test -f .env || install -m 0600 .env.example .env
```

在 `.env` 中填写 12–256 字符的私有初始密码 `TALESHELF_BOOTSTRAP_ADMIN_PASSWORD`，并按实际磁盘设置四个绝对路径。目录在部署时确定，备份任务和语音服务在管理页面设置。

| 配置 | 示例路径 | 内容 |
| --- | --- | --- |
| `TALESHELF_STATE_DIR` | `/var/lib/taleshelf/state` | `app.sqlite` 和 WAL，含导入文本、版本、账号和元数据 |
| `TALESHELF_MEDIA_DIR` | `/mnt/data/taleshelf/media` | 音频、同目录下的 `.timings.json`、`.srt`、`.vtt`、封面及录音 |
| `TALESHELF_BACKUP_DIR` | `/mnt/backup/taleshelf` | 归档、校验和、备份暂存文件 |
| `TALESHELF_SECRETS_DIR` | `/etc/taleshelf/secrets` | 主密钥环和可选的工厂公共证书，应用只读挂载 |

导入的 TXT 会成为 SQLite 中的正文版本。数据库、媒体和备份暂存区使用本地 Linux 文件系统。各目录与其内部的 `tmp` 保持在同一文件系统。已完成的归档和校验和另行复制到异机。

先挂载磁盘，逐项确认目录会落在目标文件系统上，再创建专用目录。密钥环和备份都放在源码目录之外。若上表路径有变化，以下命令也要同步修改。

```sh
sudo install -d -m 0750 -o 10001 -g 10001 \
  /var/lib/taleshelf/state /mnt/data/taleshelf/media /mnt/backup/taleshelf
sudo install -d -m 0750 -o 0 -g 10001 /etc/taleshelf/secrets
```

新实例在仓库根目录运行一次密钥环初始化命令。已有实例和恢复加密凭据时保留原密钥环。

```sh
docker run --rm -i --network none \
  --mount type=bind,src=/etc/taleshelf/secrets,dst=/run/secrets \
  python:3.13-slim python3 -I - < deploy/init-keyring.py
```

## 局域网和证书

默认地址 `https://localhost:8443` 只允许宿主机上的客户端访问。需要局域网访问时，将绑定地址换成服务器实际私网 IP，配置内网 DNS 或客户端主机映射。以下值仅为示例。

```dotenv
TALESHELF_BIND_ADDRESS=10.0.0.10
TALESHELF_HTTPS_PORT=8443
TALESHELF_HOST=shelf.example.com
TALESHELF_ORIGIN=https://shelf.example.com:8443
```

`TALESHELF_HOST` 填客户端能解析的主机名。`TALESHELF_ORIGIN` 与浏览器实际使用的协议、主机名和端口完全一致，不能带路径或尾斜杠。只向可信客户端开放所选 TCP 端口。自带网关使用私有证书，限制网络访问仍需防火墙。邀请其他账号前先阅读[安全说明](../SECURITY.md)。

## 构建和启动

下面的函数用于 **Linux 目录**，显式指定的文件列表会忽略本地 `compose.override.yml`。命名卷安装请用[对应命令](#docker-命名卷)。

```sh
ts() { docker compose -p taleshelf --env-file .env -f compose.yaml -f compose.storage.yaml "$@"; }
ts config --quiet
ts build
ts up -d --wait --wait-timeout 120
ts ps -a
```

### 启动检查

保存项目名、私有 `.env` 和叠加配置。记录源码提交（`git rev-parse HEAD`）或压缩包摘要，以及 `ts images` 显示的运行镜像。初始化容器准备可写的暂存目录，迁移服务应成功退出，之后 API 和后台进程都应健康。失败时用 `ts logs --tail=100 init-volumes migrate api worker gateway` 检查，分享前先删除敏感信息。

Caddy 在持久卷 `caddy-data` 中创建私有证书颁发机构。只导出公共根证书，核对来源后再在自己管理的客户端信任它。将示例地址替换为实际使用的站点地址，健康检查应返回 HTTP 204。

```sh
ts cp gateway:/data/caddy/pki/authorities/local/root.crt ./taleshelf-root.crt
curl --fail --show-error --silent --cacert ./taleshelf-root.crt \
  --output /dev/null --write-out '%{http_code}\n' \
  https://localhost:8443/api/v1/health/live
```

该证书用于客户端访问听书架。连接另行部署的语音工厂时，使用[工厂签发的公共证书](factory.md#安装工厂的公共证书)。

## 首位管理员

数据库为空时，API 使用 `TALESHELF_BOOTSTRAP_ADMIN_PASSWORD` 创建 `admin`。系统没有默认密码，也不开放公开注册。

1. 在已配置的 HTTPS 地址登录。首次忘记填密码且数据库中仍无用户时，补填后运行 `ts up -d --wait`。
2. 成功后清空 `.env` 和私有叠加配置中的初始密码，再运行 `ts up -d --wait` 重建 API。账号和密码摘要保留在 SQLite 中。之后通过应用改密。
3. 管理员在 **管理 → 用户** 添加其他账号，新用户首次登录需修改初始密码。

修改引导密码不能重设已有账号。需要重置仍处于启用状态的 `admin` 时，在服务器 Bash 中先定义正确的 `ts`，再运行以下命令。密码从标准输入读取，成功后该账号的既有会话失效。

```bash
(
  IFS= read -r -s -p '请输入新的管理员密码 ' taleshelf_password || exit 1
  printf '\n'
  printf '%s\n' "$taleshelf_password" | ts exec -T api taleshelf admin reset-password
)
```

## 验收

1. 导入短 TXT，打开生成的章节，编辑后检查版本和阅读进度。
2. 如需合成，在 **管理 → 语音与 AI → 语音合成 TTS** 接入[语音来源](tts-providers.md)，按需刷新目录并启用预设。推荐的[语音工厂](factory.md)需开放个人声音权限。实际生成并播放一节。
3. 若需要逐词时间轴，配置[语音识别](external-stt.md)并在阅读器检查符合条件的音频。工厂提供自己的分段时间轴。
4. 在 **管理 → 备份** 创建归档并下载校验和，做一次[隔离的离线恢复](backup-restore.md)。

书库和播放已有音频不依赖外部接口。合成和转写需确保书架后端能访问所选服务。

命名卷安装也可用 [重置脚本](../scripts/reset-local-admin-password.sh)。先核对项目名，默认沿用本文的 `taleshelf`。自定义项目名时请显式设置 `COMPOSE_PROJECT_NAME`。脚本从私有 `.env` 读取初始密码，使用后立即清空并重新创建 API 容器。目录挂载部署请使用前面的标准输入命令。

## 单卡 VoiceStudio 的调度

每张显卡建一个共享的 VoiceStudio 来源，设置 `max_concurrency=1`，让所有使用该卡的预设指向它。同一卡对应多个来源时，并发限制互相独立。`TALESHELF_WORKER_SLOTS` 控制独立任务数，通常不用随之修改。一个任务持有一份租约，包括补录在内一次只发送一个合成请求。

| 配置 | 默认 | 作用 |
| --- | --- | --- |
| `TALESHELF_TTS_WINDOW` | `2` | 上一段在本地检查时，允许合成并准备下一段。两个位置包括已保存未检查的录音和正在发送的请求。填 `1` 时转写和判音也串行。其他非空值同样选择串行。 |
| `TALESHELF_TTS_LOCAL_SOURCE` | 空 | 指定一个确认本地且不计费的 VoiceStudio 来源，为智能朗读开启上述调度。不能确认时留空。 |
| `TALESHELF_TTS_TIMINGS` | `0` | 设为 `1` 记录任务编号、片段、尝试次数、阶段毫秒数和队列计数。诊断省略原文、音频、服务地址及凭据。 |

从管理员 `GET /api/v1/admin/tts/providers` 的结果中复制完全一致的 `id` 和 `base_url`，用一个等号相连。下例只说明格式。

```dotenv
TALESHELF_TTS_LOCAL_SOURCE='00000000-0000-4000-8000-000000000001=http://voicestudio:8000'
```

编号、路径或尾斜杠不同都会使选择失效。确认自动转写也在本地，且检查组件可同时运行。智能朗读的重叠调度仅适用于符合条件的第 2 版冻结原段，不含分析、听审或手动操作。快速朗读沿用原有准入。修改 `.env` 后等当前请求结束，用 `ts up -d --wait worker` 应用变更。

窗口只改变调度。检查失败或暂停时下一段可能已经保存。恢复后会先处理已保存的前缀。可在临时 Docker 环境中比较两个窗口，构建阶段需要联网。

```sh
docker build --target rust-toolchain -t taleshelf-narration-test .
docker run --rm -v "$PWD:/workspace:ro" -v /workspace/target \
  -e CARGO_PROFILE_TEST_DEBUG=0 taleshelf-narration-test \
  cargo test --locked pace::pipeline::compare_ -- --ignored --nocapture --test-threads=1
```

96 段与 469 段用例使用合成信号、模拟网络延迟、真实后台进程和 FFmpeg，核对请求数、峰值并发、窗口深度和决策顺序。在同一用例中比较 `elapsed_ms` 与 `clips_ms`。计时包含发布，不含样例准备，无法表示显卡推理速度或音质。

## 升级与目录变更

按[升级流程](redeploy.md)构建、演练、快照、迁移并保留回退路径。保留项目名、原始密钥环和 Caddy 的持久卷。移动目录时先停服，复制数据，保留属主和权限，再改 `.env`。Compose 只改变挂载位置，不会搬动数据。验收前保留旧目录。数据库格式不兼容的早期版本请用 [TXT 导出](legacy-export.md)。

## 后台进程停止、恢复与日志

`taleshelf worker` 收到 `SIGTERM` 或 `SIGINT` 后会立即广播停机信号（先触发停机再写日志），正常排空退出码为 `0`，退出总耗时受 Compose 默认 30 秒 `stop_grace_period` 约束：

- **停领、回滚与退让锁等待**：收到信号后停止领取新的语音合成、对齐和备份任务（已在事务内写入但尚未提交的领取会显式回滚，避免空占租约或阻挡对齐单槽），并退出空闲轮询以及可中断的媒体锁、清理锁和 SQLite 写锁等待。若停机时已有不可立即中断的短维护查询（例如过期导入清理或外部长期持有 SQLite 写锁）正在执行，整体退出可能耗时数秒，不承诺瞬时退出，但保持在 30 秒停机宽限内。
- **租约保护与恢复**：正在执行的语音合成与逐词对齐任务获得最长 10 秒收尾宽限；超时仍未结束时安全取消任务并显式回收，不提前清除 60 秒数据库租约，避免旧租约被其他进程抢占。租约到期后由原恢复流程重新排队或按不确定发送规则挂起。
- **备份中断与续跑**：尚未领取的排队备份保持 `queued` 不被误伤；若在复制或 tar 归档读取阶段收到停机信号，会在文件/分块或条目读取边界直接中止并释放文件锁，不误报 `ready`，也不影响其他排队备份。备份读取媒体文件时会拒绝符号链接和管道等非普通文件，避免阻塞。重启后后台持锁将中断的 `running` 记录标为失败并回收已知暂存与未完成归档，未知目录和归档保持不动。
- **心跳安全、配置校验与异常退出**：`worker` 子命令在启动最早阶段（早于配置校验、数据库打开与媒体初始化）即会清除与当前进程 PID 一致的旧单链接普通心跳文件，避免进程被强制终止并复用 PID 快速重启或启动失败时残留伪健康状态，同时不影响其他进程的心跳。随后在打开数据库、媒体目录及任何领取或清理前校验配置：`TALESHELF_DATABASE_PATH`、`TALESHELF_MEDIA_ROOT` 须为合法 UTF-8 路径，非 UTF-8 值或非法 `TALESHELF_WORKER_SLOTS` 会输出脱敏日志 `worker_error op=worker_startup err_kind=invalid_config`（`detail=database_path`/`media_root`/`worker_slots`）并退出非零，避免与 API 在不同目录继续运行。心跳写入、`health worker` 读取（带大小上限）和清理均以非阻塞、不跟随符号链接的方式校验单链接普通文件，明确拒绝符号链接、硬链接、FIFO 及其他特殊文件（清理前额外核对设备与 inode 身份），不阻塞停机；心跳写入失败时输出限频脱敏日志 `worker_error op=worker_heartbeat`，若路径上原有有效心跳尚未过期，其在 20 秒窗口内仍可能通过检查，特殊文件则会被明确拒绝。心跳文件应存放在独立私有的临时目录（`/tmp`）内，该检查不针对共享可写目录中的并发路径篡改提供隔离。正常停机且外层任务全部回收（含宽限到期后 3 秒中止窗口内被取消的任务，前提是无 panic）时退出码为 `0`；启动失败（运行时构建、配置、数据库、媒体初始化或信号注册失败）、任一外层后台子任务提前退出（`unexpected_exit`）或发生 panic（停机前或停机回收期间），或 3 秒中止回收窗口结束仍有外层 `JoinSet` 任务未排空（`remaining>0`）时，进程返回非零退出码（`1`），随后进入最长 2 秒的 Tokio 运行时收尾兜底；正常与异常退出前均仅在心跳为单链接普通文件、内容与当前 PID 一致且身份匹配时将其移除。

后台进程通过标准错误输出脱敏的结构化 `key=value` 日志，便于用 `ts logs worker` 检索。工作进程日志写入采用单后台线程与有界内存队列，不修改继承/共享标准错误描述符的阻塞属性，写入失败（如磁盘满 `/dev/full`）不会触发 panic，也不会阻塞停机；当标准错误管道长时间堵塞无人读取时，超出队列容量或探测超时的日志会被安全丢弃，待标准错误恢复可写后输出 `worker_event op=worker_log_dropped dropped=<数量>` 提示丢弃行数：

| 前缀 | 字段 | 说明 |
| --- | --- | --- |
| `worker_error` | `op`、`id`（仅规范 UUID，无则省略）、`err_kind`、`detail`、`sqlite_code`、`io_kind`、`errno` | 记录启动与运行期操作错误，包含 SQLx SQLite 数字码（如忙锁 `5`、触发器约束 `1811`）和 I/O 类型/系统错误码。 |
| `worker_event` | `op`、`signal`、`task`、`slot`、`id`、`reason`、`remaining`、`dropped` | 记录停机信号（`sigterm`/`sigint`）、panic 固定摘要（`worker_panic`）、日志堵塞丢弃计数（`worker_log_dropped`）、各外层子任务退出原因（`shutdown`/`unexpected_exit`/`cancelled`/`panic`/`join_error`）与回收结果（`remaining` 表示尚未排空的 `JoinSet` 外层任务数，不含内层 `spawn_blocking` 线程）。 |

常见 `op` 包括：`worker_startup`、`worker_heartbeat`、`worker_panic`、`worker_log_dropped`、`tts_claim`、`tts_execute`、`tts_recover`、`tts_cleanup`、`tts_health`、`factory_cleanup`、`alignment_claim`、`alignment_execute`、`alignment_recover`、`backup_maintenance`、`backup_build`、`backup_scratch_cleanup`、`backup_archive_cleanup`、`worker_shutdown`、`worker_task_exit`、`worker_shutdown_grace_elapsed`、`worker_shutdown_complete`。日志不会输出原始错误文本、正文内容、服务地址、响应正文、内部路径、凭据、非规范编号或 panic 载荷。

## 命令行

| 命令 | 用途 |
| --- | --- |
| `serve`、`worker` | 启动 API、后台处理进程 |
| `migrate`、`restore` | 迁移数据库、执行离线恢复 |
| `health api`、`health worker` | 分别检查两个服务 |
| `admin create-user [username]` | 从标准输入读取密码。空库创建管理员，之后创建普通用户。首次登录需改密。 |
| `admin reset-password` | 重设启用中的 `admin` 密码并撤销会话 |
| `admin rewrap-secrets` | [主密钥轮换](external-stt.md#密钥环与轮换)期间重新加密已保存凭据 |

## 再分发

发布源码或镜像请遵守 [MITNC-1.0](../LICENSE)，保留版权、许可声明及第 2 节限制。应用镜像将许可证和[声明](../NOTICE)放在 `/usr/share/doc/taleshelf/`，网页构建包含 `licenses/TaleShelf.txt` 和 `licenses/NOTICE.txt`。

另行检查依赖和基础镜像的[第三方条款](../THIRD_PARTY_NOTICES.md)。发布前排除凭据、书库、备份和本地配置。
