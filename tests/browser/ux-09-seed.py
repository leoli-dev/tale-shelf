import json,sqlite3,time
from pathlib import Path
f=json.loads(Path('/evidence/fixture.json').read_text())
c=sqlite3.connect('/data/state/app.sqlite')
now=int(time.time()*1000)
for i,j in enumerate(f['jobs']):
    status='completed' if i<45 else 'failed' if i<47 else 'queued'
    if i==49:status='paused'
    days=29 if i==43 else 31 if i==44 else 0
    c.execute('UPDATE tts_jobs SET status=?,finished_at_ms=?,preset_name=?,created_at_ms=? WHERE id=?',(status,now-days*86400000-1000 if i<47 else None,'温柔女声·标准' if i<48 else '儒雅男声',now-10000,j['id']))
# A running row remains synthetic: no worker claims it during UI assertions.
c.execute("UPDATE tts_jobs SET status='running',chunks_total=9,chunks_done=4 WHERE id=?",(f['jobs'][47]['id'],))
c.commit()
Path('/evidence/seed.json').write_text(json.dumps({'now':now,'29_day':f['jobs'][43]['id'],'31_day':f['jobs'][44]['id']},indent=2))
