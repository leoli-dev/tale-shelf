"""为浏览器检查提供迁移后的合成标识。持久化迁移由 Rust 测试验证，本脚本不更改迁移记录、旧默认值和历史内容。"""
import json
import sqlite3
from pathlib import Path

path = Path('/evidence/repair-fixture.json')
fixture = json.loads(path.read_text())
with sqlite3.connect('/data/state/app.sqlite') as db:
    db.execute('PRAGMA foreign_keys=ON')
    private = fixture['private']
    changed = db.execute('UPDATE tts_presets SET migration_book_id=? WHERE id=? AND enabled=0', (private['book']['id'], private['preset']['id'])).rowcount
    assert changed == 1
    legacy = fixture['legacy']
    old_id = legacy['preset']['id']
    new_id = 'legacy-model-' + legacy['model']['id']
    assert db.execute('UPDATE tts_presets SET id=? WHERE id=? AND migration_book_id IS NULL', (new_id, old_id)).rowcount == 1
    legacy['preset']['id'] = new_id
    assert not db.execute('PRAGMA foreign_key_check').fetchall()
    fixture['seed'] = {'scope': 'synthetic post-0013 migration-shaped identities; no checksum/history/legacy-default rewrite', 'private_book': private['book']['id'], 'legacy_preset': new_id}
path.write_text(json.dumps(fixture, ensure_ascii=False, indent=2))
