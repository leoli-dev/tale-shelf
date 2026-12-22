"""在隔离的模拟环境中只读检查租约和文件，保持数据库不变。"""
import hashlib
import json
import os
import sqlite3
import sys
import time

db = sqlite3.connect('file:/data/state/app.sqlite?mode=ro', uri=True)
db.row_factory = sqlite3.Row
out = '/evidence'
mode = sys.argv[1]
if mode == 'monitor':
    with open(out + '/runtime-samples.jsonl', 'a', buffering=1) as f:
        while True:
            rows = [dict(r) for r in db.execute("SELECT id,provider_id,lease_owner,chunks_done FROM tts_jobs WHERE status='running'")]
            f.write(json.dumps({'time': time.time(), 'running': rows}) + '\n')
            time.sleep(.1)
elif mode == 'snapshot':
    state = json.load(open(out + '/runtime-state.json'))
    rows = []
    for r in db.execute("SELECT ordinal,file_path,duration_ms FROM tts_job_chunks WHERE job_id=? AND status='done' ORDER BY ordinal", (state['recovery'],)):
        item = dict(r)
        item['sha256'] = hashlib.sha256(open('/data/media/' + r['file_path'], 'rb').read()).hexdigest() if r['file_path'] else None
        rows.append(item)
    assert len(rows) >= 2
    json.dump(rows, open(out + '/recovery-before.json', 'w'), indent=2)
    cancel = dict(db.execute('SELECT id,status,control,chunks_done,lease_owner,lease_expires_at_ms FROM tts_jobs WHERE id=?', (state['cancelRecovery']['id'],)).fetchone())
    assert cancel['status'] == 'running' and cancel['control'] == 'cancel' and cancel['chunks_done'] >= 1
    json.dump(cancel, open(out + '/fix-cancel-recovery-before.json', 'w'), indent=2)
elif mode == 'maintenance':
    proof = json.load(open(out + '/maintenance.json'))
    log = open(out + '/worker.log').read()
    rows = []
    for case in proof['cases']:
        job = dict(db.execute('SELECT * FROM tts_jobs WHERE id=?', (case['old_job_id'],)).fetchone())
        assert job['status'] == 'paused' and job['chunks_done'] == 1 and job['attempts'] == 0
        chunks = [dict(r) for r in db.execute('SELECT * FROM tts_job_chunks WHERE job_id=? ORDER BY ordinal', (job['id'],))]
        assert len(chunks) == 2 and chunks[0]['status'] == 'done' and chunks[1]['status'] == 'pending'
        data = open('/data/media/' + chunks[0]['file_path'], 'rb').read()
        assert data and chunks[0]['duration_ms'] > 0 and all(c['attempts'] == 0 for c in chunks)
        calls = {str(i): sum(line.rstrip().endswith('TTS synthesize: job=' + job['id'] + ' chunk=' + str(i)) for line in log.splitlines()) for i in (0, 1)}
        # Offline's existing periodic health probe may legitimately allow another fresh claim.
        assert calls['0'] == 1 and calls['1'] >= 2, calls
        other = dict(db.execute('SELECT status,result_rendition_id FROM tts_jobs WHERE id=?', (case['unrelated_job_id'],)).fetchone())
        assert other['status'] == 'completed' and other['result_rendition_id']
        rows.append({'marker': case['marker'], 'job_id': job['id'], 'chunks': chunks, 'committed_sha256': hashlib.sha256(data).hexdigest(), 'synthesis_calls': calls, 'unrelated': other})
    json.dump({'source_sha': proof['source_sha'], 'cases': rows}, open(out + '/maintenance-proof.json', 'w'), indent=2)
elif mode == 'fixes':
    proof = json.load(open(out + '/fix-http.json'))
    retained = proof['retained']
    row = dict(db.execute('SELECT * FROM audio_renditions WHERE id=?', (retained['result_rendition_id'],)).fetchone())
    assert row['provider_id'] is None
    for key in ('provider_label', 'model_display_name', 'voice_display_name', 'duration_ms'):
        assert row[key] == retained[key], (key, row[key], retained[key])
    assert row['provider_kind'] == 'fake'
    assert row['model_key'] == 'fake-fast' and row['voice_key'] == 'fake-low'
    data = open('/data/media/' + row['file_path'], 'rb').read()
    assert len(data) == row['byte_size'] and row['duration_ms'] > 0
    assert not db.execute('SELECT 1 FROM file_deletions WHERE rel_path=?', (row['file_path'],)).fetchone()
    json.dump({'source_sha': proof['source_sha'], 'rendition': row, 'sha256': hashlib.sha256(data).hexdigest(), 'file_preserved': True}, open(out + '/fix-retention.json', 'w'), indent=2)
elif mode == 'verify':
    rows = [dict(r) for r in db.execute("SELECT j.id,j.chunks_total,j.chunks_done,j.status,j.result_rendition_id,count(a.id) AS renditions FROM tts_jobs j LEFT JOIN audio_renditions a ON a.id=j.result_rendition_id GROUP BY j.id")]
    assert all(r['renditions'] == 1 for r in rows if r['status'] == 'completed')
    assert all(r['chunks_done'] == r['chunks_total'] for r in rows if r['status'] == 'completed')
    assert db.execute('SELECT count(*) FROM audio_renditions').fetchone()[0] == sum(r['status'] == 'completed' for r in rows)
    json.dump(rows, open(out + '/runtime-publications.json', 'w'), indent=2)
    state = json.load(open(out + '/runtime-state.json'))
    before = json.load(open(out + '/recovery-before.json'))
    log = open(out + '/worker.log').read()
    calls = {}
    for chunk in before:
        needle = 'TTS synthesize: job=' + state['recovery'] + ' chunk=' + str(chunk['ordinal'])
        calls[str(chunk['ordinal'])] = sum(line.rstrip().endswith(needle) for line in log.splitlines())
        assert calls[str(chunk['ordinal'])] == 1, calls
    json.dump({'retained_chunk_calls': calls, 'before': before, 'one_rendition_per_completed_job': True}, open(out + '/recovery-proof.json', 'w'), indent=2)
