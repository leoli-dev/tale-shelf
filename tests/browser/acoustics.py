"""只为全新的一次性回环项目生成测试录音。"""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import time
import uuid


def key():
    return str(uuid.uuid4())


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(parts):
    pcm = bytearray()
    for hz, seconds in parts:
        pcm.extend(subprocess.check_output([
            "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
            f"sine=frequency={hz}:sample_rate=24000:duration={seconds}",
            "-f", "s16le", "pipe:1"]))
    return subprocess.check_output([
        "ffmpeg", "-nostdin", "-v", "error", "-f", "s16le", "-ar", "24000",
        "-ac", "1", "-i", "pipe:0", "-c:a", "libmp3lame", "-b:a", "64k",
        "-f", "mp3", "pipe:1"], input=pcm)


db = sqlite3.connect("file:/fixture/state/app.sqlite?mode=rw", uri=True)
db.execute("PRAGMA foreign_keys=ON")
if db.execute("SELECT count(*) FROM books").fetchone()[0]:
    raise SystemExit("Expected an empty test library")
(owner, name), = db.execute("SELECT id,username FROM users").fetchall()
if name != "admin":
    raise SystemExit("Expected a single test administrator")
book, chapter, section, rev = (key() for _ in range(4))
now = int(time.time() * 1000)
text = "合成夹具"
with db:
    db.execute("INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES(?,?,'声学分析验收',?,?)",
               (book, owner, now, now))
    db.execute("INSERT INTO chapters(id,book_id,position,title,created_at_ms,updated_at_ms) VALUES(?,?,0,'合成信号',?,?)",
               (chapter, book, now, now))
    db.execute("INSERT INTO sections(id,chapter_id,position,title,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,0,'本地分析',?,?,?)",
               (section, chapter, rev, now, now))
    db.execute("""INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,created_by,created_at_ms)
                  VALUES(?,?,1,?,?,?,'paste',?,?)""",
               (rev, section, text, len(text), digest(text.encode()), owner, now))
    for label, parts in [
        ("静音", [(0, 5)]),
        ("持续尖音", [(150, 1), (950, 1), (150, 1)]),
        ("滑窗变调", [(160, 12), (275, 6)]),
        ("相邻分块", [(150, 3), (280, 3)]),
        ("稳定对照", [(160, 12)]),
        ("取消测试", [(160, 300)]),
    ]:
        audio = encode(parts)
        rid = key()
        path = f"audio/{book}/{section}/{rid}.mp3"
        file = Path("/fixture/media") / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(audio)
        # The stream has a leading ID3 tag and 192-byte MPEG-2 frames.
        duration = len(audio) // 192 * 24
        chunks = []
        if label == "相邻分块":
            for i in range(2):
                start = 1105 + i * 72000
                chunks.append(dict(start_char=i*2, end_char=i*2+2, start_sample=start,
                                   end_sample=start+72000, start_ms=start//24 if i else 0,
                                   end_ms=(start+72000)//24))
        db.execute("""INSERT INTO audio_renditions(id,book_id,section_id,section_revision_id,
                   provider_kind,provider_label,model_key,model_display_name,voice_key,voice_display_name,
                   options_json,file_path,byte_size,duration_ms,chunk_map_json,created_by,created_at_ms,media_sha256,synthesis_report,synthesis_identity,media_check)
                   VALUES(?,?,?,?,'fake','合成','fake-fast','测试','fake-low',?,'{}',?,?,?,?,?,?,?,'[]','null','null')""",
                   (rid, book, section, rev, label, path, len(audio), duration, json.dumps(chunks),
                    owner, now, digest(audio)))
print("Synthetic acoustic fixture ready")
