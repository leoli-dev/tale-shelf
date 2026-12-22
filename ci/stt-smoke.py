# Appended to the isolated smoke process; synthetic content and mock keys only.
ok('POST', '/auth/logout', expected=204)
ok('GET', '/auth/session')
ok('POST', '/auth/login', {'username': 'admin', 'password': 'synthetic-admin-password'})
mock('POST', '/__mock/reset')
settings = {'enabled': True, 'endpoint_url': 'http://mock-tts:8103/v1/audio/transcriptions',
            'model': 'nested', 'api_key_action': 'replace', 'api_key': 'mock-key',
            'segment_max_seconds': 30, 'timeout_seconds': 15}
def stt_save(values):
    version = ok('GET', '/admin/stt')['version']
    return ok('PUT', '/admin/stt', values, headers={'If-Match': f'"{version}"'})
def stt_test(draft=None):
    version = ok('GET', '/admin/stt')['version']
    return ok('POST', '/admin/stt/test', {} if draft is None else {'draft': draft},
              headers={'If-Match': f'"{version}"'})
for timeout_model in ['timeout-408', 'timeout-504']:
    stt_save({**settings, 'enabled': False, 'model': timeout_model})
    assert stt_test()['status'] == 'error'
    timed_out = ok('GET', '/admin/stt')
    assert timed_out['last_test_result'] == 'timeout'
    assert stt_test(settings)['ok']
    assert ok('GET', '/admin/stt') == timed_out

# Wait for the older saved test to enter the mock before starting the next
# probes. The draft must not claim a serial or replace the saved outcome.
from concurrent.futures import ThreadPoolExecutor
version = stt_save({**settings, 'enabled': False})['version']
before = len(mock('GET', '/__mock/requests?target=stt')['items'])
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 2500,
                               'fail_next': [{'kind': 'bad_audio', 'times': 1}]})
with ThreadPoolExecutor(max_workers=1) as pool:
    slow = pool.submit(call, 'POST', '/admin/stt/test', {}, {'If-Match': f'"{version}"'})
    wait_for(lambda: mock('GET', '/__mock/requests?target=stt')['items'], lambda rows: len(rows) > before, 5)
    mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 0})
    assert stt_test()['ok']
    saved_result = ok('GET', '/admin/stt')
    assert saved_result['last_test_result'] == 'ok'
    assert not stt_test({**settings, 'model': 'timeout-504'})['ok']
    assert slow.result()[0] == 412
    assert ok('GET', '/admin/stt') == saved_result
print('ALIGN-02 mock STT 408/504, concurrent saved tests and draft isolation passed')
view = stt_save(settings)
assert view['has_api_key'] and 'api_key' not in view and 'secret_envelope' not in view
assert stt_test()['status'] == 'ok'
assert stt_test({**settings, 'api_key': 'synthetic-wrong-key'})['status'] == 'auth_failed'
assert ok('GET', '/admin/stt')['health_status'] == 'ok', 'draft test must not persist health'
for model_format in ['openai', 'segments']:
    assert stt_test({**settings, 'model': model_format})['ok']
assert stt_test({**settings, 'model': 'silent'})['status'] == 'error'
assert stt_test({**settings, 'model': 'invalid'})['status'] == 'error'
assert stt_test({**settings, 'model': 'unrelated'})['status'] == 'error'
assert stt_test({**settings, 'model': 'punctuation'})['status'] == 'error'
clear_key = {k: v for k, v in {**settings, 'model': 'keyless', 'api_key_action': 'clear'}.items() if k != 'api_key'}
assert stt_test(clear_key)['ok'], 'keyless service probe uses the complete matched sample'
kept = {k: v for k, v in {**settings, 'endpoint_url': 'http://mock-tts:8101/v1/audio/transcriptions', 'api_key_action': 'keep'}.items() if k != 'api_key'}
version = ok('GET', '/admin/stt')['version']
for method, path, body in [('PUT', '/admin/stt', kept), ('POST', '/admin/stt/test', {'draft': kept})]:
    status, _ = call(method, path, body, {'If-Match': f'"{version}"'})
    assert status == 422, 'changing origin cannot reuse a saved credential'
