# 在 Linux 主机上直接运行

[推荐的 Docker 部署方式](deployment.md) · [项目首页](../README.md)

本页供需要在主机上直接运行 Rust API 和后台进程的维护者参考。项目的生产构建验证使用基于 Debian 的 Linux 容器。原生运行时还需在目标发行版上独立验证依赖包、进程托管、防火墙和 TLS。

## 系统要求

以带 glibc 的 Debian 12 用户空间为参考。构建产物必须匹配目标 CPU 和系统库。在目标机运行 `ldd /usr/local/bin/taleshelf` 核对依赖。Debian 构建使用 glibc 和 `libgcc_s`。其他架构或 Alpine 等使用 musl 的发行版需分别构建和验证。

| 环节 | 需要准备 |
| --- | --- |
| 从源码构建 | Git、Rust 和 Cargo 1.88.0、C 编译器及链接器（Debian 的 `build-essential`）、Node.js 22.16.0、npm，能够访问 Cargo 和 npm 软件源 |
| 运行应用 | `taleshelf` 可执行文件、完整的 `/usr/share/taleshelf/web/` 网页构建、系统根证书包。应用已内置 SQLite。 |
| 合成与时间轴 | 服务的 `PATH` 中可以找到 `ffmpeg` 和 `ffprobe`。需要支持 MP3 解码、`libmp3lame` 编码和 PCM WAV。 |
| 管理页面测试语音识别 | `/usr/share/taleshelf/stt-probe.wav`。生成探针使用 eSpeak NG 1.52.0 的 `cmn` 普通话声音和 FFmpeg。已有探针时运行机无需安装 eSpeak NG。 |
| HTTPS | 仓库参考网关为 Caddy 2.10.0。也可以配置其他 HTTPS 反向代理、可解析的域名和客户端信任的证书。 |

Debian 12 运行依赖可用 `sudo apt-get install ca-certificates ffmpeg libgcc-s1` 安装。构建阶段另需编译工具链。

使用专用的非特权服务账号。两个进程共用可写的数据库、媒体和备份目录，后台进程需使用独立私有、可写的 `/tmp`（如 systemd 的 `PrivateTmp=yes`）存放心跳文件。后台健康检查需读取 `/proc`。SQLite 放在支持文件锁的本地文件系统。离线恢复要求目录 `flock` 和 `renameat2(RENAME_NOREPLACE)`。服务账号只应读取程序与网页资源。

## 构建和安装

在配好上述工具链的 Linux 构建环境中，从仓库根目录执行以下命令。

```sh
cargo build --release --locked
npm --prefix web ci
npm --prefix web run build
```

把 `target/release/taleshelf` 安装到 `/usr/local/bin/taleshelf`，将 `web/dist/` 的内容复制到程序固定读取的 `/usr/share/taleshelf/web/`。网页构建会把[许可证](../LICENSE)和[声明](../NOTICE)复制到 `web/dist/licenses/TaleShelf.txt`、`web/dist/licenses/NOTICE.txt`。请保留这些文件，按[再分发说明](deployment.md#再分发)一并提供[第三方声明](../THIRD_PARTY_NOTICES.md)。

要用语音识别连接测试，安装已有探针，或使用与 Dockerfile 一致的方式生成。

```sh
espeak-ng -v cmn -s 170 -w ./probe-source.wav '北京今天的天气很好，我们一起出去走走。'
ffmpeg -v error -i ./probe-source.wav -ar 16000 -ac 1 -c:a pcm_s16le ./stt-probe.wav
sudo install -m 0644 ./stt-probe.wav /usr/share/taleshelf/stt-probe.wav
```

## 首次启动

先创建名为 `taleshelf`、不可交互登录的系统账号和组。准备存储目录。

```sh
sudo install -d -m 0750 -o taleshelf -g taleshelf \
  /var/lib/taleshelf/state /var/lib/taleshelf/media /var/lib/taleshelf/backups
sudo install -d -m 0750 -o root -g taleshelf /etc/taleshelf/secrets
```

给 API 和后台进程都设置以下环境变量，按部署调整路径和地址。`TALESHELF_DATABASE_PATH` 和 `TALESHELF_MEDIA_ROOT` 须为合法 UTF-8 路径且两端保持一致（`worker` 遇到非 UTF-8 值会在启动阶段脱敏报错退出）。原生可执行文件不会自行读取 Compose 的 `.env`。

```dotenv
TALESHELF_DATABASE_PATH=/var/lib/taleshelf/state/app.sqlite
TALESHELF_MEDIA_ROOT=/var/lib/taleshelf/media
TALESHELF_BACKUP_ROOT=/var/lib/taleshelf/backups
TALESHELF_MASTER_KEYRING_PATH=/etc/taleshelf/secrets/taleshelf_master_keys
TALESHELF_ORIGIN=https://taleshelf.home.arpa:8443
```

新装实例如需保存服务凭据，可用 Python 3 一次性生成密钥环。命令以独占模式创建文件，不覆盖已有密钥。服务账号需能读取该文件，权限使用 0600 或 0400。迁移或恢复加密凭据时请使用原密钥环。

```sh
sudo python3 -I - <<'PY'
import base64
import json
import os
import pwd

account = pwd.getpwnam("taleshelf")
path = "/etc/taleshelf/secrets/taleshelf_master_keys"
key = base64.b64encode(os.urandom(32)).decode("ascii")
fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as ring:
    json.dump({"schema_version": 1, "active_version": 1, "keys": {"1": key}}, ring)
    ring.flush()
    os.fchown(ring.fileno(), account.pw_uid, account.pw_gid)
PY
```

1. 用该账号和服务环境执行 `taleshelf migrate`。
2. 空库首次启动只在 API 环境提供 `TALESHELF_BOOTSTRAP_ADMIN_PASSWORD`，填写 12–256 字符的私密密码。
3. 通过 systemd 等进程管理工具分别启动 `taleshelf serve` 与 `taleshelf worker`。用 `admin` 登录成功后，移除初始密码变量并重启 API。
4. 需要重置时，以相同服务账号、数据库路径运行 `taleshelf admin reset-password`，从标准输入传入新密码。

## 网络与验收

API 监听 `0.0.0.0:8080`。启动前先用防火墙将 8080 限制在本机代理或专用网络。与代理同机时，上游指向 `127.0.0.1:8080`。仓库内的 Caddyfile 使用 Compose 服务名。原生 Caddy 可以参考以下配置。

```caddyfile
{
    auto_https disable_redirects
}

https://taleshelf.home.arpa:8443 {
    tls internal
    reverse_proxy 127.0.0.1:8080
}
```

客户端只访问 HTTPS 代理。核对签发机构后信任公共根证书，或使用已有受信任证书。`TALESHELF_ORIGIN` 要匹配客户端实际协议、主机名和端口。合成与转写需要出站 DNS 和服务网络。书架自身无需显卡，[语音工厂](factory.md)等独立推理服务各有硬件要求。

在服务环境中执行 `taleshelf health api` 和 `taleshelf health worker`。通过代理核对 `GET /api/v1/health/live` 返回 204、网页加载和管理员登录。再导入短 TXT、生成与播放音频，并使用独立存储目录做一次[备份恢复演练](backup-restore.md)。
