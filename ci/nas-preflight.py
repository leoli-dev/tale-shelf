"""检查渲染后的部署配置，不挂载宿主机数据。"""
import copy
import json
import os
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

checks = runpy.run_path("deploy/check-nas.py")
services = json.load(sys.stdin)["services"]
revision = "a" * 40


def rejected(check, *args):
    try:
        check(*args)
    except SystemExit:
        return
    raise AssertionError("unsafe deployment accepted")


config = checks["check_config"]
config(services, revision)
rejected(config, services, "b" * 40)
for change in (
    lambda s: s["gateway"]["ports"][0].update(host_ip="0.0.0.0"),
    lambda s: s["api"]["environment"].update(TALESHELF_ORIGIN="https://localhost"),
    lambda s: s["worker"].update(image="other:local"),
    lambda s: s["migrate"].update(build={"context": "."}),
    lambda s: s["init-volumes"]["volumes"][0]["bind"].update(create_host_path=True),
    lambda s: s["api"]["volumes"].pop(),
    lambda s: s.update(mock={}),
):
    bad = copy.deepcopy(services)
    change(bad)
    rejected(config, bad, revision)

# Simulate findmnt responses on tmpfs. Verify real disks separately on the guest.
storage = checks["check_storage"]
with TemporaryDirectory() as root, TemporaryDirectory(dir="/dev/shm") as data:
    paths = {"/data/state": Path(root, "state"), "/run/secrets": Path(root, "keys"),
             "/data/media": Path(data, "media"), "/data/backups": Path(data, "backups")}
    for target, path in paths.items():
        path.mkdir()
        path.chmod(0o750)
        os.chown(path, 0 if target == "/run/secrets" else 10001, 10001)
    key = paths["/run/secrets"] / "taleshelf_master_keys"
    key.write_bytes(b"synthetic")
    key.chmod(0o600)
    os.chown(key, 10001, 10001)
    with patch("subprocess.check_output", side_effect=lambda cmd, **kw:
               "ext4 " + Path(cmd[-1]).name):
        rejected(storage, paths, "wrong", "backups")
        rejected(storage, paths, "media", "media")
        rejected(storage, {**paths, "/data/state": paths["/run/secrets"]}, "media", "backups")
        rejected(storage, {**paths, "/data/media": Path(data, "absent")}, "media", "backups")
        storage(paths, "media", "backups")
        key.chmod(0o644)
        rejected(storage, paths, "media", "backups")
print("NAS Compose and simulated storage checks passed")