source = ok('POST', '/admin/tts/providers', {'kind': 'minimax', 'label': 'STT synthetic source',
             'base_url': 'http://mock-tts:8101', 'secret': 'mock-key'}, 201)
model = next(m for m in ok('GET', f'/admin/tts/providers/{source["id"]}/models')['items']
             if m['model_key'] == 'speech-2.8-hd')
stt_preset = generation_preset(model, '旁白_温柔', {})
stt_book = ok('POST', '/books', {'title': 'STT synthetic verification'}, 201)
stt_book = ok('POST', f'/books/{stt_book["id"]}/chapters', {'title': 'Synthetic chapter'}, 201,
              {'If-Match': f'"{stt_book["version"]}"'})
def stt_generate(text):
    ch = ok('GET', f'/books/{stt_book["id"]}')['chapters'][0]
    sec = ok('POST', f'/chapters/{ch["id"]}/sections', {'title': 'Synthetic STT section', 'text': text}, 201,
             {'If-Match': f'"{ch["version"]}"'})
    job = ok('POST', f'/sections/{sec["id"]}/generate', {'preset_id': stt_preset['id']}, 201)
    wait_for(lambda: ok('GET', f'/jobs/{job["id"]}'), lambda j: j['status'] == 'completed')
    return ok('GET', f'/sections/{sec["id"]}/audio')['items'][0]['id']
def stt_status(aid):
    return ok('GET', f'/audio/{aid}/alignment')
def stt_artifact(aid, suffix):
    conn = http.client.HTTPConnection('api', 8080, timeout=15)
    conn.request('GET', f'/api/v1/audio/{aid}/{suffix}',
                 headers={'Cookie': '; '.join(k+'='+v for k,v in cookies.items())})
    response = conn.getresponse(); data = response.read(); status = response.status; conn.close()
    assert status == 200 and data, (suffix, status)
    return data
