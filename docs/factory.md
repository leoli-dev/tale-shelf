# 用语音工厂做第一节有声书

[听书架首页](../README.md) · [语音工厂仓库](https://github.com/leoli-dev/tale-shelf-speech-factory) · [各语音来源对照](tts-providers.md) · [整节任务协议](tts-and-playback.md#整节任务)

推荐给希望在自己显卡上合成中文有声书的读者。听书架管理书籍、权限、队列和播放。语音工厂负责整节分段、合成、检查、局部补录和编码。书架的 API 和后台进程都要能访问工厂，读者的浏览器只访问听书架。

```mermaid
flowchart LR
  A["读者的浏览器"] -->|HTTPS| B["听书架"]
  B -->|"正文、读音规则、参考音和逐字稿"| C["语音工厂"]
  C --> D["Qwen3-TTS、CosyVoice 3 或 Breeze TTS 2"]
  D --> E["转写比对和读音检查"]
  E -->|"需要补录的片段"| D
  E -->|"整节音频、时间轴和质检报告"| B
```

## 1. 先在工厂端试读

按 [Linux 部署](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/linux.md) 或 [Windows 安装](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/setup.md) 安装一款模型。先用同一安装配置运行 `doctor`，启动服务，再从另一个终端提交短句。

| 平台 | 示例命令（已安装 Qwen） |
| --- | --- |
| Linux | `./scripts/linux/demo.sh --model qwen --example reading` |
| Windows | `.\scripts\windows\demo.ps1 -Model qwen -Example reading` |

使用 CosyVoice 3 时把 `qwen` 改为 `cosy`。在 `outputs/<任务编号>/` 检查 `section.mp3`、`timeline.json` 和 `quality.json`。只装 `api` 环境可以运行接口测试，不能合成真实声音。

**使用 Breeze TTS 2**　先核对[工厂的安装要求和模型及输出许可](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/breeze.md)。默认安装配置 `both` 只包含 Qwen 和 Cosy。更新工厂后，用 `breeze` 配置单独安装、自检，重启服务，把上表试读命令里的 `qwen` 换成 `breeze`。确认 `quality.json` 中的 `model` 是 `breeze-tts-2`。

## 2. 让两个后端安全通信

语音工厂默认只在本机 `127.0.0.1:8786` 提供 API。Docker 容器中的 `localhost` 指向容器自身。建议用工厂的受限 HTTPS 入口，只允许听书架服务器的实际出口地址。遵循 [Linux HTTPS](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/linux.md#https) 或 [Windows HTTPS](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/https.md) 设置 IP 和防火墙。

- **服务地址**使用证书覆盖的地址，通常是 `https://<工厂私网地址>:8787`。可带一个 `/v1`。不要在地址里放密钥、查询参数、片段或其他路径。
- **服务密钥**默认保存在工厂的 `data/.secrets/service.key`。若用 `FACTORY_TOKEN` 启动，则使用该环境变量对应的值。用安全渠道将它交给听书架管理员，只填入专用密钥字段。无需在值前添加 `Bearer`。
- **专属根证书**只取工厂的 `data/.secrets/https/client-ca.crt`。核对指纹后传到听书架主机。不要复制 `ca.pem`、`server.pem`、私钥或整个凭据目录。若入口使用系统已信任的证书，可跳过自定义证书步骤。

### 安装工厂的公共证书

下面以新建连接为例。现有连接更换证书前请先看[轮换步骤](#更换根证书)。文件名必须为 `taleshelf_factory_ca.pem`，容器内路径固定。此证书与访问听书架网页使用的 Caddy 根证书用途不同。

**使用首页的 Docker 命名卷**时，将核对过的 `client-ca.crt` 放在仓库外的私有目录。以下示例假定它位于 `$HOME/.config/taleshelf/`。若使用了自定义卷名，请相应修改。命令不会覆盖已有证书。

```sh
docker run --rm --network none \
  --mount type=bind,src="$HOME/.config/taleshelf/client-ca.crt",dst=/ca.crt,readonly \
  --mount type=volume,src=taleshelf-keyrings,dst=/run/secrets \
  alpine:3.22 sh -ec '
    dst=/run/secrets/taleshelf_factory_ca.pem
    test -s /ca.crt && test ! -e "$dst" || exit 1
    cp /ca.crt "$dst"
    chmod 0644 "$dst"
  '
```

**使用 Linux 目录挂载**时，将公共证书放入 `TALESHELF_SECRETS_DIR` 指向的目录，命名为 `taleshelf_factory_ca.pem`，确保容器用户 10001 可读。只调整该公共文件的权限，保持密钥环和目录的原有保护。自定义部署也可把同一个公共文件只读挂载到两个容器的 `/run/secrets/taleshelf_factory_ca.pem`。

在定义过 [`ts` 函数](deployment.md#构建和启动)的终端检查两端，输出的摘要必须彼此相同，也必须与核对过的文件相同。

```sh
ts run --rm -T --no-deps --entrypoint sha256sum api /run/secrets/taleshelf_factory_ca.pem
ts run --rm -T --no-deps --entrypoint sha256sum worker /run/secrets/taleshelf_factory_ca.pem
```

## 3. 添加来源并授权

1. 管理员进入 **管理 → 语音与 AI → 语音合成 TTS → 添加来源**，选择 **Speech Factory**，将来源命名为“语音工厂”。
2. 填写 HTTPS 地址和密钥。使用上一步的公共证书时勾选 **使用专属根证书**。选择 **保存并测试连接**。
3. 打开 **模型与个人声音权限**，只对已安装并试读成功的模型勾选 **允许用户用私有参考声音调用这款模型** 并保存。保持来源启用。

![已有来源升级后，Qwen 和 Cosy 保留授权，Breeze TTS 2 默认未开放](images/factory-models.webp)

连接测试使用随机任务编号探测鉴权，无法识别实际安装的模型。书架内置 `qwen3-tts`、`cosyvoice3` 和 `breeze-tts-2`。工厂不提供公共预设、试听音色或书籍默认声音。

**已有来源升级**　[升级听书架](redeploy.md)时，迁移 0053 自动补入 Breeze TTS 2，默认不开放个人声音权限。原有模型设置和来源版本保持不变，无需删除或重建来源。要开放 Breeze，请先排空该来源的任务，再修改模型权限。保存会影响[同一来源的所有模型](tts-and-playback.md#语音工厂配置)。

## 4. 用自己的声音读一节

1. 在 **参考声音** 上传有权使用的中文录音，语言选普通话。长度为 3–30 秒。Qwen 和 Cosy 建议先试 3–5 秒的完整短句，Breeze 建议先试 5–8 秒。填写与录音逐字一致的文本，最多 2,000 字，书架不会自动截短样音。
2. 打开书中一节，选择生成音频。选择 **我的参考声音**、工厂模型和录音。语速范围为 0.8–1.3，默认 1。质检上限留空表示沿用服务端配置。
3. 按需设置读音或停顿，点 **加入生成队列**。完成后回到阅读页，对照音频和分段时间轴。带警告的成品可以播放，点开质检结果可定位需要重听的段落。

![生成面板里已选择 Breeze TTS 2 和 6 秒的普通话参考录音](images/factory-generate.webp)

![同一节正文分别保留两份成品，右侧可播放、下载和查看质检状态](images/orbit-glass-reader-desktop.webp)

截图使用演示书目和测试信号，仅用于展示接入流程。工厂的真实推理样例与测量条件见[合成验证记录](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/benchmarks.md)。

## 常见问题

| 现象 | 先检查什么 |
| --- | --- |
| 测试连接失败 | API 容器能否解析并访问目标，证书地址是否匹配，工厂白名单是否包含实际出口 IP，密钥是否正确。 |
| 来源在线但无法选择 | 查看来源开关、个人声音授权、语种、时长与逐字稿。不要在管理员预设里找工厂模型。 |
| 能连接但提交失败 | 在工厂主机重跑同配置的 `doctor` 和短句试读，再核对后台进程的证书挂载、网络和模型资源。 |
| Breeze 提示保留符号 | 从朗读内容和逐字稿中移除半角方括号及 `<ins_bos>` 等控制标记。方括号拼音写在注音提示里，供工厂质检。 |
| Breeze 上下文超限 | 换用更短的录音及对应逐字稿，或拆分过长的读音，从生成面板重新提交。完全重试会复用原来的输入。 |
| 长时间等待显卡 | 检查工厂任务状态和空闲显存。排队、加载和补录均可能增加等待时间。 |
| 进度长时间不变 | 合成质检与局部补录阶段进度百分比可能长时间不变，这不等于失联。后台会按工厂返回的 `Retry-After` 到期及时轮询，不会因停滞自动取消、重发、自动重试失败或放行另一远端作业。 |
| 失败提示 `FACTORY_AUDIO` | 属于终态失败，表示部分内容没有可用录音，后台不会自动重试。请先核对正文、读音/停顿规则与参考录音，再由用户确认手动重试：仍在 `reuse_until_ms` 内时可用普通重试复用已通过片段，过期或需调整输入时改用完全重试或重新提交。 |
| 想复用失败任务 | 保持原文版本、配置和参考声音不变，先看[重试与清理规则](tts-and-playback.md#整节任务)。暂停本地任务不一定能暂停已被远端接收的工作。 |

## 如何判断占槽与跨来源影响

语音工厂来源固定为单槽（`max_concurrency=1`），同一工厂来源同一时间只允许一个远端合成任务占用槽位。

- **在界面或接口判断**：查看队列与任务详情中的 `holds_slot`、`phase`、`percent` 和 `unconfirmed`（详见[整节任务接口](factory-api.md#查看和控制任务)）。当任一任务处于 `uncertain`、`resend` 或 `poll` 阶段（包括已暂停但仍在只读轮询的尝试，或尚未结束的非当前尝试），或者存在 `holds_slot=1` 的远端清理记录时，该来源的后续 `pending` 排队任务会继续等待，直到占槽释放。
- **在只读 SQLite 中核对汇总**：切勿输出原文、凭据或个人信息，只看按来源与阶段汇总的计数：

```sql
SELECT 'live' AS kind, provider_id, phase, count(*) AS rows
FROM tts_factory_live
WHERE phase IN ('uncertain', 'resend', 'poll')
GROUP BY provider_id, phase
UNION ALL
SELECT 'deletion', provider_id, 'holds_slot=' || holds_slot, count(*)
FROM tts_factory_deletions
WHERE holds_slot != 0
GROUP BY provider_id, holds_slot;
```

- **不互相阻挡的工作**：
  - 同一工厂来源上已经进入 `ready` 阶段、等待本地下载验证与入库发布的成品不占用远端槽位，不会被占槽任务或待清理记录阻挡。
  - 其他语音来源（例如 MiniMax、xAI、VoiceStudio 或另一台独立的语音工厂来源）、试听（demo）以及全局识别检查槽位独立调度，不受某一工厂来源占槽等待的影响。

## 更换根证书

> 本节用于既有实例。**修改模型配置会影响该来源下所有用户和模型的未完成、可重试和待发布任务**，并可能触发远端清理。已在书架发布的音频保留。请先排空工作。仅轮换同一目标上的密钥时，按[凭据更新说明](tts-and-playback.md#语音工厂配置)操作。

所有勾选专属根证书的来源共享同一个文件。每个任务和清理记录都保存了文件**完整字节**的 SHA-256。换行改变也会改变身份。文件允许一份或两份不同的完整 PEM `CERTIFICATE`，支持 LF 和 CRLF，块之间只可附加空行。缺失、重复、截断、格式错误或多余内容会导致整份拒绝。

分两次切换。第一次从旧根切到“旧根和新根”合并文件，确认服务换上新证书后仍能通信。第二次从合并文件切到单独的新根。每次都执行以下流程。

1. 停止接受这些来源的新任务。保持来源启用，保留原地址、密钥、设置和原证书文件，允许老任务与清理完成。停用来源会撤销尝试并触发清理。暂停任务仍占有原身份。待发布、可复用和已暂停的任务都必须得到处理。
2. 用只读 SQLite 连接检查以下汇总。只核对摘要，避免输出凭据、原文和个人信息。两个结果中都不能存在上一个摘要。`holds_slot=0` 的清理也要等完，`holds_slot=1` 还会阻挡领取新任务。切勿手工删除记录或改写摘要。

```sql
SELECT 'live', ca_sha256, phase, count(*) AS rows
FROM tts_factory_live
GROUP BY ca_sha256, phase
UNION ALL
SELECT 'deletion', ca_sha256, 'holds_slot=' || holds_slot, count(*)
FROM tts_factory_deletions
GROUP BY ca_sha256, holds_slot;
```

3. 同时停止 API 与所有后台进程，原子替换证书文件。用上面的两个 `ts run` 命令比较摘要，确认与准备好的文件完全一致。
4. 以相同的 Compose 配置重建两端，逐一测试每个来源的连接和授权，确认正常后恢复接单。

如果发现旧摘要的任务仍需联网，先暂停新提交，恢复上一步**一字节不差**的文件，等清理结束后再换。每个阶段都要确保旧链仍受信任，直至相关工作全部完成。
