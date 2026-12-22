# Synthetic-only integration, after the per-provider smoke scripts.
# Proves the lazy clone-sync acceptance matrix against mock-tts:
# exactly-one upload per fingerprint, cache hits, transcript-change rebind,
# remote-voice-loss self-healing, ts_ref_ catalog isolation and the enqueue
# eligibility gates (MiniMax <10 s, xAI unsupported).
import math
import struct

mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'minimax', 'seconds_per_char': 0.001})
mock('POST', '/__mock/state', {'target': 'voicestudio', 'seconds_per_char': 0.001})
ok('POST', '/auth/logout', expected=204)
ok('GET', '/auth/session')
ok('POST', '/auth/login', {'username': 'admin', 'password': 'synthetic-admin-password'})


def t16_wav(seconds, rate=24000):
    """Deterministic mono PCM WAV without any media dependency."""
    samples = int(rate * seconds)
    data = b''.join(
        struct.pack('<h', int(math.sin(i * 0.05) * 12000)) for i in range(samples)
    )
    return (b'RIFF' + struct.pack('<I', 36 + len(data)) + b'WAVE'
            + b'fmt ' + struct.pack('<IHHIIHH', 16, 1, 1, rate, rate * 2, 2, 16)
            + b'data' + struct.pack('<I', len(data)) + data)


def t16_upload(seconds, name, transcript='', language='zh'):
    body = bytearray()
    for field, value in [('name', name), ('language', language), ('transcript', transcript)]:
        body += (f'--synthetic\r\nContent-Disposition: form-data; name="{field}"\r\n\r\n{value}\r\n').encode()
    audio = t16_wav(seconds)
    body += (f'--synthetic\r\nContent-Disposition: form-data; name="file"; filename="ref.wav"\r\nContent-Type: audio/wav\r\n\r\n').encode()
    body += audio
    body += b'\r\n--synthetic--\r\n'
    conn = http.client.HTTPConnection('api', 8080, timeout=30)
    conn.request('POST', '/api/v1/reference-voices', bytes(body),
                 {'Origin': 'https://localhost', 'Content-Type': 'multipart/form-data; boundary=synthetic',
                  'Cookie': '; '.join(k + '=' + v for k, v in cookies.items()), 'X-CSRF-Token': csrf})
    response = conn.getresponse()
    status, data = response.status, json.loads(response.read() or b'null')
    conn.close()
    return status, data


status, ref_long = t16_upload(12, 'T16 长参考', '长参考文本')
assert status == 201 and ref_long['minimax_eligible'] is True, (status, ref_long)
status, ref_short = t16_upload(6, 'T16 短参考')
assert status == 201 and ref_short['minimax_eligible'] is False, (status, ref_short)

t16_book = ok('POST', '/books', {'title': 'TTS-16 合成测试书'}, 201)


def t16_section(text, title='T16 测试节'):
    chapter = ok('GET', f"/books/{t16_book['id']}")['chapters'][0]
    return ok('POST', f"/chapters/{chapter['id']}/sections", {'title': title, 'text': text},
              201, {'If-Match': f'"{chapter["version"]}"'})['id']


# A six-block chapter at 100-char chunks, plus short follow-up sections.
ok('POST', f"/books/{t16_book['id']}/chapters", {'title': 'T16 章'}, 201,
   {'If-Match': f'"{t16_book["version"]}"'})
t16_long_text = '合成测试内容' * 100
t16_source = ok('POST', '/admin/tts/providers', {'kind': 'minimax', 'label': 'T16 MiniMax',
    'base_url': 'http://mock-tts:8101', 'secret': 'mock-key', 'chunk_chars': 100}, 201)