# A single 40 s TTS chunk must be split into bounded WAVs with absolute offsets.
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.1})
# The mock STT only echoes fixed text; give it the repeated section text so
# the 40 s slicing scenarios align completely instead of tripping the
# audio-incompleteness gate (which correctly rejects ~98% unspoken output).
mock('POST', '/__mock/state', {'target': 'stt', 'text': '合成正文' * 100})
long_audio = stt_generate('合成正文' * 100)
wait_for(lambda: stt_status(long_audio), lambda a: a['status'] == 'done')
timings = json.loads(stt_artifact(long_audio, 'timings?format=audio-timings-v1'))
assert timings['granularity'] == 'word' and max(w['end'] for w in timings['words']) > 30
assert b'-->' in stt_artifact(long_audio, 'subtitles.srt')
assert stt_artifact(long_audio, 'subtitles.vtt').startswith(b'WEBVTT')
requests = mock('GET', '/__mock/requests?target=stt')['items']
assert all(r['wav_valid'] and r['wav_bytes'] <= 30 * 32000 + 200 for r in requests)
assert all(r['response_format'] == 'verbose_json' and r['word_timestamps'] == 'true' and r['granularity'] == 'word' for r in requests)
assert 'mock-key' not in json.dumps(requests)
stt_save({**settings, 'model': 'silence-first'})
partly_silent = stt_generate('合成正文' * 100)
wait_for(lambda: stt_status(partly_silent), lambda a: a['status'] == 'done')
partly_timings = json.loads(stt_artifact(partly_silent, 'timings?format=audio-timings-v1'))
assert partly_timings['granularity'] == 'word'
# 静音窗口不产生识别词，相邻窗口仍应正常对齐。
stt_save({**settings, 'model': 'empty-segment-first'})
silent_segment_audio = stt_generate('合成正文' * 100)
wait_for(lambda: stt_status(silent_segment_audio), lambda a: a['status'] == 'done')
segment_timings = json.loads(stt_artifact(silent_segment_audio, 'timings?format=audio-timings-v1'))
assert segment_timings['granularity'] == 'word'
# The first window answered with the silent shape, so it contributed no
# tokens. Only the short leading run before the second window's first kept
# token (the overlap tokens dropped by midpoint ownership) is interpolated
# from 0; every later word carries window-2 recognition timing.
words = segment_timings['words']
early = [w for w in words if w['start'] < 25]
assert len(early) < 20, len(early)
assert len(words) - len(early) > 300
stt_save(settings)
mock('POST', '/__mock/state', {'target': 'stt', 'text': ''})
# Disconnect only STT. Synthesis and playback continue; retries never exhaust.
mock('POST', '/__mock/state', {'target': 'stt', 'offline': True})
offline_audio = stt_generate('合成正文')
wait_for(lambda: ok('GET', '/admin/stt'), lambda s: s['health_status'] == 'offline')
assert stt_status(offline_audio)['status'] in ('queued', 'running')
assert stt_artifact(offline_audio, 'file')
time.sleep(3)
assert stt_status(offline_audio)['status'] in ('queued', 'running')
mock('POST', '/__mock/state', {'target': 'stt', 'offline': False})
wait_for(lambda: stt_status(offline_audio), lambda a: a['status'] == 'done')
assert ok('GET', '/admin/stt')['health_status'] == 'ok', 'automatic success heals offline health'
# Authentication failure suspends until a saved credential change or saved probe.
bad = {**settings, 'api_key': 'synthetic-wrong-key'}
stt_save(bad)
auth_audio = stt_generate('合成正文')
wait_for(lambda: ok('GET', '/admin/stt'), lambda s: s['health_status'] == 'auth_failed')
assert stt_status(auth_audio)['status'] == 'queued'
stt_save(settings)
wait_for(lambda: stt_status(auth_audio), lambda a: a['status'] == 'done')
# Empty or malformed responses consume only a bounded per-job failure budget,
# retaining playable audio and its chunk-level triple. The empty-segment
# shape is a content finding: it fails once without STT health
# charges instead of three blind retries.
import sqlite3 as _smoke_sqlite
_smoke_db = _smoke_sqlite.connect('/stt-fixture-state/app.sqlite', timeout=10)
def _smoke_row(sql):
    return _smoke_db.execute(sql).fetchone()
for model_format in ['silent', 'invalid', 'empty-segment']:
    stt_save({**settings, 'model': model_format})
    # a content finding must not touch STT health or
    # spend more than the single bounded request. Capture the observation
    # state before the job runs so the failure window can be compared.
    health_before = ok('GET', '/admin/stt')['health_status']
    observation_before = _smoke_row('SELECT last_observation_id FROM stt_settings WHERE singleton=1')[0]
    requests_before = len([r for r in mock('GET', '/__mock/requests?target=stt')['items']
                           if r['model'] == model_format and not r['sample']])
    aid = stt_generate('合成正文')
    wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'failed')
    assert stt_status(aid)['granularity'] == 'chunk'
    assert stt_artifact(aid, 'file') and stt_artifact(aid, 'subtitles.srt')
    # The empty-segments shape and the plain content error share one rule:
    # health is unchanged across the failure, exactly one request was sent,
    # the job spent a single attempt and no observation was written.
    assert ok('GET', '/admin/stt')['health_status'] == health_before, \
        f'{model_format}: content findings never charge STT health'
    assert _smoke_row('SELECT last_observation_id FROM stt_settings WHERE singleton=1')[0] == observation_before, \
        f'{model_format}: no observation may be written for a content finding'
    assert _smoke_row(f"SELECT attempts FROM rendition_alignments WHERE rendition_id='{aid}'")[0] == 1, \
        f'{model_format}: a content finding fails after one attempt'
    requests_after = [r for r in mock('GET', '/__mock/requests?target=stt')['items']
                      if r['model'] == model_format and not r['sample']]
    assert len(requests_after) - requests_before == 1, \
        f'{model_format}: exactly one bounded STT request, got {len(requests_after) - requests_before}'
    stt_save(settings)
    ok('POST', f'/audio/{aid}/alignment', expected=202)
    wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'done')
    # The successful re-run is the healing observation: health returns to ok.
    assert ok('GET', '/admin/stt')['health_status'] == 'ok', \
        f'{model_format}: a successful alignment heals health after the retry'
