# 听书架 HTTP 接口

[项目首页](../README.md) · [OpenAPI 3.1](../api/openapi.yaml) · [开发与测试](development.md)

使用提供书架页面的 HTTPS 网关，站点地址后追加 `/api/v1`。默认根地址为 `https://localhost:8443/api/v1`。下文的请求路径都相对于这个根地址。[接口定义](../api/openapi.yaml)是[网页端类型](../web/src/api/schema.ts)的生成依据，应与部署版本一致。

书架使用会话 Cookie。语音服务的 Bearer 密钥只用于书架后端向对应服务发起请求，切勿写进客户端代码。

## 离线接口索引

在项目根目录执行以下命令。首次运行可能需要拉取 Node 镜像，生成器本身不依赖 npm 软件包。

```sh
mkdir -p .local
docker run --rm --network none -v "$PWD:/workspace:ro" -w /workspace \
  node:22.16.0-bookworm-slim node scripts/api-index/build.mjs > .local/TaleShelf-API.html
```

用浏览器打开 `.local/TaleShelf-API.html`。按中文用途、路径、操作名或状态码搜索，展开接口查看参数、请求体和响应。页面只供查阅，无需登录，不向服务器发送请求。切换版本后请重新生成。

页尾展示 OpenAPI 文件的 SHA-256、[项目声明](../NOTICE)和 [MITNC-1.0](../LICENSE) 全文。分发时保留许可及限制。新增操作或标签时，按操作编号和标签名更新[中文索引](../scripts/api-index/zh-CN.json)。参数、结构和示例仍在 OpenAPI 中维护。

## 登录和读取书库

| 步骤 | 请求 | 客户端处理 |
| --- | --- | --- |
| 1 | `GET /auth/session` | 从空 Cookie 容器开始。返回 `user: null`、`csrf_token` 和 `__Host-taleshelf-anon`。匿名上下文有效 15 分钟。 |
| 2 | `POST /auth/login` | 发送匿名 Cookie 和令牌，正文含 `username`、`password` 和可选 `remember`。成功后**同时替换**为 `__Host-taleshelf` 和新的 `csrf_token`。默认会话 12 小时，`remember: true` 为 30 天。 |
| 3 | `POST /auth/password` | 若 `user.must_change_password` 为真，提交 `current_password` 和 12–256 字符的 `new_password`。再次更新会话和令牌，其他会话被撤销。 |
| 4 | `GET /books?limit=5` | 携带已登录 Cookie。新账号返回 `{"total":0,"items":[],"next_cursor":null}`。 |
| 5 | `POST /auth/logout` | 使用当前 Cookie 和令牌。204 没有响应体，随后丢弃本地会话。 |

所有 POST、PUT、PATCH、DELETE 都需要匹配的 Cookie、一个 `X-CSRF-Token` 请求头和与 `TALESHELF_ORIGIN` 完全一致的 `Origin`。非默认端口要保留，末尾不加斜杠。浏览器会设置来源并管理 Secure、HttpOnly Cookie。JSON 请求使用 `Content-Type: application/json`。

GET 和 HEAD 通常无需令牌。如需把读取绑定到具体会话，请使用该会话的当前令牌。只检查既有会话而不创建匿名上下文，可调用 `GET /auth/session?initialize=false`，并处理 204。

### 本机试跑

