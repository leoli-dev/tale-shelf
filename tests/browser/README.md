# 浏览器检查

[开发与测试](../../docs/development.md) · [模拟语音服务](../mock-tts/README.md)

这些可选的回归脚本在隔离的 Linux 容器中验证网页界面，与常规的四组检查分开。部分脚本绑定特定浏览器版本或外部视觉基准。触摸模拟与合成音频适合检查事件和时间轴，不能代替目标设备上的手势、屏幕阅读器、WebKit 和实际收听验证。

## 运行前

- 从仓库根目录开始。每次使用仓库外全新、空白、绝对路径的 `EVIDENCE_DIR`。输出可能含会话、视频、日志及当前 Git 差异，请私下保存。
- 需要设计对照的脚本从 `DESIGN_ROOT` 读取对应 HTML、图像和字体。这些材料没有随仓库分发。没有基准时可以选择下面的独立检查。
- 全栈脚本使用一次性项目、测试账号和模拟媒体。不要指向已有部署或真实书库。若 Docker 地址池不足，可为支持的脚本设置未使用的私有网段 `CI_SMOKE_NETWORK_SUBNET`。
- 先阅读选定脚本的前置条件。部分选择器、模型目录和页面预期只适用于特定版本。

## 独立检查

章节删除后的键盘焦点测试覆盖取消、请求迟延和完成。

```sh
EVIDENCE_DIR=/absolute/path/to/empty-focus-run \
sh tests/browser/chapter-delete-focus.sh
```

阅读滚动场景使用 5,000 段合成文本和模拟 WAV。请把 `FE15_BASE` 设为当前仓库中实际存在的对比版本。两个版本分别在临时容器内提供服务。下例以最新提交对比工作目录。

```sh
FE15_BASE=HEAD EVIDENCE_DIR=/absolute/path/to/empty-reader-run \
sh tests/browser/fe-15-reader-scroll.sh
```

结合 `results.json`、`baseline-sha.txt`、`source.patch` 检查跟随、跳转、书签、文本选择、迟到的进度读取和手势打断。对比时保持相同窗口尺寸，分别验证播放和暂停。

## 设计对照与全栈场景

按脚本实际要求准备外部材料。以下路径需自行替换。

```sh
DESIGN_ROOT=/absolute/path/to/external/assets/design \
EVIDENCE_DIR=/absolute/path/to/empty-import-run \
sh tests/browser/core-03-import.sh
```

| 脚本 | 场景与附加依赖 |
| --- | --- |
| `core-01-shell.sh`、`fe00-fault-states.sh` | 登录、改密、权限、键盘、加载和错误状态 |
| `core-03-import.sh`、`core-04-library.sh` | 导入和续传、编码、章节移动、回收站、阅读、编辑及版本冲突 |
| `core-05-reading.sh`、`core-06-backup.sh` | 阅读设置及备份。阅读测试要求 `AA_REFERENCE_DIR` 指向[清单](core-05-aa-references.json)中的四张截图所在目录。 |
| `tts-01` 至 `tts-04` | 来源、后台中断与租约恢复、单节音频、播放器和键盘 |
| `tts-05` 至 `tts-08` | 三种模拟来源、目录、鉴权、重试、模型授权和试听 |
| `tts-09-continue-reading.sh`、`tts-09-mock-acceptance.sh` | 继续阅读、导入、播放、删除和双账号隔离。`RECORD_VIDEO=0` 跳过录屏。 |
| `tts-11-batch.sh`、`tts-12-read-along.sh` | 批量入口、队列操作、媒体时钟、字幕和跳转 |
| `ux-01` 至 `ux-09` | 导航、书库、书籍、书签、设置、声音语言、预设、生成和队列 |
| `fe-16` 至 `fe-19` | 播放就绪、逐词跟随、收起播放器和拖动进度 |

全栈演练请结合各阶段报告与 `coverage.json`、`file-cleanup.json`、`port-bindings.txt`、`cleanup.txt` 复查。输入大小、模型响应和延迟都是模拟值。

## 如何看视觉对照

脚本支持时，在 390 × 844 和 1440 × 900 CSS 像素、设备缩放 2 下对比两个主题。补充覆盖 320 和 768 宽度。阅读裁剪对比之前先看原始截图，确认基准主题、替代字体和排除区域。

[图像比较工具](design-compare.cjs)接收 JSON 数组。每项提供 `name`、`design`、含宽高的 `viewport`、`theme`，以及 `url` 或已有的 `actual` PNG。若已有截图，在含 Node 和 FFmpeg 的 Linux 测试容器中将材料挂在 `/evidence` 后执行以下命令。此模式不启动浏览器。

```sh
EVIDENCE_DIR=/evidence node tests/browser/design-compare.cjs --images-only /evidence/manifest.json
```