_smoke_db.close()
stt_save({k: v for k, v in {**settings, 'api_key_action': 'clear'}.items() if k != 'api_key'})
assert not ok('GET', '/admin/stt')['has_api_key']
stt_save(settings)
assert stt_test()['ok']
import sqlite3
from pathlib import Path
fixture_db = sqlite3.connect('/stt-fixture-state/app.sqlite', timeout=10)
def fixture_update(aid, raw, duration=None):
    if duration is None:
        fixture_db.execute('UPDATE audio_renditions SET chunk_map_json=? WHERE id=?', (json.dumps(raw), aid))
    else:
        fixture_db.execute('UPDATE audio_renditions SET chunk_map_json=?,duration_ms=? WHERE id=?', (json.dumps(raw), duration, aid))
    fixture_db.commit()
    path = fixture_db.execute('SELECT file_path FROM audio_renditions WHERE id=?', (aid,)).fetchone()[0]
    assert path.startswith('audio/') and '..' not in Path(path).parts
    for suffix in ['.timings.json', '.srt', '.vtt']:
        (Path('/stt-fixture-media') / (path + suffix)).unlink(missing_ok=True)
# Historical absent maps fall back to the measured stream, not stale DB duration.
for raw in [[], None, [
        {'start_char': 0, 'end_char': 1, 'start_ms': 0, 'end_ms': 0},
        {'start_char': 1, 'end_char': 4, 'start_ms': 0, 'end_ms': 1020}]]:
    stt_save({**settings, 'enabled': False})
    aid = stt_generate('合成正文与尾巴' if not raw else '合成正文')
    fixture_update(aid, raw, 30000 if not raw else 900)
    stt_save(settings)
    wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'done')
    current = json.loads(stt_artifact(aid, 'timings?format=audio-timings-v1'))
    measured = mock('GET', '/__mock/requests?target=stt')['items'][-1]['duration_s']
    assert current['words'] and max(w['end'] for w in current['words']) <= measured + 0.001
    import re
    for suffix in ['subtitles.srt', 'subtitles.vtt']:
        times = re.findall(rb'(\d+):(\d+):(\d+)[,.](\d{3})', stt_artifact(aid, suffix))
        assert times and max(int(h)*3600 + int(m)*60 + int(sec) + int(ms)/1000 for h,m,sec,ms in times) <= measured + 0.001
    if raw:
        assert current['chunks'][0]['start'] == current['chunks'][0]['end'] == 0
    else:
        assert current['chunks'] == []
# A malformed map is a local job failure; it must not silently use no-map mode
# or overwrite provider connectivity health.
stt_save({**settings, 'enabled': False})
aid = stt_generate('合成正文')
fixture_update(aid, [{'start_char': 1, 'end_char': 4, 'start_ms': 0, 'end_ms': 1000}])
stt_save(settings)
assert stt_test()['ok']
wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'failed')
assert stt_status(aid)['granularity'] == 'chunk'
assert ok('GET', '/admin/stt')['health_status'] == 'ok'
# Revocation during the first request prevents every subsequent old-config
# upload, without waiting for the worker heartbeat.
stt_save({**settings, 'enabled': False, 'model': 'revocation-fixture'})
revoked_audio = stt_generate('合成正文' * 100)
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 1500, 'text': '合成正文' * 100})
stt_save({**settings, 'model': 'revocation-fixture'})
wait_for(lambda: mock('GET', '/__mock/requests?target=stt')['items'],
         lambda rows: any(r['model'] == 'revocation-fixture' and not r['sample'] for r in rows))
