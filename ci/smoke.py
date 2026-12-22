import http.client
import json
import uuid

cookies = {}
csrf = ''
def call(method, path, body=None, extra_headers=None):
    global csrf
    conn = http.client.HTTPConnection('api', 8080, timeout=15)
    headers = {'Origin': 'https://localhost', 'Content-Type': 'application/json', 'Cookie': '; '.join(k+'='+v for k,v in cookies.items())}
    if method == 'POST' and path.endswith('/generate'):
        headers['Idempotency-Key'] = str(uuid.uuid4())
    if csrf:
        headers['X-CSRF-Token'] = csrf
    headers.update(extra_headers or {})
    conn.request(method, '/api/v1'+path, json.dumps(body) if body is not None else None, headers)
    response = conn.getresponse()
    for key, value in response.getheaders():
        if key.lower() == 'set-cookie':
            name, value = value.split(';')[0].split('=', 1)
            cookies[name] = value
    data = response.read()
    result = json.loads(data) if data else None
    if isinstance(result, dict) and 'csrf_token' in result:
        csrf = result['csrf_token']
    status = response.status
    conn.close()
    return status, result

assert call('GET', '/health/live')[0] == 204
assert call('GET', '/auth/session')[0] == 200
status, admin = call('POST', '/auth/login', {'username':'admin','password':'synthetic-admin-password'})
assert status == 200
assert call('GET', '/me')[0] == 200
assert call('POST','/admin/users',{'username':'partner','display_name':'家人','role':'user','password':'synthetic-user-password'})[0] == 201
assert call('POST','/auth/logout')[0] == 204
assert call('GET','/auth/session')[0] == 200
status, partner = call('POST','/auth/login',{'username':'partner','password':'synthetic-user-password'})
assert status == 200 and partner['user']['must_change_password']
assert call('GET','/me')[0] == 403
assert call('POST','/auth/password',{'current_password':'synthetic-user-password','new_password':'synthetic-changed-password'})[0] == 200
status, me = call('GET','/me')
assert status == 200 and not me['must_change_password']
print('CORE-01 isolated smoke: migration, health, bootstrap, second user, required password change, /me passed')
