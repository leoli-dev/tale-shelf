# Executed after smoke.py and minimax-smoke.py, using synthetic accounts only.
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'xai', 'seconds_per_char': 0.001})
source = ok('POST', '/admin/tts/providers', {'kind': 'xai', 'label': '合成 xAI',
    'base_url': 'http://mock-tts:8102', 'secret': 'mock-key'}, 201)
sid = source['id']
assert source['health_status'] == 'ok' and source['kind_display_name'] == 'xAI Grok'
assert (source['max_concurrency'], source['chunk_chars'], source['request_timeout_s']) == (4, 3000, 300)
refresh = ok('POST', f'/admin/tts/providers/{sid}/refresh')
assert refresh['models_total'] == 1 and refresh['voices_total'] == 5
model = ok('GET', f'/admin/tts/providers/{sid}/models')['items'][0]
assert model['model_key'] == 'grok-tts' and model['default_voice_key'] == 'eve'
assert model['default_options'] == {'language': 'zh', 'speed': 1.0, 'text_normalization': False}
assert model['capabilities']['max_input_chars'] == 15000
preset = generation_preset(model, 'eve', {'language': 'zh'})
preview_id = ok('POST', '/tts/demos', {'preset_id': preset['id']}, 202)['id']
wait_for(lambda: ok('GET', f'/tts/demos/{preview_id}'), lambda d: d['status'] == 'ready')
voices = ok('GET', f"/admin/tts/models/{model['id']}/voices?language=zh")['items']
assert len(voices) == 5 and next(v for v in voices if v['voice_key'] == 'eve')['language'] == 'en'
assert len(ok('GET', f'/admin/tts/providers/{sid}/voices?language=zh')['items']) == 5
# Preserve an administrator's cleared default across a refresh.
ok('PATCH', f"/admin/tts/models/{model['id']}", {'default_voice_key': None})
ok('POST', f'/admin/tts/providers/{sid}/refresh')
assert ok('GET', f'/admin/tts/providers/{sid}/models')['items'][0]['default_voice_key'] is None
ok('PATCH', f"/admin/tts/models/{model['id']}", {'default_voice_key': 'eve'})
chapter = ok('GET', f"/books/{book['id']}")['chapters'][0]
section = ok('POST', f"/chapters/{chapter['id']}/sections", {'title': 'xAI 合成测试节', 'text': '合成测试。'},
    201, {'If-Match': f'"{chapter["version"]}"'})
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'xai', 'seconds_per_char': 0.001,
    'fail_next': [{'kind': 'http_429', 'times': 1}]})
job = ok('POST', f"/sections/{section['id']}/generate", {'preset_id': preset['id']}, 201)
jid = job['id']
wait_for(lambda: job_read(jid), lambda j: j['status'] == 'retry_wait')
complete(section['id'], jid)
requests = mock('GET', '/__mock/requests?target=xai')['items']
chunks = [r for r in requests if r['path'] == '/v1/tts']
assert len(chunks) == 2 and all(r['char_count'] == 5 for r in chunks)
assert all(not r['model_present'] and not r['timestamps_present'] for r in chunks)
assert all('text' not in r for r in requests) and 'mock-key' not in json.dumps(requests)
def xai_direct(body):
    conn = http.client.HTTPConnection('mock-tts', 8102, timeout=10)
    conn.request('POST', '/v1/tts', json.dumps(body), {'Content-Type': 'application/json', 'Authorization': 'Bearer mock-key'})
    response = conn.getresponse()
    response.read()
    conn.close()
    return response.status
shape = {'text': '合成', 'voice_id': 'eve', 'language': 'zh', 'speed': 1.0,
    'text_normalization': False, 'output_format': {'codec': 'mp3', 'sample_rate': 24000, 'bit_rate': 128000}}
assert xai_direct({k: v for k, v in shape.items() if k != 'language'}) == 422
assert xai_direct({**shape, 'speed': 1.6}) == 422
assert xai_direct({**shape, 'text': '字' * 15001}) == 400
print('TTS-06 isolated smoke: xAI catalog/default, display-only language, raw MP3 publication and same-job HTTP 429 recovery passed; preceding TTS-05 MiniMax carry-forward passed')
