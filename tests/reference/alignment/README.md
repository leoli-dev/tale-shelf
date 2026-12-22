# 时间轴对照测试

[开发与测试](../../../docs/development.md) · [跟读格式](../../../docs/tts-and-playback.md#跟读与字幕)

API、后台进程和测试均在 Linux 容器中运行。[Rust 对齐器](../../../src/audio/align.rs)兼容 AudioBookMaker 的第 1 版时间格式，区间按 UTF-16 计数，左闭右开，时间单位为秒。参考实现版本为 `66c33c1`。

## 兼容样例

[输入与预期结果](../../fixtures/alignment/)使用合成数据。预期结果由参考实现在 Linux Swift 6.2.4 环境生成。Rust 测试逐项比较区间，时间允许十亿分之一秒误差，SRT 和 VTT 要求字节完全一致。运行测试无需安装 Swift。修改 Rust 实现时保留独立的预期结果。

[Unicode 数据表](../../../src/audio/speech_text_tables.json)包含 Foundation 标量折叠、字母与十进制数字属性、字素扩展及空白字符。样例覆盖代理对、组合标记、表情、全角数字、假名、谚文和混合文字。

## 朗读完整性

[内存样例](../../../src/audio/alignment_cases.rs)生成文字、识别词元和时间戳，覆盖重复段落中漏读或完整读出、独特末尾缺失，以及跨 62 个窗口的长文。长文同时检查缺失总数和每个窗口的损失。后台测试另覆盖发布、失败、恢复及服务健康状态。

在仓库根目录执行。第一条命令会重写合成输入。第二条运行 Rust 对齐测试并用 FFmpeg 检查字幕，第三条包含后台进程测试。

```sh
docker run --rm --network none -v "$PWD:/workspace" -w /workspace \
  python:3.13-slim python3 -I tests/reference/alignment/make_cases.py
docker compose -p taleshelf-alignment --env-file .env.example -f compose.test.yaml \
  --profile tools run --rm -T toolchain bash tests/reference/alignment/verify.sh
docker compose -p taleshelf-alignment --env-file .env.example -f compose.test.yaml \
  --profile tools run --rm -T toolchain cargo test --locked tts14b
```
