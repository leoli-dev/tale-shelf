"""只对明确选定的本地 ZIP 条目运行按需启用的 Rust 诊断。

在仓库根目录使用已缓存的 Rust 工具链和依赖卷运行以下命令。
  docker run --rm --network none -v "$PWD:/workspace:ro" \
    -v "$REGISTRY:/usr/local/cargo/registry:ro" -v quality-build:/target \
    -e CARGO_TARGET_DIR=/target taleshelf-ci-rust:1.88.0 \
    cargo test --locked --offline --bin taleshelf audio::align::quality

将 TEST_BIN 设为上方输出的 /target/debug/deps/taleshelf-... 可执行文件路径。
将 ZIP 设为归档绝对路径，并且只列出需要的编号。
  docker run --rm --network none --read-only --cap-drop ALL \
    -v "$PWD/scripts/replay-quality.py:/run.py:ro" -v "$ZIP:/input.zip:ro" \
    -v quality-build:/target:ro taleshelf-ci-rust:1.88.0 \
    python3 -B /run.py "$TEST_BIN" ID1 ID2

两种视图共用一个识别器。候选结果须独立复核。
时间点不含词尾。本程序不会解压或写出文件。
"""
import json
import math
import re
import subprocess
import sys
import zipfile


def points(blocks):
    result = []
    for offset, _, times, tokens in blocks:
        for relative, text in zip(times, tokens, strict=True):
            point = offset + relative
            if not math.isfinite(point) or point < 0 or not isinstance(text, str):
                raise ValueError
            result.append(dict(text=text, start=point, end=point))
    if not result:
        raise ValueError
    return result


def replay(archive, binary, sample):
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", sample):
        raise ValueError

    def read(name, optional=False):
        path = f"on/{sample}/{name}.json"
        if optional and path not in archive.namelist():
            return None
        if archive.namelist().count(path) != 1:
            raise ValueError
        info = archive.getinfo(path)
        if info.file_size > 8 * 1024 * 1024:
            raise ValueError
        return json.loads(archive.read(info))

    asr = read("asr")
    second = read("second", optional=True)
    data = dict(
        reference=read("meta")["normalized"],
        product=points(asr["final"]),
        pieces=points((p["start"], *p["raw"]) for p in asr["pieces"]),
        local=None if second is None else dict(time=second["time"], neg=second["neg"]),
    )
    run = subprocess.run(
        [binary, "--ignored", "--exact", "audio::align::quality::replay::offline", "--nocapture"],
        input=json.dumps(data),
        text=True,
        capture_output=True,
        check=True,
        timeout=60,
    )
    metrics = [line for line in run.stdout.splitlines() if line.startswith("metric ")]
    if not metrics:
        raise ValueError
    for line in metrics:
        print(sample, line)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit("usage: replay-quality.py TEST_BINARY SAMPLE_ID ...")
    try:
        with zipfile.ZipFile("/input.zip") as archive:
            for sample in sys.argv[2:]:
                replay(archive, sys.argv[1], sample)
    except Exception:
        sys.exit("Replay failed. Check executable, sample IDs and archive schema.")
