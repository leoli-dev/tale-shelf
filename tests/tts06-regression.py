from email.utils import formatdate
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from time import sleep, time
from urllib.parse import parse_qs, urlsplit

source = Path('/source/ci/smoke.py').read_text().split("assert call('GET', '/health/live')")[0]
exec(source)
mode = 'complete'
marker = 'synthetic-provider-only-message'
requests = []
retry_header = None


def voice(key, language='en'):
    return {'voice_id': key, 'name': key, 'language': language}


def future_rfc850():
    now = datetime.now(timezone.utc)
    return now.replace(year=now.year + 44, month=1, day=1).strftime('%A, %d-%b-%y %H:%M:%S GMT')


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def respond(self, status, data, retry_after=None):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        if retry_after:
            self.send_header('Retry-After', retry_after)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == '/v1/tts/voices':
            self.respond(200, {'voices': [voice('eve'), voice('ara', 'zh')]})
            return
        assert url.path == '/v1/custom-voices'
        q = parse_qs(url.query)
        assert q['limit'] == ['100']
        if mode.startswith('first-'):
            self.respond(int(mode.split('-')[1]), {'error': marker})
        elif 'pagination_token' not in q:
            self.respond(200, {'voices': [voice('clone-one')], 'pagination_token': 'page 2?'})
        else:
            assert q['pagination_token'] == ['page 2?']
            if mode.startswith('second-'):
                self.respond(int(mode.split('-')[1]), {'error': marker})
            else:
                self.respond(200, {'voices': [voice('clone-two')], 'pagination_token': None})

    def do_POST(self):
        global retry_header
        assert self.path == '/v1/tts'
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        assert request['voice_id'] == 'eve' and request['language'] == 'zh'
        requests.append((time(), request))
        if len(requests) > 1:
            body = Path('/evidence/synthetic.mp3').read_bytes()
            self.send_response(200)
            self.send_header('Content-Type', 'audio/mpeg')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        retry_header = {
            'numeric-retry': '90',
            'date-retry': formatdate(time() + 90, usegmt=True),
            'invalid-retry': 'not a date',
            'past-retry': formatdate(time() - 90, usegmt=True),
            'capped-retry': formatdate(time() + 7200, usegmt=True),
            'rfc850-future': future_rfc850(),
            'rfc850-separator': datetime.fromtimestamp(time() + 7200, timezone.utc).strftime('%A, %d-%b-%yX%H:%M:%S GMT'),
            'same-job-date': formatdate(time() + 20, usegmt=True),
        }[mode]
        self.respond(429, {'error': marker}, retry_header)


fixture = ThreadingHTTPServer(('0.0.0.0', 8102), Fixture)
Thread(target=fixture.serve_forever, daemon=True).start()


def expect(method, path, status, body=None, headers=None):
    actual, result = call(method, path, body, headers)
    assert actual == status, (method, path, status, actual, result)
    assert marker not in json.dumps(result)
    return result


expect('GET', '/auth/session', 200)
expect('POST', '/auth/login', 200, {'username': 'admin', 'password': 'synthetic-admin-password'})


def create(label):
    p = expect('POST', '/admin/tts/providers', 201, {'kind': 'xai', 'label': label,
        'base_url': 'http://catalog-fixture:8102', 'secret': 'synthetic-catalog-key'})
    assert p['health_status'] == 'ok'
    return '/admin/tts/providers/' + p['id']


for code in (403, 404):
    mode = f'first-{code}'
    provider = create(mode)
    assert expect('POST', provider + '/refresh', 200)['voices_total'] == 2
    assert expect('GET', provider + '/models', 200)['items'][0]['default_voice_key'] == 'eve'
    print(f'Initial optional {code}: built-ins available, Eve seeded')

mode = 'complete'
provider = create('two-page synthetic catalog')
model = expect('GET', provider + '/models', 200)['items'][0]
assert expect('POST', provider + '/refresh', 200)['voices_total'] == 4
expect('PATCH', '/admin/tts/models/' + model['id'], 200, {'enabled': True,
    'display_name': 'Synthetic admin display', 'default_voice_key': 'clone-two',
    'default_options': {'language': 'ja', 'speed': 1.25, 'text_normalization': True}})


