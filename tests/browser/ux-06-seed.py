"""创建模拟的旧目录，验证 API 启动时是否修复内置提示。"""
import json
import sqlite3
import uuid
from pathlib import Path

identity = json.loads(Path('/evidence/setup.json').read_text())
pid = identity['provider']['id']
with sqlite3.connect('/data/state/app.sqlite') as db:
    db.execute("UPDATE tts_voices SET language=NULL,gender=NULL WHERE provider_id=?", (pid,))
    for key, model, display, language, gender, present, kind in [
        ('synthetic-shared', '', '同名 合成声音', 'es', 'female', 1, 'builtin'),
        ('synthetic-shared', 'speech-2.8-hd', '同名 合成声音', 'pt', 'male', 1, 'builtin'),
        ('synthetic-other', 'speech-2.8-turbo', '其他模型合成声音', 'ko', None, 1, 'builtin'),
        ('synthetic-unknown', '', '未识别 合成声音', None, None, 1, 'builtin'),
        ('synthetic-absent', '', '已下线 合成声音', None, None, 0, 'builtin'),
        ('synthetic-manual', '', '长' + 'M' * 199, None, None, 1, 'manual'),
    ]:
        db.execute('INSERT INTO tts_voices(id,provider_id,voice_key,model_key,display_name,language,gender,present,kind,description,updated_at_ms) VALUES(?,?,?,?,?,?,?,?,?,?,1)',
                   (str(uuid.uuid4()), pid, key, model, display, language, gender, present, kind, '合成描述 synthetic scope marker'))
    for key, language in [('synthetic-blank-language', ''),
                          ('synthetic-space-language', '\t \u00a0\n'),
                          ('synthetic-unknown-language', ' UNKNOWN ')]:
        # These were discovered during setup; retain their raw supplied labels.
        db.execute('UPDATE tts_voices SET language=? WHERE provider_id=? AND voice_key=?',
                   (language, pid, key))
    # Preserve source metadata on startup; substitution must happen before filters.
    db.execute("UPDATE tts_voices SET language='fr',gender='source-gender' WHERE provider_id=? AND voice_key='English_CalmWoman'", (pid,))
    db.execute("INSERT INTO tts_voices(id,provider_id,voice_key,model_key,display_name,language,gender,present,kind,description,updated_at_ms) VALUES(?,?,'Spanish_AngryMan','speech-2.8-hd','Angry Man','pt','male',1,'builtin','合成替代 synthetic replacement',1)", (str(uuid.uuid4()), pid))
    rows = db.execute('SELECT voice_key,model_key,present,language,gender FROM tts_voices WHERE provider_id=? ORDER BY voice_key,model_key', (pid,)).fetchall()
    Path('/evidence/legacy-seed.json').write_text(json.dumps(rows, ensure_ascii=False, indent=2))