t16_sid = t16_source['id']
assert t16_source['health_status'] == 'ok'
ok('POST', f'/admin/tts/providers/{t16_sid}/refresh')
t16_models = ok('GET', f'/admin/tts/providers/{t16_sid}/models')['items']
t16_model = next(m for m in t16_models if m['model_key'] == 'speech-2.8-hd')
# Discovery alone must never grant personal cloning.
def clone_ids():
    models = ok('GET', '/tts/clone-models')['items']
    required = {'model_id', 'provider_label', 'provider_kind', 'model_display_name',
                'online', 'requires_transcript', 'incompatible_reference_ids', 'model_key', 'languages',
                'option_schema', 'default_options'}
    result = {}
    for m in models:
        expected = required | {'studio_policy'} if m['provider_kind'] == 'voicestudio' else required
        assert set(m) == expected, set(m) ^ expected
        sensitive = {'base_url', 'secret', 'secret_envelope', 'token', 'api_key'}
        assert not sensitive & set(m), sensitive & set(m)
        expected_defaults = {f['key']: f['default'] for f in m['option_schema']['fields']
                             if f['default'] is not None}
        assert m['default_options'] == expected_defaults, (
            m['model_key'], m['default_options'], expected_defaults)
        assert not sensitive & set(m['default_options']), sensitive & set(m['default_options'])
        result[m['model_id']] = m
    return result


assert t16_model['id'] not in clone_ids()
ok('PATCH', f"/admin/tts/models/{t16_model['id']}", {'clone_enabled': True})
enabled_models = clone_ids()
assert t16_model['id'] in enabled_models
assert enabled_models[t16_model['id']]['default_options'] == {
    'speed': 1.0, 'vol': 1.0, 'pitch': 0, 'emotion': '', 'language_boost': 'Chinese'}
ok('PATCH', f"/admin/tts/models/{t16_model['id']}", {'clone_enabled': None})
assert t16_model['id'] not in clone_ids()
t16_preset = generation_preset(t16_model, '旁白_温柔', {})
t16_xai = ok('POST', '/admin/tts/providers', {'kind': 'xai', 'label': 'T16 xAI',
    'base_url': 'http://mock-tts:8102', 'secret': 'mock-key'}, 201)
ok('POST', f'/admin/tts/providers/{t16_xai["id"]}/refresh')
t16_xai_voice = ok('GET', f'/admin/tts/providers/{t16_xai["id"]}/voices')['items'][0]
t16_xai_preset = generation_preset(
    next(m for m in ok('GET', f'/admin/tts/providers/{t16_xai["id"]}/models')['items']
         if m['model_key'] == 'grok-tts'), t16_xai_voice['voice_key'], {})


def t16_generate(preset_id, section, reference=None):
    return ok('POST', f"/sections/{section}/generate",
              {'preset_id': preset_id, **({'reference_voice_id': reference} if reference else {})}, 201)['id']


def t16_complete(jid, seconds=120):
    return wait_for(lambda: ok('GET', f'/jobs/{jid}'), lambda j: j['status'] in ('completed', 'failed'), seconds=seconds)


def t16_requests(target, path):
    return [r for r in mock('GET', f'/__mock/requests?target={target}')['items'] if r['path'] == path]


# Enqueue gates: MiniMax refuses a <10 s source, xAI refuses any reference.
section = t16_section(t16_long_text)
status, error = call('POST', f'/sections/{section}/generate',
                     {'preset_id': t16_preset['id'], 'reference_voice_id': ref_short['id']})
assert status == 422 and error['error']['code'] == 'REFERENCE_VOICE_INELIGIBLE', (status, error)
section = t16_section(t16_long_text)
status, error = call('POST', f'/sections/{section}/generate',
                     {'preset_id': t16_xai_preset['id'], 'reference_voice_id': ref_long['id']})
assert status == 422 and error['error']['code'] == 'REFERENCE_VOICE_UNSUPPORTED', (status, error)

# Six blocks, one upload: the first chunk registers, the rest reuse.
section = t16_section(t16_long_text)
assert t16_model['id'] in clone_ids()
personal = {'model_id': t16_model['id'], 'reference_voice_id': ref_long['id']}
job = t16_complete(ok('POST', f"/sections/{section}/generate", personal, 201)['id'])
assert job['status'] == 'completed', job
assert job['voice_display_name'] == ref_long['name'] and job['preset_name'] is None
assert ok('GET', f"/sections/{section}/audio")['items'][0]['voice_display_name'] == ref_long['name']
assert len(t16_requests('minimax', '/v1/files/upload')) == 1
assert len(t16_requests('minimax', '/v1/voice_clone')) == 1
chunks = t16_requests('minimax', '/v1/t2a_v2')
assert len(chunks) == 6 and sum(c['char_count'] for c in chunks) == 600, chunks
assert all(c['voice_id'].startswith('ts_ref_') for c in chunks), chunks
clone_voice_id = chunks[0]['voice_id']
upload = t16_requests('minimax', '/v1/files/upload')[0]
assert upload['purpose'] == 'voice_clone' and upload['duration_ms'] >= 10_000

