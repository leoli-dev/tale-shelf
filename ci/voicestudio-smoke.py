# Synthetic-only integration, after the MiniMax and xAI smoke scripts.
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'voicestudio', 'seconds_per_char': 0.001})
source = ok('POST', '/admin/tts/providers', {'kind': 'voicestudio', 'label': '合成 VoiceStudio',
    'base_url': 'http://mock-tts:3901', 'secret': 'mock-key'}, 201)
sid = source['id']
assert source['health_status'] == 'ok'
assert (source['max_concurrency'], source['chunk_chars'], source['request_timeout_s']) == (1, 240, 900)
assert 'mock-key' not in json.dumps(source)
refresh = ok('POST', f'/admin/tts/providers/{sid}/refresh')
assert (refresh['models_total'], refresh['voices_total']) == (10, 4)
models = ok('GET', f'/admin/tts/providers/{sid}/models')['items']
assert models[0]['model_key'] == 'omnivoice'
assert all(m['default_voice_key'] == (None if m['studio_policy']['voice']=='reference' else 'default') for m in models)
assert all(m['studio_policy']['upstream_confirmed'] is False for m in models)
assert all(m['capabilities']['max_input_chars'] == 4000 for m in models)
voices = ok('GET', f'/admin/tts/providers/{sid}/voices')['items']
assert len(voices) == 4 and sum(v['kind'] == 'profile' for v in voices) == 3
assert all(v['model_key'] == '' for v in voices)
selected = {m['model_key']: m for m in models if m['model_key'] in ('omnivoice', 'indextts2')}
presets = {}
for engine, m in selected.items():
    presets[engine] = generation_preset(m, 'demo0001' if engine == 'indextts2' else 'default', {})
    preview_id = ok('POST', '/tts/demos', {'preset_id': presets[engine]['id']}, 202)['id']
    wait_for(lambda: ok('GET', f'/tts/demos/{preview_id}'), lambda d: d['status'] == 'ready')

def vs_generate(engine):
    chapter = ok('GET', f'/books/{book["id"]}')['chapters'][0]
    section = ok('POST', f'/chapters/{chapter["id"]}/sections',
        {'title': 'VoiceStudio 合成节', 'text': '合成测试。'}, 201,
        {'If-Match': f'"{chapter["version"]}"'})
    job = ok('POST', f'/sections/{section["id"]}/generate',
        {'preset_id': presets[engine]['id']}, 201)
    return section['id'], job['id']

# An actual slow first request makes serialization observable, not timing luck.
mock('POST', '/__mock/state', {'target': 'voicestudio', 'latency_ms': 2500})
section1, job1 = vs_generate('omnivoice')
wait_for(lambda: job_read(job1), lambda j: j['status'] == 'running')
section2, job2 = vs_generate('indextts2')
assert job_read(job2)['status'] == 'queued'
first = complete(section1, job1)
second = complete(section2, job2)
assert second['started_at_ms'] >= first['finished_at_ms']
mock('POST', '/__mock/state', {'target': 'voicestudio', 'latency_ms': 0,
    'fail_next': [{'kind': 'licence_required', 'times': 1}]})
section3, job3 = vs_generate('indextts2')
failed = wait_for(lambda: job_read(job3), lambda j: j['status'] == 'failed')
assert failed['error_code'] == 'INVALID_REQUEST'
assert failed['error_message'] == '引擎的模型许可尚未在 VoiceStudio 中确认'
assert ok('GET', f'/admin/tts/providers/{sid}')['health_status'] == 'ok'
assert ok('GET', f'/sections/{section3}/audio')['items'] == []
mock('POST', '/__mock/state', {'target': 'voicestudio', 'offline': True})
section4, job4 = vs_generate('omnivoice')
wait_for(lambda: ok('GET', f'/admin/tts/providers/{sid}'), lambda p: p['health_status'] == 'offline')
assert job_read(job4)['status'] == 'queued' and job_read(job4)['error_code'] == 'OFFLINE'
mock('POST', '/__mock/state', {'target': 'voicestudio', 'offline': False})
restored_at_ms, recovered_at = int(time.time() * 1000), time.monotonic()
recovered_job = wait_for(lambda: job_read(job4), lambda j: j['status'] == 'completed', seconds=120)
elapsed_ms = round((time.monotonic() - recovered_at) * 1000)
recovery_probes = [r for r in mock('GET', '/__mock/requests?target=voicestudio')['items']
    if r['path'] == '/v1/models' and r['at_ms'] >= restored_at_ms]
assert recovery_probes
print('TTS-07 automatic recovery timing: ' + json.dumps({
    'phase': 'restore immediately after parked OFFLINE; unchanged scheduled 60-second worker health loop',
    'restored_at_ms': restored_at_ms, 'probe_at_ms': recovery_probes[0]['at_ms'],
    'completed_at_ms': recovered_job['finished_at_ms'], 'observed_elapsed_ms': elapsed_ms,
    'observed_under_60_seconds': elapsed_ms < 60000,
    'same_job': job4, 'manual_test_or_requeue': False}))
complete(section4, job4)
assert ok('GET', f'/admin/tts/providers/{sid}')['health_status'] == 'ok'
# Mode plus replacement secret saved atomically; server never exposes it.
source = ok('GET', f'/admin/tts/providers/{sid}')
source = ok('PATCH', f'/admin/tts/providers/{sid}',
    {'settings': {'auth_header': 'pin'}, 'secret': 'mock-key'},
    headers={'If-Match': f'"{source["version"]}"'})
assert source['settings'] == {'auth_header': 'pin'} and 'mock-key' not in json.dumps(source)
assert ok('POST', f'/admin/tts/providers/{sid}/test')['health_status'] == 'ok'
assert ok('POST', f'/admin/tts/providers/{sid}/refresh')['voices_total'] == 4
section5, job5 = vs_generate('omnivoice')
complete(section5, job5)
requests = mock('GET', '/__mock/requests?target=voicestudio')['items']
assert all(r['path'] != '/health' for r in requests)
assert any(r['authorization_present'] for r in requests)
assert any(r['pin_present'] and not r['authorization_present'] for r in requests)
assert all('input' not in r and 'text' not in r for r in requests)
assert 'mock-key' not in json.dumps(requests)
# Private mock endpoints also enforce missing auth, input bound and model IDs.
def vs_direct(path, body=None, mode='bearer'):
    conn = http.client.HTTPConnection('mock-tts', 3901, timeout=10)
    headers = {'Content-Type': 'application/json'}
    if mode == 'bearer': headers['Authorization'] = 'Bearer mock-key'
    if mode == 'pin': headers['X-OmniVoice-Pin'] = 'mock-key'
    conn.request('POST' if body is not None else 'GET', path,
        json.dumps(body) if body is not None else None, headers)
    response = conn.getresponse()
    status, data = response.status, response.read()
    conn.close()
    return status, data
assert vs_direct('/health', mode='none')[0] == 401
assert vs_direct('/health')[0] == 200
assert vs_direct('/.well-known/voicestudio-speech', mode='pin')[0] == 200
shape = {'model': 'omnivoice', 'voice': 'default', 'input': '合成', 'response_format': 'mp3', 'speed': 1.0, 'language': 'zh'}
assert vs_direct('/v1/audio/speech', {**shape, 'input': '字' * 4097})[0] == 400
assert b'model_not_found' in vs_direct('/v1/audio/speech', {**shape, 'model': 'unknown'})[1]
print('TTS-07 isolated smoke: ten engines/four voices, serial two-engine MP3 publication, model license failure with source online, measured offline automatic recovery, PIN and Bearer; MiniMax/xAI carry-forward passed')
