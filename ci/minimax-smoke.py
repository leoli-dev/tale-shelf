# Executed after smoke.py in the same disposable Python process.
import time

def mock(method, path, body=None):
    conn = http.client.HTTPConnection('mock-tts', 8199, timeout=10)
    conn.request(method, path, json.dumps(body) if body is not None else None,
                 {'Content-Type': 'application/json'})
    response = conn.getresponse()
    data = response.read()
    assert response.status in (200, 204), (path, response.status)
    conn.close()
    return json.loads(data) if data else None

def ok(method, path, body=None, expected=200, headers=None):
    status, result = call(method, path, body, headers)
    assert status == expected, (method, path, status, result)
    return result

def wait_for(read, predicate, seconds=100):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = read()
        if predicate(value):
            return value
        time.sleep(0.25)
    raise AssertionError(('timed out', value))

ok('POST', '/auth/logout', expected=204)
ok('GET', '/auth/session')
ok('POST', '/auth/login', {'username': 'admin', 'password': 'synthetic-admin-password'})
mock('POST', '/__mock/reset')
def direct(path, body, key='mock-key'):
    conn = http.client.HTTPConnection('mock-tts', 8101, timeout=10)
    conn.request('POST', path, json.dumps(body), {'Content-Type': 'application/json',
                 'Authorization': 'Bearer ' + key})
    response = conn.getresponse()
    data = json.loads(response.read())
    status = response.status
    conn.close()
    return status, data

assert direct('/v1/get_voice', {'voice_type': 'all'}, 'synthetic-wrong-key')[1]['base_resp']['status_code'] == 1004
request = {'text': '合成', 'stream': False, 'output_format': 'hex',
           'model': 'speech-2.8-hd', 'voice_setting': {'voice_id': 'Calm_Woman'}}
assert direct('/v1/t2a_v2', {**request, 'text': '合' * 10001})[1]['base_resp']['status_code'] == 2013
for kind, status, code in [('http_429', 429, None), ('http_500', 500, None),
                          ('auth', 200, 1004), ('biz_1002', 200, 1002), ('bad_audio', 200, 0)]:
    mock('POST', '/__mock/state', {'target': 'minimax', 'fail_next': [{'kind': kind, 'times': 1}]})
    actual_status, data = direct('/v1/t2a_v2', request)
    assert actual_status == status
    if code is not None:
        assert data['base_resp']['status_code'] == code
    if kind == 'bad_audio':
        assert data['data']['audio'] == 'not-hex'
mock('POST', '/__mock/state', {'target': 'minimax', 'latency_ms': 50})
started = time.monotonic()
assert direct('/v1/get_voice', {'voice_type': 'system'})[0] == 200
assert time.monotonic() - started >= 0.045
mock('POST', '/__mock/state', {'target': 'minimax', 'offline': True})
try:
    direct('/v1/get_voice', {'voice_type': 'system'})
    raise AssertionError('offline returned an HTTP response')
except (http.client.RemoteDisconnected, ConnectionResetError):
    pass
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.001})
source = ok('POST', '/admin/tts/providers', {'kind': 'minimax', 'label': '合成 MiniMax',
    'base_url': 'http://mock-tts:8101', 'secret': 'mock-key'}, 201)
sid = source['id']
assert source['health_status'] == 'ok' and source['kind_display_name'] == 'MiniMax'
assert (source['max_concurrency'], source['chunk_chars'], source['request_timeout_s']) == (4, 3000, 300)
refresh = ok('POST', f'/admin/tts/providers/{sid}/refresh')
assert refresh['models_total'] == 6 and refresh['voices_total'] == 4
models = ok('GET', f'/admin/tts/providers/{sid}/models')['items']
model = next(m for m in models if m['model_key'] == 'speech-2.8-hd')
assert model['default_voice_key'] == '旁白_温柔'
def generation_preset(model, voice, options):
    return ok('POST', '/admin/tts/presets', {'provider_id': model['provider_id'],
        'model_key': model['model_key'], 'voice_key': voice, 'options': options,
        'name': '合成预设 ' + str(uuid.uuid4())[:8], 'enabled': True}, 201)