# The next section with the same reference hits the cache: zero uploads.
section = t16_section('合成测试内容' * 20)
assert t16_complete(t16_generate(t16_preset['id'], section, ref_long['id']))['status'] == 'completed'
assert len(t16_requests('minimax', '/v1/files/upload')) == 1

# A changed transcript is a new fingerprint: exactly one more registration.
ok('PATCH', f"/reference-voices/{ref_long['id']}", {'transcript': '长参考文本改'},
   headers={'If-Match': f'"{ref_long["version"]}"'})
section = t16_section('合成测试内容' * 10)
assert t16_complete(t16_generate(t16_preset['id'], section, ref_long['id']))['status'] == 'completed'
assert len(t16_requests('minimax', '/v1/files/upload')) == 2
clones = t16_requests('minimax', '/v1/voice_clone')
assert len(clones) == 2 and all(c['voice_id_clone_prefix'] and c['voice_id_valid'] for c in clones), clones
# Round-2 review (Major): the voice_clone wire form carries an integer file_id.
assert all(c['file_id_integer'] for c in clones), clones
# The new fingerprint registers a different clone identity.
new_chunks = t16_requests('minimax', '/v1/t2a_v2')
assert new_chunks[-1]['voice_id'].startswith('ts_ref_')
assert new_chunks[-1]['voice_id'] != clone_voice_id

# Remote clone loss: one injected fault, automatic re-registration, completed MP3.
mock('POST', '/__mock/state', {'target': 'minimax',
    'fail_next': [{'kind': 'voice_not_found', 'times': 1}]})
section = t16_section('合成测试内容' * 30)
assert t16_complete(t16_generate(t16_preset['id'], section, ref_long['id']))['status'] == 'completed'
assert len(t16_requests('minimax', '/v1/files/upload')) == 3

# Catalog isolation: the mock serves ts_ref_ clones back; the shared catalog
# and preset editor must never show them.
refresh = ok('POST', f'/admin/tts/providers/{t16_sid}/refresh')
voices = ok('GET', f'/admin/tts/providers/{t16_sid}/voices')['items']
assert all(not v['voice_key'].startswith('ts_ref_') for v in voices), voices
assert any(v['voice_key'] == 'my-clone-01' for v in voices), voices
assert refresh['voices_total'] == len(voices)
print('TTS-16 MiniMax: enqueue gates, one upload per fingerprint, cache hit, transcript rebind, '
      'voice-loss self-heal and ts_ref_ catalog isolation passed')

# VoiceStudio: lazy profile registration with the same matrix.
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'voicestudio', 'seconds_per_char': 0.001})
t16_vs = ok('POST', '/admin/tts/providers', {'kind': 'voicestudio', 'label': 'T16 VoiceStudio',
    'base_url': 'http://mock-tts:3901', 'secret': 'mock-key', 'chunk_chars': 100}, 201)
t16_vs_id = t16_vs['id']
assert t16_vs['health_status'] == 'ok'
ok('POST', f'/admin/tts/providers/{t16_vs_id}/refresh')
t16_vs_preset = generation_preset(
    next(m for m in ok('GET', f'/admin/tts/providers/{t16_vs_id}/models')['items']
         if m['model_key'] == 'omnivoice'), 'default', {})
# VoiceStudio model switches must discard the previous model's options.
vs_models = {m['model_key']: m for m in ok('GET', f'/admin/tts/providers/{t16_vs_id}/models')['items']}
qwen, vox = vs_models['qwen3-tts'], vs_models['voxcpm2']
for model in [qwen, vox]:
    languages = next(f['choices'] for f in model['option_schema']['fields'] if f['key'] == 'language')
    assert model['capabilities']['languages'] == [v['value'] for v in languages]
    assert 'yue' not in model['capabilities']['languages']
    ok('PATCH', f"/admin/tts/models/{model['id']}", {'default_options': {'language': 'yue'}}, 422)
target = ok('PATCH', f"/admin/tts/models/{vox['id']}", {'default_options': {'language': 'en', 'speed': 1.1}})
for invalid in [{'instructions': '轻声'}, {'speed': 1.2}]:
    ok('PATCH', f"/admin/tts/models/{qwen['id']}", {'default_options': invalid}, 422)
