"""在挂载的 Docker 卷或目录中创建听书架主密钥环。"""

import base64
import json
import os


def main():
    path = "/run/secrets/taleshelf_master_keys"
    try:
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        raise SystemExit("密钥环已经存在，已停止操作以防覆盖。") from None

    with os.fdopen(fd, "w", encoding="utf-8") as output:
        key = base64.b64encode(os.urandom(32)).decode("ascii")
        json.dump({"schema_version": 1, "active_version": 1, "keys": {"1": key}}, output)
        output.flush()
        os.fchown(output.fileno(), 10001, 10001)
        os.fsync(output.fileno())


if __name__ == "__main__":
    main()
