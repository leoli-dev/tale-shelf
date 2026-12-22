"""按账号隔离的合成迁移样例，只能用于一次性测试数据库。"""
import json
import sqlite3
from pathlib import Path

fixture = json.loads(Path('/evidence/fixture.json').read_text())
db = sqlite3.connect('/data/state/app.sqlite')
book = fixture['privateBook']['id']
model = fixture['model']
db.execute("""INSERT INTO tts_presets(id,provider_id,model_key,voice_key,options_json,name,note,enabled,migration_book_id,created_at_ms,updated_at_ms)
 VALUES('ux08-private',?,?,?,'{"speed":0.75}','迁移私有慢读','',0,?,1,1)""", (model['provider_id'], model['model_key'], 'Calm_Woman', book))
db.execute("""INSERT INTO book_tts_defaults(book_id,preset_id,model_id,voice_key,options_json,updated_at_ms)
 VALUES(?,'ux08-private',?,'Calm_Woman','{"speed":0.75}',1)""", (book, model['id']))

db.execute("UPDATE tts_presets SET options_json='{}' WHERE id=?",(fixture["standard"]["id"],))

# A synthetic 2,000-section scope tests authoritative cap crossing without creating jobs.
owner=db.execute("SELECT owner_id FROM books WHERE id=?",(book,)).fetchone()[0]
db.execute("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('11111111-1111-4111-8111-111111111111',?,'上限合成书',1,1)",(owner,))
db.execute("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES('22222222-2222-4222-8222-222222222222','11111111-1111-4111-8111-111111111111','合成章',0,1,1)")
for i in range(2000):
    sid=f'33333333-3333-4333-8333-{i:012d}'
    rid=f'44444444-4444-4444-8444-{i:012d}'
    db.execute("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,'22222222-2222-4222-8222-222222222222','合成节',?,?,1,1)",(sid,i,rid))
    db.execute("INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms) VALUES(?,?,1,'合成',2,?,'paste',?,1)",(rid,sid,'0'*64,owner))
fixture['capBook']={'id':'11111111-1111-4111-8111-111111111111','chapter':'22222222-2222-4222-8222-222222222222','section':'33333333-3333-4333-8333-000000000000'}
Path('/evidence/fixture.json').write_text(json.dumps(fixture,indent=2))

db.commit()
db.close()
print('Seeded only disposable synthetic migrated default')