stt_save({**settings, 'enabled': False, 'model': 'revocation-fixture'})
time.sleep(2)
requests = mock('GET', '/__mock/requests?target=stt')['items']
assert len([r for r in requests if r['model'] == 'revocation-fixture' and not r['sample']]) == 1
assert stt_status(revoked_audio)['status'] == 'queued'
assert fixture_db.execute('SELECT attempts FROM rendition_alignments WHERE rendition_id=?', (revoked_audio,)).fetchone()[0] == 0
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 0})
stt_save(settings)
wait_for(lambda: stt_status(revoked_audio), lambda a: a['status'] == 'done')
# Short jobs must not receive the long transcript: the engine's per-window
# word sanity limit (ceil(seconds)*64+128) rejects a 400-word response for a
# ~1 s window, so the injection only stays active for the long recordings.
mock('POST', '/__mock/state', {'target': 'stt', 'text': ''})
# A failed saved probe cannot lift an authentication hold. Only a successful
# saved probe or explicit config edit resumes work.
mock('POST', '/__mock/state', {'target': 'stt', 'fail_next': [{'kind': 'auth', 'times': 1}]})
held_audio = stt_generate('合成正文')
wait_for(lambda: ok('GET', '/admin/stt'), lambda s: s['health_status'] == 'auth_failed')
mock('POST', '/__mock/state', {'target': 'stt', 'offline': True})
assert stt_test()['status'] == 'offline'
assert ok('GET', '/admin/stt')['health_status'] == 'auth_failed'
mock('POST', '/__mock/state', {'target': 'stt', 'offline': False,
     'fail_next': [{'kind': 'bad_audio', 'times': 1}]})
assert stt_test()['status'] == 'error'
assert ok('GET', '/admin/stt')['health_status'] == 'auth_failed'
assert stt_status(held_audio)['status'] == 'queued'
assert stt_test()['ok']
wait_for(lambda: stt_status(held_audio), lambda a: a['status'] == 'done')
assert ok('GET', '/admin/stt')['health_status'] == 'ok'
fixture_db.close()
print('TTS-14 isolated smoke: saved/draft health, encrypted key lifecycle, formats, >30s WAV offsets, sidecars, disconnect/auth suspension, automatic health recovery, one-shot empty/malformed content failures and playback passed')

