"""带有虚构名称和描述的临时公共编号目录，不调用上游。"""
import json
import os
import re
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

VOICES = json.loads(Path('/source/tests/fixtures/minimax-system-voices.json').read_text())['voices']


class Handler(BaseHTTPRequestHandler):
    revision = 0

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('content-length', '0')))
        if self.path == '/__revision':
            Handler.revision += 1
            self.send_response(204)
            self.end_headers()
            return
        if self.path == '/v1/get_voice':
            rows = []
            for item in VOICES:
                key = item['id']
                suffix = key.split('_', 1)[-1]
                name = re.sub(r'([a-z])([A-Z])', r'\1 \2', suffix).replace('_', ' ')
                row = {'voice_id': key, 'voice_name': name,
                       'description': ['合成目录描述 synthetic catalog description']}
                if key == 'Korean_AirheadedGirl' and Handler.revision:
                    row.update(language='de', gender='female')
                rows.append(row)
            for key, language in [('synthetic-blank-language', ''),
                                  ('synthetic-space-language', '\t \u00a0\n'),
                                  ('synthetic-unknown-language', ' UNKNOWN ')]:
                rows.append({'voice_id': key, 'voice_name': key,
                             'language': language, 'description': ['合成来源空语言']})
            if os.environ.get('UX07_PRESET_FIXTURE') == '1':
                # Explicit synthetic source support for the locked preset-sheet
                # voice, absent from the separate 332-ID UX-06 public fixture.
                rows.append({'voice_id': 'Calm_Woman', 'voice_name': 'Calm Woman',
                             'language': 'zh', 'gender': 'female',
                             'description': ['平静、温柔的成年女声（合成目录）']})
            data = json.dumps({'base_resp': {'status_code': 0}, 'system_voice': rows,
                               'voice_cloning': [], 'voice_generation': []}).encode()
            self.send_response(200)
            self.send_header('content-type', 'application/json')
            self.send_header('content-length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        # Only the existing isolated tone generator, using its synthetic key.
        request = urllib.request.Request('http://mock-tts:8101' + self.path, body,
                                         {'Authorization': 'Bearer mock-key', 'Content-Type': 'application/json'})
        with urllib.request.urlopen(request) as response:
            data = response.read()
            self.send_response(response.status)
            self.send_header('content-type', 'application/json')
            self.end_headers()
            self.wfile.write(data)


ThreadingHTTPServer(('0.0.0.0', 8101), Handler).serve_forever()
