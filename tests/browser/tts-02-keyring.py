"""只为测试项目的状态卷创建临时模拟凭据。"""
import base64
import json
import os

path = '/data/state/synthetic-master-ring'
try:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
except FileExistsError:
    # Compose may restart the completed setup service when workers are restarted.
    raise SystemExit(0)
with os.fdopen(fd, 'w') as output:
    json.dump({'schema_version': 1, 'active_version': 1,
               'keys': {'1': base64.b64encode(os.urandom(32)).decode('ascii')}}, output)
    output.flush()
    os.fsync(output.fileno())
