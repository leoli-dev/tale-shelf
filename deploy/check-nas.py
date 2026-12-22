"""通过标准输入读取 Compose 渲染的 JSON。在常规有根权限的 Linux Docker 主机上运行。"""
import ipaddress
import json
from pathlib import Path
import re
import subprocess
import sys


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def check_config(services, revision):
    require(set(services) == {"gateway", "api", "worker", "init-volumes", "migrate"},
            "Unexpected service list")
    gateway = services["gateway"]
    ports = gateway["ports"]
    require(len(ports) == 1 and ports[0]["target"] == 443, "Expected only HTTPS")
    port = ports[0]
    address = ipaddress.IPv4Address(port["host_ip"])
    require(any(address in ipaddress.ip_network(cidr) for cidr in
                ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")),
            "Set a specific private LAN IPv4 address")
    host = gateway["environment"]["TALESHELF_HOST"]
    label = r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?"
    require(len(host) <= 253 and re.fullmatch(fr"{label}(?:\.{label})+", host)
            and not host.rsplit(".", 1)[1].isdigit(), "Set a LAN hostname")
    origin = "https://" + host
    if str(port["published"]) != "443":
        origin += ":" + str(port["published"])
    api = services["api"]["environment"]
    require(api["TALESHELF_ORIGIN"] == origin, "HTTPS origin mismatch")
    require(not api.get("TALESHELF_BOOTSTRAP_ADMIN_PASSWORD"), "Clear bootstrap for restore")
    tag = gateway["image"].removeprefix("taleshelf-nas-gateway:")
    require(re.fullmatch(r"[0-9a-f]{40}", tag) and tag == revision,
            "Expected the full SHA from the release package")
    paths = {}
    for name, service in services.items():
        image = "taleshelf-nas-" + ("gateway" if name == "gateway" else "app")
        require(service["image"] == image + ":" + tag and "build" not in service
                and service["pull_policy"] == "never" and service["platform"] == "linux/amd64",
                f"{name}: expected matching offline image")
        if name == "gateway":
            continue
        require(not service.get("ports"), f"{name}: unexpected published port")
        targets = {"/data/state"}
        if name != "migrate":
            targets.update(("/data/media", "/data/backups"))
        if name in ("api", "worker"):
            targets.add("/run/secrets")
            env = service["environment"]
            require(env["TALESHELF_MASTER_KEYRING_PATH"] == "/run/secrets/taleshelf_master_keys"
                    and env["TALESHELF_ENABLE_FAKE_TTS"] == "0"
                    and not env["TALESHELF_TTS_ALLOW_HTTP_HOSTS"]
                    and env["TALESHELF_STT_ALLOW_DOCKER_HOST"] == "0",
                    f"{name}: check keyring and development settings")
        require({v["target"] for v in service["volumes"]} == targets, f"{name}: mount mismatch")
        for volume in service["volumes"]:
            target = volume["target"]
            path = Path(volume["source"])
            # Compose v2 omits the false field when rendering the bind object.
            require(volume["type"] == "bind" and volume["bind"].get("create_host_path", False) is False
                    and volume.get("read_only", False) == (target == "/run/secrets")
                    and paths.setdefault(target, path) == path, f"{name}: unsafe mount {target}")
    return paths


def check_storage(paths, media_uuid, backup_uuid):
    require(media_uuid and backup_uuid and media_uuid != backup_uuid, "Supply distinct disk UUIDs")
    require(len(set(paths.values())) == len(paths), "Storage directories must be distinct")
    for target, path in paths.items():
        require(path.is_dir() and path.resolve() == path and path != Path("/")
                and not any(parent in paths.values() for parent in path.parents),
                f"Missing, nested or indirect directory: {path}")
        info = path.stat()
        owner = 0 if target == "/run/secrets" else 10001
        require(info.st_uid == owner and info.st_gid == 10001 and info.st_mode & 0o777 == 0o750,
                f"{target}: expected owner {owner}:10001 and mode 0750")
    root = Path("/").stat().st_dev
    for target in ("/data/state", "/run/secrets"):
        require(paths[target].stat().st_dev == root, f"{target}: expected system disk")
    for target, uuid in (("/data/media", media_uuid), ("/data/backups", backup_uuid)):
        path = paths[target]
        actual = subprocess.check_output(
            ["findmnt", "-nro", "FSTYPE,UUID", "--target", str(path)], text=True)
        require(actual.split() == ["ext4", uuid] and path.stat().st_dev != root
                and not path.is_mount(), f"{target}: wrong disk or missing subdirectory")
        tmp = path / "tmp"
        require(not tmp.is_symlink() and (not tmp.exists() or
                (tmp.is_dir() and tmp.stat().st_dev == path.stat().st_dev)),
                f"{target}: unsafe staging directory")
    key = paths["/run/secrets"] / "taleshelf_master_keys"
    require(not key.is_symlink() and key.is_file() and key.stat().st_uid == 10001
            and key.stat().st_mode & 0o777 == 0o600 and key.stat().st_size > 0,
            "Expected original keyring owned by 10001, mode 0600")


if __name__ == "__main__":
    require(len(sys.argv) == 4, "用法  check-nas.py REVISION MEDIA_UUID BACKUP_UUID")
    check_storage(check_config(json.load(sys.stdin)["services"], sys.argv[1]), *sys.argv[2:])
    print("Compose and storage checks passed. Verify image IDs, credentials and HTTPS separately.")
