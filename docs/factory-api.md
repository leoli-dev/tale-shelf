# 语音工厂的整节任务接口

[图文接入](factory.md) · [生成与播放](tts-and-playback.md) · [听书架 OpenAPI](../api/openapi.yaml) · [工厂的原生接口](https://github.com/leoli-dev/tale-shelf-speech-factory/blob/main/docs/api.md)

本页面向接入**听书架**的客户端。请求路径都相对于 `/api/v1`，使用当前所有者的[会话、CSRF 和幂等键](api.md)。工厂的后端凭据不进入浏览器。书架直接处理整节任务，不走旧的试听、分片规划、自动朗读、额外转写或付费 AI 路径。

## 生成第一节

1. `GET /tts/clone-models` 读取已启用来源中存在且 `clone_enabled=1` 的模型。工厂条目的 `provider_kind` 为 `factory`，`model_key` 为 `qwen3-tts`、`cosyvoice3` 或 `breeze-tts-2`。请用所选条目的 `model_id` 提交生成请求。返回在线状态、逐字稿要求、不兼容的参考声音编号、语言和选项结构，省略上游地址、凭据与私有录音内容。
2. `GET /reference-voices` 读取当前账号的参考声音和逐字稿。工厂要求 3–30 秒中文录音和非空逐字稿。其他账号的编号返回 404。
3. `GET /sections/{id}` 读取刚看到的 `current_revision.id`。生成时为该次操作创建随机 `Idempotency-Key`，用 `POST /sections/{id}/generate` 提交。下面所有占位编号均须换成实际返回值。

```json
{
  "model_id": "<模型编号>",
  "reference_voice_id": "<录音编号>",
  "revision_id": "<刚刚读取的正文版本编号>",
  "options": {
    "speed": 1,
    "max_failed_char_percent": 10
  }
}
```

`options` 可以省略。语速 0.8–1.3，质检上限 0–100，省略时沿用模型或工厂默认值。`X-Reference-Version` 可选，先检查归属、可用性，再核对版本。工厂请求不能同时携带 `X-TTS-Planner`、旧质检授权、`narration_auto`、CosyVoice 专用字段或公共预设。

`revision_id` 可选，但提交非空 `readings` 或 `breaks` 时必填。只允许当前版本，过期返回 `412 VERSION_MISMATCH` 并且不写入。正文版本参与幂等摘要，防止规则误用到未看过的文字上。

| 范围 | 限制 |
| --- | --- |
| 单节生成请求的 JSON | 17 MiB。超过返回 `413 PAYLOAD_TOO_LARGE`。其他路由不随本接口扩大。 |
| 工厂配置 JSON | 16 MiB。首次提交或重试超出时返回 `413 FACTORY_CONFIG_TOO_LARGE`，原任务保留。 |
| 原文 | 默认 16 MiB，按 UTF-8 字节计，包含存在的 BOM。书架正文另受[导入限制](library-and-import.md)约束。 |

## 读音、停顿和坐标

所有位置以绑定版本的原始 Unicode 标量从 0 开始计数，区间左闭右开。不要直接用 JavaScript 字符串的 UTF-16 下标。

- `readings[].spoken` 可以包含汉字、英文或数字。`phonetic` 可以省略或为 `null`，表示不用注音覆盖。提供时必须是非空字符串。方括号拼音只替代 `spoken` 中的汉字，其他字符必须逐一匹配。
- `breaks[].end_char` 使用相同的原文坐标，`pause_ms` 为 0–3,000 毫秒。停顿不能从中间切开一个连续词、指定读音或自动序数词，分别对应 `break_inside_word`、`break_inside_reading` 和 `break_inside_ordinal`。
- 无法分割的单词或读音超过模型上限会得到 `reading_too_long`。CosyVoice 3 为 88 字符，Qwen3-TTS 和 Breeze TTS 2 为 90 字符。
- Breeze TTS 2 按自然文本朗读，`phonetic` 用于质检。实际朗读内容（含 `spoken`）和参考音逐字稿不能包含半角方括号或匹配 `<[A-Za-z0-9_]+>` 的标记，例如 `[S1]`、`<ins_bos>`。合法的方括号拼音仍可写入 `phonetic`。

### 中英混排

普通外文、缩写、品牌、数字、日期和中英混排可以直接提交。书架保留原文，不强制补读法或音译。工厂 0.6 将连续的非汉字字母和数字视为一个词，包括 `café` 一类非 ASCII 拼写。

常用内部连接符包括点号、直引号或弯引号、连字符、下划线、斜杠、`&`、`@` 和 Unicode 横线。数字之间的逗号和冒号、数字之后的百分号、字母或数字之后的 `+`、`#` 也可属于同一词。句末标点单列，例如 `U.S.A.` 分成 `U.S.A` 和句号。单独的外文单词也会朗读。

计数以原文 `isalnum()` 为准，汉字、字母、数字各算 1。`kid` 算 3，`café` 算 4。保留一至四位数字的“第 N 章”自动读法。手动规则可以覆盖相同范围或切开一个词。包含非汉字朗读的片段会标记 `aligned=false`，未标注时才计入提示性的 `unaligned_unmarked`。

### 输入拒绝

`422 FACTORY_SECTION_INVALID` 的 `error.diagnostic` 只含字段、原因、必要的码点区间或规则序号。批量时还可含该账号的节与正文版本编号。它不含正文、读音内容、逐字稿或上游原始消息。客户端可以保留声音及选项，在已经加载的原文中定位。逐字稿不合法时返回 `REFERENCE_VOICE_INELIGIBLE` 和对应诊断。

若工厂返回 `422 invalid_section_or_reference`，书架将任务记为 `FACTORY_UPLOAD_REJECTED`。先检查服务版本是否支持未标注的外文、连接符和数字，然后有针对性地缩短读音、调整停顿或更换参考音。远端失败响应附带的异常诊断只验证是否为 JSON 对象，书架不保存或转发。格式错误按协议错误处理。

## 批量与去重

`POST /books/{id}/generate-batch/preview` 与 `POST /books/{id}/generate-batch` 支持相同模型、录音和选项，不传逐节读音和停顿。每一节独立检查。被拒绝时返回该节的 `section_id`、`revision_id` 和问题范围，且不会写入部分任务。超过 2,000 节的整书或大范围批量一次提交即可，后端自动分事务切片（每事务最多新增 2,000 个任务）并归入同一个逻辑批次。批量控制使用 `/batches/{id}/{pause|resume|cancel|retry}`；其中 `/batches/{id}/retry` 统一重试本批内可重试的失败成员，优先按未过期可复用轮次复用重试，复用失效或首轮被拒时自动回退为完全重试，自动跳过待清理（`needs_disposal`）或已有活动任务的成员。

单节提交、批量预览、批量提交和重试都比较完整的生成条件。包括正文版本、所有者、来源、模型、冻结的参考声音绑定、规范化的选项及按位置排序的读音和停顿。对象键序、等值数字的写法、显式默认值与省略后解析的同值不会产生新身份。请求尝试编号不参与。带规则的单节任务不会阻挡不带规则的批量任务。

## 查看和控制任务

用 `GET /jobs/{id}` 或 `GET /queue` 查看本地编号对应的进度。响应不暴露远端任务编号、摘要、逐字稿或请求规则。

| 字段 | 含义 |
| --- | --- |
| `attempt_no`、`phase`、`percent` | 当前轮次、远端阶段与百分比。尚未确认时显示本地阶段。 |
| `failure_preview` | 脱敏失败摘要，最多八个已排序的问题范围。 |
| `reuse_until_ms` | 此次结果可以复用到何时。 |
| `holds_slot`、`unconfirmed` | 是否占用来源槽位，远端提交是否仍待确认。 |
| `needs_disposal` | 是否必须先取消并清理远端资源。 |
| `quality_verdict`、`quality_summary`、`warning_count` | 发布后提供的质检结论、统计和警告数。 |

用 `POST /jobs/{id}/pause`、`/resume` 或 `/cancel` 控制自己的任务。暂停阻止新提交和发布。恢复已有就绪结果时继续入库，不会再提交一遍。尚未确认的最终提交保留 `unconfirmed=true` 和 `holds_slot=true`，后台继续查询，用户可以取消。

### 如何选重试方式

若 `error_code` 为 `FACTORY_BREEZE_CONTEXT_TOO_LONG`（`failure_preview.code` 为 `breeze_context_too_long`），参考音、逐字稿与朗读片段合计超出模型上下文上限。请换用更短的录音和对应逐字稿，或拆分过长的读音，再提交新的生成请求。完全重试沿用原输入。

| 状态 | 可以做什么 |
| --- | --- |
| 就绪但结果过大，或远端文档永久无效，`needs_disposal=true` | 先取消并清理。记录可能在 `GET /jobs/history?status=failed` 保留超过 30 天，直到显式取消。 |
| 可复用的失败，例如仍在 `reuse_until_ms` 内的 `FACTORY_QUALITY`，或重试子任务被拒绝 | 调用 `POST /jobs/{id}/retry`，推荐带刚看到的 `{"attempt_no": 2}`，其中 2 替换为实际轮次。 |
| 复用过期、远端身份缺失或冲突（`FACTORY_EXPIRED`、`FACTORY_CONFLICT`） | 重新提交一节或一批。允许的失败任务也可原位“完全重试”。 |
| 已完成或已取消 | 从单节或批量入口重新生成。已完成的音频不会通过旧任务重新发布。 |

普通重试可省略正文、发送 `null`，或只提交一个整数 `attempt_no`。其他结构或多余字段返回 422。轮次必须仍与当前一致。切换前重新检查冻结配置、授权和原始 WAV。校验或配置大小检查失败时保留旧任务。

`POST /jobs/{id}/retry_full` 在原有任务及队列位置发起新轮次，采用新的远端 UUID，不指定 `retry_of`。仅对本账号无待处置资源的工厂失败任务开放。它重查授权、配置和录音，把旧可复用轮次转入远端清理。若已有同条件活动任务，返回 `409 JOB_EXISTS`。队列历史、批量成员和本节音频面板都可以找到 **完全重试**。

## 下载和定位警告

已发布成品的接口均按所有者隔离，报告使用私有、禁止存储的缓存策略。

| GET 路径 | 内容 |
| --- | --- |
| `/audio/{id}/file` | MP3，支持 Range、206、304 和 ETag。 |
| `/audio/{id}/timings` | 片段毫秒图或 UTF-16 与秒的时间轴。详见[跟读格式](tts-and-playback.md#跟读与字幕)。 |
| `/audio/{id}/alignment` | 工厂成品状态为 `done`、粒度为 `chunk`。 |
| `/audio/{id}/quality` | 质检摘要、结论、警告数和坐标单位。 |
| `/audio/{id}/quality/warnings` | `after` 为不含自身的序号，`limit` 为 1–200。同时给出冻结原文标量范围、UTF-16 偏移和毫秒区间。 |
| `/audio/{id}/reports/timeline`、`/audio/{id}/reports/quality` | 单独取得原样保存的两份工厂 JSON。 |

对工厂成品强制重新识别或使用旧的 `POST /jobs/audio/{id}/check` 均返回 422。旧版遗留检查任务在本地结束，不调用识别或合成。管理员重试与批量补算也会排除工厂成品。

## 后台如何确保入库完整

1. **控制权**　验证 WAV、报告、媒体复制与计算摘要等长操作在 SQLite 写事务外执行，让租约能够续期。每次查询、上传或下载前，先重读目标与根证书并比较冻结的地址和摘要，再用短事务和数据库时钟重查租约、当前轮次、授权与用户操作。失去租约、撤销或控制变化会阻止后续请求。
2. **录音**　只读查询或下载前无需每次重读完整录音。在上传和最终发布事务前均完整核验原始 WAV。发布时重查轮次、来源、正文版本、配置和授权，按 SQL 执行时的数据库时钟判断租约是否有效。
3. **成品**　按已接受的摘要和资源编号确认任务。流式下载 MP3 和两份 JSON 到临时目录，核对长度与 SHA-256。用文件解复用器完整解码 24 kHz 单声道 MP3，处理 Xing/LAME 无缝裁剪。有效样本数和时长必须与时间轴完全一致。核对质检证据，将警告原文区间一次映射为 UTF-16 偏移。
4. **发布**　在受控暂存目录创建独立的 0600 私有文件，边复制边算摘要，刷盘后再次核对。只在媒体锁和短写事务内提升已验证的副本。原下载文件的可写句柄不会影响发布结果，全程无需在内存保存整节 PCM 或 MP3。
5. **清理与恢复**　不可变媒体、原始报告、警告索引和冻结正文的绑定提交成功后，才安排远端删除。若提升文件后提交失败，移除本次媒体及对齐文件，保留可重新发布的结果。中断后回收无引用文件，复用已确认资源。网络、存储或录音暂时异常采用有上限的退避。占用远端槽位的清理只阻挡可能占用该槽位的工作，不阻挡已就绪的本地发布。

取消或撤销授权会阻止入库并安排远端清理。备份包含已发布媒体和数据库中的报告、警告索引。恢复后的隔离规则见[离线恢复](backup-restore.md#恢复后发生哪些变化)。
