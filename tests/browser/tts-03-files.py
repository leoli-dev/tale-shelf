"""仅检查当前临时项目的测试媒体清理情况。"""
import json
import os
import sqlite3
import time

proof = json.load(open('/evidence/deletion-proof.json'))
db = sqlite3.connect('file:/data/state/app.sqlite?mode=ro', uri=True)
for attempt in range(30):
    paths = [row[0] for row in db.execute('SELECT rel_path FROM file_deletions')]
    if not paths:
        break
    time.sleep(1)
assert not paths, paths
deleted = []
for item in proof['renditions']:
    row = db.execute('SELECT file_path FROM audio_renditions WHERE id=?', (item,)).fetchone()
    assert row is None
    deleted.append(item)
assert db.execute('SELECT count(*) FROM sections WHERE id=?', (proof['section'],)).fetchone()[0] == 0
remaining = [os.path.join(root, f) for root, _, files in os.walk('/data/media') for f in files if any(i in f for i in proof['renditions'])]
assert not remaining, remaining
json.dump({'deleted_renditions': deleted, 'file_deletions_remaining': paths, 'matching_media_remaining': remaining}, open('/evidence/file-cleanup.json', 'w'), indent=2)