def inventory():
    return {v['voice_key']: v for v in expect('GET', '/tts/models/' + model['id'] + '/voices?language=zh', 200)['items']}


assert inventory()['clone-two']['language'] == 'en'
mode = 'second-503'
expect('POST', provider + '/refresh', 502)
assert sorted(inventory()) == ['ara', 'clone-one', 'clone-two', 'eve']
mode = 'complete'
expect('POST', provider + '/refresh', 200)
retained = expect('GET', provider + '/models', 200)['items'][0]
assert retained['default_voice_key'] == 'clone-two' and retained['display_name'] == 'Synthetic admin display'
assert retained['default_options'] == {'language': 'ja', 'speed': 1.25, 'text_normalization': True}
print('Continuation 503 preserves all voices; complete refresh preserves chosen default, display name and options')

for code in (403, 404):
    mode = f'second-{code}'
    before = inventory()
    before_admin = expect('GET', provider + '/voices', 200)
    before_model = expect('GET', provider + '/models', 200)['items'][0]
    status, result = call('POST', provider + '/refresh')
    visible = sorted(inventory())
    retained = expect('GET', provider + '/models', 200)['items'][0]
    print(f'Continuation {code}: refresh HTTP {status}, visible voices {visible}, saved default {retained["default_voice_key"]}')
    assert marker not in json.dumps(result)
    assert status == 502, result
    assert inventory() == before
    assert expect('GET', provider + '/voices', 200) == before_admin
    assert retained == before_model
    mode = 'complete'
    expect('POST', provider + '/refresh', 200)

book = expect('POST', '/books', 201, {'title': 'Synthetic review book'})
book = expect('POST', f'/books/{book["id"]}/chapters', 201, {'title': 'Synthetic chapter'},
              {'If-Match': f'"{book["version"]}"'})
chapter = book['chapters'][0]
for mode, expected in [('numeric-retry', 90), ('date-retry', 90),
                       ('invalid-retry', 15), ('past-retry', 15),
                       ('capped-retry', 3600), ('rfc850-future', 3600),
                       ('rfc850-separator', 15), ('same-job-date', 20)]:
    requests.clear()
    section = expect('POST', f'/chapters/{chapter["id"]}/sections', 201,
                     {'title': mode, 'text': '合成测试。'}, {'If-Match': f'"{chapter["version"]}"'})
    job = expect('POST', f'/sections/{section["id"]}/generate', 201,
                 {'model_id': model['id'], 'voice_key': 'eve', 'options': {'language': 'zh'}})
    for _ in range(60):
        item = expect('GET', f'/jobs/{job["id"]}', 200)
        if item['status'] == 'retry_wait':
            break
        sleep(0.1)
    assert item['status'] == 'retry_wait'
    assert item['id'] == job['id'] and len(requests) == 1
    scheduled = item['next_attempt_at_ms'] / 1000 - requests[0][0]
    assert expected - 1 <= scheduled <= expected + 2, (mode, scheduled, item)
    print(f'{mode}: same job {job["id"]}, Retry-After {retry_header!r}, scheduled delay {scheduled:.1f} seconds')
    if mode == 'same-job-date':
        for _ in range(350):
            item = expect('GET', f'/jobs/{job["id"]}', 200)
            if item['status'] == 'completed':
                break
            assert item['status'] not in ('failed', 'canceled'), item
            sleep(0.1)
        assert item['status'] == 'completed' and item['id'] == job['id'], item
        assert len(requests) == 2 and requests[0][1] == requests[1][1]
        audio = expect('GET', f'/sections/{section["id"]}/audio', 200)
        assert len(audio['items']) == 1
        print('HTTP-date retry: same job completed with exactly two identical synthesis requests and published synthetic audio')
    else:
        expect('POST', f'/jobs/{job["id"]}/cancel', 200)
    chapter = expect('GET', f'/books/{book["id"]}', 200)['chapters'][0]