vs_named = generation_preset(qwen, 'demo0001', {'language': 'de'})
error = ok('POST', '/tts/demos', {'preset_id': vs_named['id']}, 422)['error']
assert error['code'] == 'VALIDATION_FAILED' and '暂无试听文本' in error['message'], error
voice_path = f"/admin/tts/presets/{vs_named['id']}"
q_headers = {'If-Match': f'"{vs_named["version"]}"'}
ok('PATCH', voice_path, {'model_key': 'voxcpm2', 'options': vs_named['options']}, 422, q_headers)
changed = ok('PATCH', voice_path, {'model_key': 'voxcpm2'}, 200, q_headers)
assert changed['voice_key'] == 'demo0001' and changed['options'] == target['default_options']
assert changed['options'] == {'language': 'en', 'speed': 1.1, 'instructions': ''}
vs_q = generation_preset(qwen, 'demo0001', {'language': 'zh'})
section = t16_section('合成测试内容')
clone = {'model_id': qwen['id'], 'reference_voice_id': ref_short['id']}
batch = {**clone, 'scope': {'kind': 'book'}, 'skip_existing': False}
for method, path, data in [
    ('POST', f'/sections/{section}/generate', clone),
    ('POST', f"/books/{t16_book['id']}/generate-batch/preview", batch),
    ('POST', f"/books/{t16_book['id']}/generate-batch", batch),
    ('PUT', f"/books/{t16_book['id']}/tts-defaults", clone),
]:
    error = ok(method, path, data, 422, {'Idempotency-Key': str(uuid.uuid4())})['error']
    assert error['code'] == 'REFERENCE_VOICE_INELIGIBLE' and '逐字稿' in error['message'], error
assert not t16_requests('voicestudio', '/profiles') and not t16_requests('voicestudio', '/v1/audio/speech')
# An ordinary named Qwen voice is usable without a local transcript.
assert t16_complete(t16_generate(vs_q['id'], section))['status'] == 'completed'
assert not t16_requests('voicestudio', '/profiles')
mock('POST', '/__mock/reset')
mock('POST', '/__mock/state', {'target': 'voicestudio', 'seconds_per_char': 0.001})
print('TTS-19a VoiceStudio model switches, Qwen clone gates and ordinary voices passed')
# A 6 s source is ineligible for MiniMax but valid for VoiceStudio (>=3 s).
section = t16_section('合成测试内容' * 50)
personal = {'model_id': vs_models['omnivoice']['id'], 'reference_voice_id': ref_short['id']}
assert t16_complete(ok('POST', f"/sections/{section}/generate", personal, 201)['id'])['status'] == 'completed'
profiles = t16_requests('voicestudio', '/profiles')
assert len(profiles) == 1, profiles
assert profiles[0]['name_clone_prefix'] and profiles[0]['byte_len'] > 1000
# wire contract: `ref_text` is always sent (this source had no
# transcript, so it leaves as an empty string) and the legacy `file` /
# `reference_text` names never appear.
assert profiles[0]['ref_text_present'] and not profiles[0]['legacy_field'], profiles[0]
assert profiles[0]['ref_text_len'] == 0, profiles[0]
# Synthesis must use the top-level `id` of the profile object the mock
# answers; a client still reading `voice_id` would fail the job here.
speech = t16_requests('voicestudio', '/v1/audio/speech')
assert len(speech) == 3 and all(s['voice'] == 'vs-mock-profile-1' for s in speech), speech
# Cache hit: another section, still one profile registration.
section = t16_section('合成测试内容' * 10)
assert t16_complete(t16_generate(t16_vs_preset['id'], section, ref_short['id']))['status'] == 'completed'
assert len(t16_requests('voicestudio', '/profiles')) == 1
# Remote profile loss: injected 404 voice_not_found, one re-registration, done.
mock('POST', '/__mock/state', {'target': 'voicestudio',
    'fail_next': [{'kind': 'voice_not_found', 'times': 1}]})
