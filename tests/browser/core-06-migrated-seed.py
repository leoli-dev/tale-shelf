"""模拟迁移后恢复的默认设置，并提供可播放的测试音频。"""
import json, sqlite3
from pathlib import Path
f=json.loads(Path('/evidence/fixture.json').read_text())
db=sqlite3.connect('/data/state/app.sqlite')
m=f['model']
db.execute("""INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,note,enabled,migration_book_id,created_at_ms,updated_at_ms)
 VALUES('core06-private',?,?,?,'{"speed":0.75}','备份迁移私有慢读','',0,?,1,1)""",(m['provider_id'],m['model_key'],m['default_voice_key'],f['book']))
db.execute("""INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms)
 VALUES(?,'core06-private',?,?,'{"speed":0.75}',1)""",(f['book'],m['id'],m['default_voice_key']))
db.commit()
expected={'preset':db.execute("SELECT * FROM tts_presets WHERE id='core06-private'").fetchone(),'default':db.execute("SELECT * FROM book_tts_defaults WHERE book_id=?",(f['book'],)).fetchone(),'model':db.execute("SELECT * FROM tts_models WHERE id=?",(m['id'],)).fetchone()}
Path('/evidence/migrated-storage.json').write_text(json.dumps(expected,indent=2))
db.close()
print('Synthetic hidden migrated default and legacy fields recorded without changing existing audio')
