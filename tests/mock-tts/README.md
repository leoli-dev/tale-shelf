# 隔离的模拟语音服务

[冒烟测试](../../docs/development.md#完整检查)在临时 Docker 网络里启动这些服务。只使用虚构的文本、录音和凭据。[模拟配置](../../compose.mock-tts.yml)本身不发布端口，但在测试程序以外叠加常规部署时仍会发布网关端口。控制接口没有鉴权，请与正式网络隔离。

本服务原创代码采用 [MITNC-1.0](../../LICENSE)。镜像包含[项目声明](../../NOTICE)。FFmpeg 等[第三方组件](../../THIRD_PARTY_NOTICES.md)保留各自的条款。

| 容器端口 | 服务 | 模拟行为 |
| --- | --- | --- |
| 8101 | MiniMax | 合成、声音目录、文件上传、声音克隆和转写 |
| 8102 | xAI | 合成、内置声音和自定义音色翻页 |
| 3901 | VoiceStudio | 发现、健康、模型、音色、个人声音注册与合成 |
| 8103 | 语音识别 | 为 `POST /v1/audio/transcriptions` 文件请求返回合成的识别结果 |
| 8199 | 测试控制 | 查看请求、注入错误、重置状态 |

`MOCK_KEY` 默认是测试占位值 `mock-key`。MiniMax 同步路径为 `POST /v1/t2a_v2` 和 `POST /v1/get_voice`。音频由 FFmpeg 生成，使用按音色确定的 200–600 Hz 正弦波、32 kHz 单声道、128 kbit/s MP3。时长为 Unicode 标量数乘每字秒数，至少 1 秒。

## 控制接口

`POST /__mock/state` 设置模拟状态。示例让接下来的两次对应请求返回业务错误。

```json
{
  "target": "minimax",
  "offline": false,
  "latency_ms": 0,
  "seconds_per_char": 0.05,
  "fail_next": [{"kind": "biz_1002", "times": 2}]
}
```

- `target` 可选 `minimax`、`xai`、`voicestudio`、`stt`，其余字段可省略。支持的故障因来源而异，包括 `http_429`、`http_500`、`auth`、`bad_audio`、`biz_1002`、`licence_required` 和 `voice_not_found`。语音识别用 `text` 指定合成结果。目录与健康检查也会消耗预设故障，独立场景之间请重置。
- `GET /__mock/requests?target=minimax` 按到达顺序返回最近 100 次请求，只保留最多前 50 个文本标量、长度及选定的非敏感字段。鉴权只记录布尔状态。
- `POST /__mock/reset` 清除控制项、观察记录、注册和上传计数。

模拟离线时接受并立即断开新 TCP 连接。响应关闭 HTTP/1 连接，确保下一次请求经过离线监听器。拒绝过大状态、超过 100 项的故障列表、过高延迟，以及高于 0.1 秒每字的时长设置。

## xAI 与恢复

`POST /v1/tts` 返回模拟 MP3 字节，检查语言、语速和 15,000 字符上限。`GET /v1/tts/voices` 返回五个带不同语言标签的内置音色。`GET /v1/custom-voices` 默认返回 403。设置 `MOCK_XAI_CUSTOM=1` 后，第一页返回模拟克隆音色，使用 `pagination_token` 取得空尾页。`target=xai` 可使用同类故障控制。

xAI 只记录路径、计数和字段是否存在，不保存正文、音色编号、参数值和密钥。冒烟测试覆盖鉴权、目录、片段拼接、同任务限流恢复、凭据更新、个人声音注册与成品发布。