先[导出并核对公共根证书](deployment.md#启动检查)，在网页上完成首次改密。以下临时客户端用 Linux 主机网络访问回环网关，局域网部署需要替换 `origin`。密码交互输入，Cookie 只存在内存中。它只打印书籍数量并退出登录，不创建书或生成任务。

```sh
docker run --rm -it --network host \
  --mount "type=bind,src=$PWD/taleshelf-root.crt,dst=/ca.crt,readonly" \
  python:3.13-slim python3 -I -c '
import getpass, json, ssl, urllib.request as http
from http.cookiejar import CookieJar

origin = "https://localhost:8443"
client = http.build_opener(
    http.ProxyHandler({}),
    http.HTTPSHandler(context=ssl.create_default_context(cafile="/ca.crt")),
    http.HTTPCookieProcessor(CookieJar()),
)

def call(method, path, token=None, body=None):
    headers = {"Accept": "application/json"}
    if token:
        headers.update({"Origin": origin, "X-CSRF-Token": token})
    if body is not None:
        headers["Content-Type"] = "application/json"
        body = json.dumps(body).encode()
    req = http.Request(origin + "/api/v1" + path, body, headers, method=method)
    with client.open(req, timeout=20) as response:
        if response.status != 204:
            return json.load(response)

username = input("用户名 ")
password = getpass.getpass("密码 ")
anon = call("GET", "/auth/session")
session = call("POST", "/auth/login", anon["csrf_token"],
               {"username": username, "password": password})
try:
    if session["user"]["must_change_password"]:
        raise SystemExit("请先在网页上修改初始密码。")
    books = call("GET", "/books?limit=5")
    print("书籍总数", books["total"], "本页数量", len(books["items"]))
finally:
    call("POST", "/auth/logout", session["csrf_token"])
'
```

## 创建和编辑一节

请用测试账号和自写短句。每次写入都带上文的请求头，从上一步响应取得实际编号。

| 请求 | JSON 示例 | 版本条件 |
| --- | --- | --- |
| `POST /books` | `{"title":"灯塔来信","author":"云岬"}` | 保存书籍编号和响应 ETag。 |
| `POST /books/{book_id}/chapters` | `{"title":"潮落时分"}` | `If-Match` 使用书籍 ETag。响应版本属于书，从 `chapters` 中取新章。 |
| `POST /chapters/{chapter_id}/sections` | `{"title":"第一封信","text":"灯塔亮了。"}` | 使用带双引号的章节版本。返回正文对象和更新后的**章** ETag。 |
| `GET /sections/{id}` | 无请求体 | 保存 `current_revision.id`。 |
| `POST /sections/{id}/revisions` | `{"base_revision_id":"<当前版本编号>","text":"远方的灯塔亮了。"}` | 按正文中的基础版本检查冲突。 |

版本 3 对应 `If-Match: "3"`，双引号是值的一部分。移动和删除一节还需 `expected_chapter_id`。文件上传、编码选择和特殊符号确认见[书库与导入](library-and-import.md)。

## 翻页和重复提交

- `GET /books` 默认每页 30 条，`limit` 可取 1–100。将 `next_cursor` 做 URL 编码后作为 `cursor` 传回，保持账号、搜索条件和排序一致，遇到 `null` 结束。翻页期间若书籍可能变动，请按编号去重。其他列表也可能用 `offset` 或 `after`。
- 要求 `Idempotency-Key` 的请求，每次新的业务操作使用独立随机 UUID。结果不确定时用**同一个键和同一份输入**重试。换正文却复用键可能得到 `422 IDEMPOTENCY_KEY_REUSED`。没有重放键的写入先核对当前状态，特别是[生成音频](tts-and-playback.md#整节任务)。
- JSON 错误用 `error.code` 分支，`message` 为面向人的中文提示，例如 `{"error":{"code":"UNAUTHORIZED","message":"请登录"}}`。媒体、空响应和代理错误要先检查状态码及内容类型。

| 状态码 | 建议处理 |
| --- | --- |
| 401 | 核对凭据，必要时从全新匿名上下文重新登录。 |
| 403 | 检查来源、令牌、角色以及 `PASSWORD_CHANGE_REQUIRED`。 |
| 404 | 检查对象是否存在、归属哪个账号。其他账号的书籍编号也可能返回 404。 |
| 409 | 重新核对会话、版本或任务。正文冲突可能带 `error.current_revision_id`。 |
| 412、428 | 重新加载目标和父对象，复核后补齐写入条件。 |
| 413、415、422 | 分别检查上传限制、媒体类型和校验详情。 |
| 429 | 放慢重试。每个 API 进程中，登录、改密和管理员创建或重置密码共用每 60 秒 20 次、最多并发 2 次密码操作的限制。其他操作另有上限。 |
| 5xx | 检查服务健康状态，核对结果不确定的写操作。 |

[语音来源](tts-providers.md) · [个人声音](reference-voice-clone.md) · [队列、跟读与播放](tts-and-playback.md) · [生成类型和契约测试](development.md)