section = t16_section('合成测试内容' * 15)
assert t16_complete(t16_generate(t16_vs_preset['id'], section, ref_short['id']))['status'] == 'completed'
profiles = t16_requests('voicestudio', '/profiles')
assert len(profiles) == 2 and profiles[1]['name_clone_prefix']
# Catalog isolation: stored ts_ref_-named profiles and the static decoys stay
# out of the shared catalog (default + three static profiles only).
refresh = ok('POST', f'/admin/tts/providers/{t16_vs_id}/refresh')
voices = ok('GET', f'/admin/tts/providers/{t16_vs_id}/voices')['items']
assert refresh['voices_total'] == 4, refresh
assert all(not v['voice_key'].startswith('ts_ref_') and not v['display_name'].startswith('ts_ref_')
           for v in voices), voices
# The second opaque ID lost its reserved name. Neither a cached alias nor
# a manual row may expose that voice. Reserved names do not confer ownership.
assert all(not v['voice_key'].startswith('vs-mock-profile-') for v in voices), voices
for key in ['vs-mock-profile-2', 'VS-MOCK-PROFILE-2', 'ts_ref_new', 'profile-decoy']:
    ok('POST', f'/admin/tts/providers/{t16_vs_id}/voices',
       {'voice_key': key, 'display_name': '合成测试'}, 422)
# A profile with known compatibility must only constrain that binding.
before = len(t16_requests('voicestudio', '/v1/audio/speech'))
error = ok('POST', f'/sections/{section}/generate',
           {'preset_id': changed['id'], 'reference_voice_id': ref_short['id']}, 422)['error']
assert error['code'] == 'REFERENCE_VOICE_INELIGIBLE' and '远端档案' in error['message'], error
assert len(t16_requests('voicestudio', '/profiles')) == 2
assert len(t16_requests('voicestudio', '/v1/audio/speech')) == before
assert t16_complete(t16_generate(changed['id'], section))['status'] == 'completed'
print('TTS-16 VoiceStudio: lazy profile upload once per fingerprint, cache hit, voice-loss '
      'self-heal and ts_ref_ catalog isolation passed')


# direct wire probes against the mock's /profiles, encoding the
# verified PC contract: legacy field names answer 422, anonymous creation
# 401, and the accepted `ref_audio`/`ref_text` form answers the full profile
# object whose remote id is the top-level `id` (never a `voice_id` key).
def t16_profile_probe(fields, audio_field, auth):
    body = bytearray()
    for name, value in fields:
        body += (f'--synthetic\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n').encode()
    body += (f'--synthetic\r\nContent-Disposition: form-data; name="{audio_field}"; filename="ref.wav"\r\n'
             f'Content-Type: audio/wav\r\n\r\n').encode()
    body += t16_wav(3)
    body += b'\r\n--synthetic--\r\n'
    headers = {'Content-Type': 'multipart/form-data; boundary=synthetic'}
    if auth:
        headers['Authorization'] = 'Bearer mock-key'
    conn = http.client.HTTPConnection('mock-tts', 3901, timeout=30)
    conn.request('POST', '/profiles', bytes(body), headers)
    response = conn.getresponse()
    status, data = response.status, json.loads(response.read() or b'null')
    conn.close()
    return status, data


status, _ = t16_profile_probe(
    [('name', 'ts_ref_probe0000000'), ('language', 'zh'), ('reference_text', '探针')], 'file', True)
assert status == 422, status
status, _ = t16_profile_probe(
    [('name', 'ts_ref_probe0000000'), ('language', 'zh'), ('ref_text', '')], 'ref_audio', False)
assert status == 401, status
status, profile = t16_profile_probe(
    [('name', 'ts_ref_probe0000000'), ('language', 'zh'), ('ref_text', '探针文本')], 'ref_audio', True)
assert status == 200, status
assert profile['id'].startswith('vs-mock-profile-'), profile
assert profile['language'] == 'zh' and profile['ref_text'] == '探针文本', profile
assert 'voice_id' not in profile, profile
# The voices list exposes the stored profile under `voice_id` = top-level id.
conn = http.client.HTTPConnection('mock-tts', 3901, timeout=30)
conn.request('GET', '/v1/audio/voices', headers={'Authorization': 'Bearer mock-key'})
response = conn.getresponse()
listed = json.loads(response.read())['voices']
conn.close()
assert any(v['voice_id'] == profile['id'] and v['name'] == 'ts_ref_probe0000000' for v in listed), listed
print('TTS-16b PC contract probe: legacy field names 422, anonymous 401, full profile object '
      'with top-level id echoed as voice_id in the voices list passed')
