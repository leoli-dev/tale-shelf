# 书库与 TXT 导入

[项目首页](../README.md) · [接口入门](api.md) · [OpenAPI](../api/openapi.yaml)

## 从网页添加正文

第一次导入文件夹时，在 `/import/new` 规划书籍和章节，在 `/import/{id}` 上传和复核。已有章节可以在 `/books/{book_id}/chapters/{chapter_id}/add` 粘贴或导入 TXT。

| 项目 | 限制 |
| --- | --- |
| 单个 TXT | 1 字节至 5 MiB |
| 规范化后的一节 | 最多 500,000 个 Unicode 标量 |
| 文件夹 | 最多 3,000 个 TXT，合计不超过 300 MiB |
| 单个相对路径 | 最多 4,096 个 UTF-8 字节 |

网页在应用内切换页面时可继续上传，同时最多三个文件。浏览器刷新后重新选择原文件夹。系统按相对路径、大小和 SHA-256 匹配，匹配失败的文件保留为待处理。GB18030 和 Big5 识别有歧义时，比较预览并手动选择。核对符号替换后再保存。整书导入完成后打开书籍，向章中追加则返回目标章。

## 浏览长目录

目录展开后，可以用浏览器的页内查找定位节名。长目录会按滚动位置分批显示操作按钮。进入「选择节」后，勾选章名旁的复选框会选中整章，包括尚未滚动到的节。

在「调整顺序」中，聚焦节的移动按钮，按 Enter 或空格拿起，用方向键移动，也可以按 Home 或 End 移到本章开头或末尾。再次按 Enter 保存，按 Esc 取消并返回原位置。

## 写入规则

以下路径相对于 `/api/v1`，先完成[登录并准备 CSRF 令牌](api.md#登录和读取书库)。

- **修改元数据与排序**　在 `If-Match` 中发送带双引号的版本。缺失返回 428，过期返回 412。冲突后刷新相关父级。ETag 可能属于父对象，例如创建一节返回节对象和该章的新 ETag。
- **移动或删除一节**　查询串还需 `expected_chapter_id`。后端同时核对章节身份和版本。编号格式不正确返回 400。若节已移动，重新读取父章。
- **编辑与恢复**　都会新建正文版本。编辑时发送 `base_revision_id`。409 时保留本地内容，与 `error.current_revision_id` 指向的版本比较。若写入响应丢失，重试前核对书籍和历史版本。
- **删除**　整本书先进入回收站，所有者仍能看封面，编辑前需恢复。**清空书籍、删除章或删除节会永久清除对应内容和受影响的版本历史。** 204 没有响应体。

## 预览 TXT

向 `POST /imports/decode-preview` 发送分部表单，包含 `file` 和可选的 `encoding`。每种候选编码最多返回 200 个 Unicode 标量的预览。编码确定后还会返回完整的规范化 `text`。预览不会保存正文。表单格式错误返回 `400 INVALID_MULTIPART`。之后可[创建一节](api.md#创建和编辑一节)。

## 用接口导入文件夹

以下示例只用一份文件。内容为 `灯塔[来信]。`，UTF-8 无 BOM、末尾不换行，恰好 17 字节。将清单以 JSON 提交到 `POST /imports`，使用全新的 `Idempotency-Key`。TXT 的相对路径需唯一，使用正斜杠。追加到现有书时，将 `book_title` 换成 `target_book_id`。

```json
{
  "book_title": "海岛记事",
  "chapters": [{
    "title": "第一章",
    "files": [{
      "rel_path": "第一章/夜航.txt",
      "title": "夜航",
      "byte_size": 17,
      "sha256": "39bf08abac8e0b5f0bfbb4f28b7210c8cc7e0061236ba322b3afb599d1fa5dcc"
    }]
  }]
}
```

1. 保存响应中的 `id` 和每个 `files[].idx`。用 `PUT /imports/{id}/files/{idx}?encoding=utf-8` 上传**原始字节**，发送 `Content-Type: application/octet-stream`。`X-Content-SHA256` 与清单摘要相同。省略编码可以自动检测。
2. 调用 `GET /imports/{id}` 复核各文件状态和计数。确需改编码时调用 `PATCH /imports/{id}/files/{idx}`，例如发送 `{"encoding":"big5"}`。
3. 用**另一个新的幂等键**向 `POST /imports/{id}/commit` 提交确认结果。追加到书中还需当前 `target_book_version`。只有明确要忽略未完成文件时才把 `skip_failed` 设为 `true`。每个独立请求丢失响应，都用它原来的键和正文重试。

```json
{
  "skip_failed": false,
  "confirmed_factory_replacements": [{"idx": 0, "encoding": "utf-8", "count": 2}]
}
```

成功返回 201 和书籍对象，保存的正文是 `灯塔【来信】。`。清单摘要对应原始文件，版本摘要对应保存后的正文。

## 复核特殊符号

无论是否连接语音服务，导入都在解码和统一换行后检查下列符号。源文件、标题、以往版本和手工编辑内容不受影响。

| 导入内容 | 复核后保存 |
| --- | --- |
| `[` 与 `]` | `【` 与 `】` |
| `<\|` 与 `\|>` | 竖线改为全角 `｜`，共用的竖线只计一次 |
| 除制表符和换行外的 C0 控制字符 | 每个字符替换为一个空格 |

`factory_replacement_count` 单独统计变化的 Unicode 码点，与解码错误分开。单节提交原始正文或文件和已复核的 `confirmed_factory_replacements`。文件夹按编号升序提交全部受影响且就绪的文件，即使选择跳过未完成项也一样。没有替换时省略此字段。缺失或过期返回 `422 IMPORT_REPLACEMENTS_UNCONFIRMED`，需重新复核。

## 暂存和清理

原始字节存放于 `tmp/imports/{import_id}/{idx}`，应用重启后仍在。提交、删除或由后台在七天后判定过期时，文件进入清理队列。删除失败会保留在队列内。[可移植备份](backup-restore.md)不包含原始上传文件。