preset = generation_preset(model, '旁白_温柔', {})
preview = ok('POST', '/tts/demos', {'preset_id': preset['id']}, 202)
preview_id = preview['id']
wait_for(lambda: ok('GET', f'/tts/demos/{preview_id}'), lambda d: d['status'] == 'ready')
# Section chunk assertions start after the independently verified automatic demo.
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.001})
book = ok('POST', '/books', {'title': '合成测试书'}, 201)
book = ok('POST', f"/books/{book['id']}/chapters", {'title': '测试章'}, 201, {'If-Match': f'"{book["version"]}"'})
chapter = book['chapters'][0]

def generate(text):
    chapter = ok('GET', f"/books/{book['id']}")['chapters'][0]
    section = ok('POST', f"/chapters/{chapter['id']}/sections", {'title': '测试节', 'text': text}, 201, {'If-Match': f'"{chapter["version"]}"'})
    job = ok('POST', f"/sections/{section['id']}/generate", {'preset_id': preset['id']}, 201)
    return section['id'], job['id']

def job_read(jid):
    return ok('GET', f'/jobs/{jid}')

def complete(section, jid):
    job = wait_for(lambda: job_read(jid), lambda j: j['status'] == 'completed')
    audio = ok('GET', f'/sections/{section}/audio')
    assert len(audio['items']) == 1 and audio['items'][0]['duration_ms'] > 0
    conn = http.client.HTTPConnection('api', 8080, timeout=15)
    conn.request('GET', audio['items'][0]['file_url'], headers={'Cookie': '; '.join(k+'='+v for k,v in cookies.items())})
    response = conn.getresponse()
    assert response.status == 200 and len(response.read()) > 100
    conn.close()
    return job

section, jid = generate('合成测试' * 2000)
job = complete(section, jid)
requests = mock('GET', '/__mock/requests?target=minimax')['items']
chunks = [r for r in requests if r['path'] == '/v1/t2a_v2']
assert len(chunks) == 3 and sum(r['char_count'] for r in chunks) == 8000
assert all(r['char_count'] <= 3000 and len(r['text']) <= 50 and r['authorization_present'] for r in chunks)
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.001,
    'fail_next': [{'kind': 'biz_1002', 'times': 2}]})
section, jid = generate('重试合成测试。')
complete(section, jid)
requests = mock('GET', '/__mock/requests?target=minimax')['items']
assert len([r for r in requests if r['path'] == '/v1/t2a_v2']) == 3
mock('POST', '/__mock/state', {'target': 'minimax', 'fail_next': [{'kind': 'auth', 'times': 1}]})
section, jid = generate('鉴权恢复合成测试。')
wait_for(lambda: ok('GET', f'/admin/tts/providers/{sid}'), lambda p: p['health_status'] == 'auth_failed')
assert job_read(jid)['status'] == 'queued'
mock('POST', '/__mock/state', {'target': 'minimax', 'fail_next': []})
source = ok('GET', f'/admin/tts/providers/{sid}')
ok('PATCH', f'/admin/tts/providers/{sid}', {'secret': 'mock-key'},
   headers={'If-Match': f'"{source["version"]}"'})
assert ok('POST', f'/admin/tts/providers/{sid}/test')['health_status'] == 'ok'
complete(section, jid)
for _ in range(105):
    assert direct('/v1/get_voice', {'voice_type': 'system'})[0] == 200
requests = mock('GET', '/__mock/requests?target=minimax')['items']
assert len(requests) == 100 and all(isinstance(r['authorization_present'], bool) for r in requests)
assert 'mock-key' not in json.dumps(requests) and 'synthetic-wrong-key' not in json.dumps(requests)
print('TTS-05 isolated smoke: MiniMax metadata/catalog/default; 8000 chars/3 chunks/merged MP3; two business retries; auth suspension and recovery passed')
