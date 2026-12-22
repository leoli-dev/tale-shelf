"""为按需运行的 quality_sidecar 回归测试模拟 HTTP 服务。在独立的内部 Docker 网络以 quality-stt 名称运行，不记录或保存音频。"""
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import re
import time

calls = Counter()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.reply(dict(calls))

    def reply(self, data):
        body = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except BrokenPipeError:
            pass  # Cancellation deliberately closes in-flight requests.

    def do_POST(self):
        assert self.path == "/v1/audio/transcriptions"
        data = self.rfile.read(int(self.headers["Content-Length"]))
        assert b"RIFF" in data
        model = re.search(rb'name="model"\r\n\r\n(\w+)', data)[1].decode()
        calls[model] += 1
        n = calls[model]
        if model == "sequential":
            words = list("春夏秋冬东南西北红橙黄绿青蓝紫")
            words[2] = "风林来云" if n == 1 else "风穿过竹林来云"
            words[13] = "山间清泉" if n == 3 else "山间清泉入溪流"
            text = "".join(words)
        elif model.startswith("local"):
            target = int(model[5:])
            words = list("春夏秋冬东南西北红橙黄绿青蓝紫")
            words[target - 1] = "风穿过竹林来云"
            if n == 1:
                words[target - 1] = {3: "风林来云", 2: "风穿过竹林竹林来云", 14: "风穿过竹"}[target]
            text = "".join(words)
        elif model == "restart":
            if n == 2:
                self.connection.close()
                return
            text = "风" * 70 if n == 1 else "云" * 20
        elif model in ("empty", "empty_repair"):
            self.reply({"words": []})
            return
        elif model == "denied":
            self.send_error(401, "synthetic upstream error")
            return
        elif model in ("cosy_repair_pass", "qwen_repair_pass") and n == 1:
            text = "风穿竹林来云"
        elif model in ("gap", "review_again", "repair_gap") or (model == "repair_pass" and n == 1):
            text = "风来云"
        elif model == "variation":
            text = "风川过竹林来云"
        elif model == "numbers":
            text = "今年二零二五年"
        elif model == "intentional":
            text = "慢走慢走"
        elif model == "negation":
            text = "请要走"
        elif model == "homophone":
            text = "林青到站"
        elif model == "scattered":
            text = "起山乙山丁山己山辛山癸山夏山冬山南山北山山止"
        elif model in ("silent_first", "silent_last", "all_empty"):
            if model == "all_empty" or n == (1 if model == "silent_first" else 2):
                self.reply({"words": []})
                return
            text = "风" * 90
        elif model in ("seam", "seam_gap"):
            text = "风" * 70 if n == 1 else "云" * (20 if model == "seam" else 16)
        elif model == "repeat":
            text = "请坐下坐下吧"
        else:
            if model.startswith("slow"):
                time.sleep(1)
            text = "风穿过竹林来云"
        self.reply({"words": [{"word": text, "start": 0.25, "end": 0.45}]})


ThreadingHTTPServer(("0.0.0.0", 8000), Handler).serve_forever()
