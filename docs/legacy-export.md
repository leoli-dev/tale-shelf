# 从早期版本一次性导出 TXT

[项目首页](../README.md) · [当前版本的备份与恢复](backup-restore.md)

[旧库导出器](../scripts/legacy/export-legacy-txt.py)仅用于数据库格式不兼容的早期书库。在 Linux 容器里使用 Python 标准库即可。

1. 先停止旧库写入，准备包含 `app.sqlite` 与 `media/` 的一致副本。设置 `SNAPSHOT_DIR` 为副本的绝对路径。若需合并 WAL，请只在临时副本上做检查点。
2. 设置 `EXPORT_PARENT` 为另一个私有、可写目录。目录下不能已有 `new-export`。保持输入只读挂载。
3. 在项目根目录运行以下命令。

```sh
docker run --rm --network none \
  -v "$PWD/scripts/legacy:/scripts:ro" \
  -v "$SNAPSHOT_DIR:/snapshot:ro" -v "$EXPORT_PARENT:/export" \
  python:3.13-slim python3 -I /scripts/export-legacy-txt.py \
  --db /snapshot/app.sqlite --media /snapshot/media --out /export/new-export
```

程序按书、章、节的顺序编号，生成 LF 换行的 UTF-8 TXT。`summary.json` 汇总数量和 Unicode 码点长度。名称冲突时自动加后缀，空章也会保留。遇到不安全路径或非空引用指向的内容缺失时会停止。

第 72 版结构中的显式标题事件（含空值重置）、已发布的上下文标题和源标题沿用旧阅读器的优先级。基于版本但没有清单的书籍，按原始码点范围将每个旧章导出为一节。

输出目录权限为 0700，文件为 0600。若存在 `.INCOMPLETE`，请将这次输出视为不完整，在全新目录重试。不要把导出和摘要放入 Git 或远端日志。先核对数量、标题和正文抽样，再[重新导入](library-and-import.md)。自动化测试仅使用合成样例。