# A nonempty authoritative chunk map outside media is a local failure, not
# an interpolated word publication or a remote-health failure.
stt_save({**settings, 'enabled': False})
aid = stt_generate('合成正文')
raw = [{'start_char': 0, 'end_char': 4, 'start_ms': 0, 'end_ms': 30000}]
fixture_db = sqlite3.connect('/stt-fixture-state/app.sqlite', timeout=10)
fixture_update(aid, raw, 30000)
stt_save(settings)
assert stt_test()['ok']
wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'failed')
assert ok('GET', '/admin/stt')['health_status'] == 'ok'
fallback = json.loads(stt_artifact(aid, 'timings?format=audio-timings-v1'))
assert fallback['granularity'] == 'chunk' and fallback['chunks'][0]['end'] == 30
# A delayed worker rejection engages a hold even after a newer failed probe.
stt_save({**settings, 'enabled': False})
aid = stt_generate('合成正文')
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 2500, 'fail_next': [{'kind': 'auth', 'times': 1}]})
stt_save(settings)
wait_for(lambda: mock('GET', '/__mock/requests?target=stt')['items'], lambda rows: bool(rows))
mock('POST', '/__mock/state', {'target': 'stt', 'offline': True, 'latency_ms': 0})
probe = stt_test()
assert probe['status'] == 'offline'
wait_for(lambda: ok('GET', '/admin/stt'), lambda s: s['health_status'] == 'auth_failed')
mock('POST', '/__mock/state', {'target': 'stt', 'offline': False})
time.sleep(3)
assert stt_status(aid)['status'] == 'queued'
assert len([r for r in mock('GET', '/__mock/requests?target=stt')['items'] if not r['sample']]) == 1
assert stt_test()['ok']
wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'done')
fixture_db.close()
print('TTS-14 revision: measured JSON/SRT/VTT bounds, local out-of-media map failure and delayed 401 versus failed probe passed')
# A successful probe during window one cannot authorize a rejection from the
# later second request. Wall-clock starts are separated by the delayed first WAV.
stt_save({**settings, 'enabled': False})
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.1})
aid = stt_generate('合成正文' * 100)
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 3000, 'text': '合成正文' * 100})
stt_save(settings)
wait_for(lambda: mock('GET', '/__mock/requests?target=stt')['items'], lambda rows: bool(rows))
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 0})
assert stt_test()['ok']
assert len([r for r in mock('GET', '/__mock/requests?target=stt')['items'] if not r['sample']]) == 1
mock('POST', '/__mock/state', {'target': 'stt', 'fail_next': [{'kind': 'auth', 'times': 1}]})
wait_for(lambda: ok('GET', '/admin/stt'), lambda s: s['health_status'] == 'auth_failed')
time.sleep(3)
assert stt_status(aid)['status'] == 'queued'
assert len([r for r in mock('GET', '/__mock/requests?target=stt')['items'] if not r['sample']]) == 2
assert stt_test()['ok']
wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'done')
# Opposite order: a probe dispatched after the rejected request began supersedes
# its delayed 401, while the error still belongs to that one earlier request.
stt_save({**settings, 'enabled': False})
aid = stt_generate('合成正文')
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 2500, 'fail_next': [{'kind': 'auth', 'times': 1}]})
stt_save(settings)
wait_for(lambda: mock('GET', '/__mock/requests?target=stt')['items'], lambda rows: bool(rows))
mock('POST', '/__mock/state', {'target': 'stt', 'latency_ms': 0})
assert stt_test()['ok']
wait_for(lambda: stt_status(aid), lambda a: a['status'] == 'done')
assert ok('GET', '/admin/stt')['health_status'] == 'ok'
print('TTS-14 request observations: later-window 401 holds until saved recovery; newer saved success supersedes only earlier rejected requests')

# a successful reference-voice transcription writes exactly
# one success observation, so a cached `offline` health bit heals on success
# without admin intervention — while the voice row itself stays untouched.
mock('POST', '/__mock/state', {'target': 'stt', 'text': '合成正文', 'latency_ms': 0})
status, stt_ref = t16_upload(12, 'STT 转写参考')
assert status == 201, (status, stt_ref)
heal_db = sqlite3.connect('/stt-fixture-state/app.sqlite', timeout=10)
heal_db.execute("UPDATE stt_settings SET health_status='offline',connectivity_status='offline' WHERE singleton=1")
heal_db.commit()
assert ok('GET', '/reference-voices/transcribe-availability')['available'] is True, \
    'offline health must not short-circuit the availability gate'
observation_before = heal_db.execute('SELECT last_observation_id FROM stt_settings WHERE singleton=1').fetchone()[0]
draft = ok('POST', f"/reference-voices/{stt_ref['id']}/transcribe", {})
assert draft['transcript'] and draft['latency_ms'] >= 0, draft
assert ok('GET', '/admin/stt')['health_status'] == 'ok', 'a successful transcription heals offline health'
assert heal_db.execute('SELECT last_observation_id FROM stt_settings WHERE singleton=1').fetchone()[0] != observation_before, \
    'a successful transcription writes one success observation'
assert heal_db.execute('SELECT connectivity_status FROM stt_settings WHERE singleton=1').fetchone()[0] == 'ok'
voice = ok('GET', f"/reference-voices/{stt_ref['id']}")
assert voice['has_transcript'] is False and voice['transcript'] == '', 'transcription stays a draft'
heal_db.close()
print('TTS-15 polish: content findings keep health and one bounded request, empty-segments and content errors observed separately, and successful reference transcription heals offline health passed')
