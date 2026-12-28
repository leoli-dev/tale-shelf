<p align="center">
  <img src="docs/images/banner.webp" alt="听书架，戴着红耳机的黑猫坐在书堆上看落日与帆船" width="100%">
</p>

<h1 align="center">听书架 · TaleShelf</h1>

<p align="center"><strong>把手里的 TXT 放上书架。看累了，接着听。</strong></p>

<p align="center">
  <a href="#快速开始">快速开始</a>　·　
  <a href="#选一款语音服务">语音合成</a>　·　
  <a href="docs/factory.md">接入语音工厂</a>　·　
  <a href="#界面一览">运行截图</a>　·　
  <a href="#文档导航">开发文档</a>
</p>

听书架是一个适合个人和家庭的自托管中文阅读器。把小说、文稿或笔记导入自己的服务器，整理成书、章、节。在电脑上校对正文，在手机浏览器里继续阅读或收听。每个账号有独立的书库、进度和参考声音。

<p align="center">
  <a href="https://youtu.be/758-DyFWkVg">
    <img src="docs/images/youtube-cover.webp" alt="听书架 × 语音工厂，从 TXT 到有声书" width="640"><br>
    <strong>▶ 在 YouTube 观看产品介绍</strong>
  </a>
</p>

**想把整本中文书做成有声书，首推 [语音工厂 TaleShelf Speech Factory](https://github.com/leoli-dev/tale-shelf-speech-factory)。** 它可以在自己的 NVIDIA 显卡上运行 Qwen3-TTS、CosyVoice 3 或单独安装的 Breeze TTS 2，把整节音频、时间轴和质检报告一起交回书架。[查看两端接入步骤 →](docs/factory.md)

![阅览室主题的书库，顶部可以从上次读到的《灯塔来信》继续](docs/images/reading-room-library-desktop.webp)

## 能做什么

| 从这里开始 | 你可以做的事 |
| --- | --- |
| 导入书稿 | 粘贴正文，选择单个 TXT 或整个文件夹。识别 UTF-8、GB18030、Big5，保存前检查乱码和符号替换。 |
| 整理书库 | 改封面，搜索书名和作者，调整章节顺序，对比或恢复正文版本，从回收站找回书籍。 |
| 制作有声书 | 用管理员预设或个人参考录音生成音频。先做一节，再按章或整本排队。可暂停、重试，也能保留同一节的多个声音版本。 |
| 边读边听 | 播放时跟随正文，添加段落书签，下载音频和 SRT、VTT 字幕。支持跨页续听、0.5–3 倍速、睡眠定时和系统媒体键。 |
| 校对朗读 | 查看语音工厂返回的分段警告和质检结果。其他符合条件的音频可接入语音识别，检查漏读或生成更细的时间轴。 |
| 管理家庭账号 | 分别保存主题和阅读偏好，管理服务权限、存储占用与备份。详见[账号和数据边界](SECURITY.md)。 |

只读书或播放已经保存的音频，无需开通任何语音服务。

## 选一款语音服务

| 语音来源 | 声音和模型 | 适合的用法 |
| --- | --- | --- |
| **[语音工厂 · 推荐](https://github.com/leoli-dev/tale-shelf-speech-factory)** | Qwen3-TTS、CosyVoice 3、[Breeze TTS 2](docs/factory.md#1-先在工厂端试读)，使用个人中文参考声音和逐字稿 | 在自己的显卡上整节生成。工厂负责断句、局部补录和质检，书架接收完整 MP3、分段时间轴和报告。 |
| [VoiceStudio](docs/tts-providers.md#voicestudio) | 取决于已安装的引擎，可用预设或兼容的个人声音 | 已有局域网语音服务，想沿用现有模型和音色。 |
| [MiniMax](docs/tts-providers.md#minimax) | 云端模型和预设，可注册符合要求的个人声音 | 希望使用云端音色或云端声音克隆。 |
| [xAI Grok](docs/tts-providers.md#xai-grok) | `grok-tts` 和目录音色，通过预设调用 | 希望用服务商提供的多语言音色。 |

![星轨琉璃主题的阅读页，右侧同时保留 CosyVoice3 和 Qwen3-TTS 两个版本](docs/images/orbit-glass-reader-desktop.webp)

**语音工厂的第一节**　先在工厂端完成一次短句试读。管理员在 **语音与 AI → 语音合成 TTS** 添加 **Speech Factory**，给已安装的模型开启个人参考声音权限。用户在 **参考声音** 中添加一段有授权的 3–30 秒中文录音和逐字稿，打开书中一节，选择 **我的参考声音**，加入队列。

[带图接入指南](docs/factory.md) · [各语音来源的设置](docs/tts-providers.md) · [参考录音要求](docs/reference-voice-clone.md)

> 启用合成、转写、注音或听审后，所选服务可能收到正文、音频、逐字稿等数据，并可能产生费用。密钥由服务端加密保存。请先确认授权、数据去向和计费规则。

## 快速开始

适用于有 Git、Docker Engine 和 Compose 插件的 Linux 主机。首次构建需要联网。以下命令使用 Docker 命名卷，只有 HTTPS 网关监听宿主机的 `127.0.0.1:8443`。已有实例请先看[升级与回退](docs/redeploy.md)。在远程服务器或 NAS 上部署，请先选好[存储和访问地址](docs/deployment.md)。

### 1. 下载并配置

```sh
git clone https://github.com/leoli-dev/tale-shelf.git
cd tale-shelf
install -m 0600 .env.example .env
install -m 0600 compose.override.yml.dist compose.override.yml
```

编辑 `.env`，将 `TALESHELF_BOOTSTRAP_ADMIN_PASSWORD` 设为自己生成的 12–256 字符密码，保留外层单引号。只在空库首次建号时填写。

### 2. 初始化密钥环

下面的命令只在新安装时执行一次。同一台主机上有多套实例时，请先为它们分配独立卷名。脚本会拒绝覆盖已有密钥环。请把密钥环与书库[分开备份](docs/backup-restore.md)。

```sh
docker volume create taleshelf-keyrings
docker run --rm -i --network none \
  --mount type=volume,src=taleshelf-keyrings,dst=/run/secrets \
  python:3.13-slim python3 -I - < deploy/init-keyring.py
```

### 3. 启动并登录

在同一个终端执行以下命令。`ts` 是这里定义的 Compose 函数，重新打开终端时需再次定义。

```sh
ts() { docker compose -p taleshelf --env-file .env -f compose.yaml -f compose.override.yml "$@"; }
ts config --quiet
ts build
ts up -d --wait --wait-timeout 120
ts cp gateway:/data/caddy/pki/authorities/local/root.crt ./taleshelf-root.crt
```

1. 核对导出的 `taleshelf-root.crt`，只在自己管理的客户端信任此公共证书。打开 [https://localhost:8443](https://localhost:8443)，用 `admin` 登录。手机访问需另配[局域网地址和证书](docs/deployment.md#局域网和证书)。
2. 登录成功后清空 `.env` 中的初始密码，执行 `ts up -d --wait` 重建 API 容器。账号已保存在 SQLite。忘记密码可从[服务端重设](docs/deployment.md#首位管理员)。
3. 在 **书库 → 添加书籍** 导入一篇短文，打开一节开始阅读。要听书，再按上面的[语音服务对照表](#选一款语音服务)接入合成服务。

用 `ts ps -a` 查看状态，`ts stop` 停止服务。再次启动时保留项目名、原有数据卷和密钥环。

## 界面一览

**阅览室** 用暖色和纸张纹理，**星轨琉璃** 用深蓝夜色。每个账号可以分别选择界面主题、明暗模式、纸张颜色和文字颜色。阅读中点 **Aa** 就能调整。

<p align="center">
  <a href="docs/images/reading-room-library-mobile.webp"><img src="docs/images/reading-room-library-mobile.webp" width="23%" alt="阅览室主题的手机书库"></a>
  <a href="docs/images/reading-room-reader-mobile.webp"><img src="docs/images/reading-room-reader-mobile.webp" width="23%" alt="阅览室主题的手机阅读器"></a>
  <a href="docs/images/orbit-glass-library-mobile.webp"><img src="docs/images/orbit-glass-library-mobile.webp" width="23%" alt="星轨琉璃主题的手机书库"></a>
  <a href="docs/images/orbit-glass-reader-mobile.webp"><img src="docs/images/orbit-glass-reader-mobile.webp" width="23%" alt="星轨琉璃主题的手机阅读器"></a>
</p>

<details>
<summary>展开看另一组桌面截图</summary>

![星轨琉璃主题的桌面书库](docs/images/orbit-glass-library-desktop.webp)

![阅览室主题的正文、音频版本和播放器](docs/images/reading-room-reader-desktop.webp)

</details>

截图来自独立演示环境，使用虚构书目和示例正文。窄屏截图在桌面浏览器模拟手机尺寸。联调走完整任务流程，推理环节使用测试信号，图中时长和质检状态只用于说明界面。

## 文档导航

| 你想做什么 | 从这里开始 |
| --- | --- |
| 安装或迁移 | [Docker 部署](docs/deployment.md) · [Linux 原生运行](docs/linux-native.md) · [NAS 内网迁移](docs/nas-lan.md) |
| 维护书库 | [备份与恢复](docs/backup-restore.md) · [升级与回退](docs/redeploy.md) · [安全说明](SECURITY.md) |
| 整理文本 | [书库与导入](docs/library-and-import.md) · [旧版 TXT 导出](docs/legacy-export.md) |
| 配置朗读 | [语音工厂](docs/factory.md) · [其他语音服务](docs/tts-providers.md) · [参考声音](docs/reference-voice-clone.md) |
| 排查音频 | [生成、质检与播放](docs/tts-and-playback.md) · [语音识别](docs/external-stt.md) |
| 开发客户端 | [接口入门与离线索引](docs/api.md) · [OpenAPI 3.1](api/openapi.yaml) |
| 参与开发 | [贡献指南](CONTRIBUTING.md) · [开发与测试](docs/development.md) · [第三方说明](THIRD_PARTY_NOTICES.md) |

服务端采用 Rust、axum 和 SQLite，前端采用 React、TypeScript 和 Vite，HTTPS 由 Caddy 提供。部署说明以 Linux 容器为准。Windows Docker 和移动真机尚未独立验收。

## 许可证

原创代码与文档采用 [MIT + NO CLAUDE（MITNC-1.0）](LICENSE)。第 2 节包含对 Anthropic 等主体的使用限制，复制和再分发时请保留许可和限制条款。模型、书稿、录音和第三方软件另有各自的授权条件。
