"""只读检查本测试启动器的临时卷，不能用于正式数据库。"""
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import time

evidence = Path('/evidence')
state = json.loads((evidence / 'fixture-state.json').read_text())
db = sqlite3.connect('file:/data/state/app.sqlite?mode=ro', uri=True)
db.row_factory = sqlite3.Row
media = Path('/data/media').resolve()


def media_path(relative):
    result = (media / relative).resolve()
    assert result.is_relative_to(media) and result != media, relative
    return result


def probe(file):
    result = subprocess.run(['ffprobe', '-v', 'error', '-show_entries',
                             'format=duration,size:stream=codec_name,sample_rate,channels',
                             '-of', 'json', str(file)], check=True, capture_output=True, text=True)
    # Decode the whole file, rather than checking only headers or a prefix.
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-i', str(file),
                    '-f', 'null', '-'], check=True, capture_output=True)
    return json.loads(result.stdout)


if os.environ['PHASE'] == 'coverage':
    records = []
    paths = {r['id']: r['file_path'] for r in db.execute('SELECT id,file_path FROM audio_renditions')}
    (evidence / 'pre-deletion-paths.json').write_text(json.dumps(paths, indent=2))
    # Both targets exist before the lifecycle phase can issue either deletion.
    # In particular the offline scenario's output is not one of the long probes.
    old_id = state['longJobs'][0]['job']['result_rendition_id']
    section_id = state['sections'][8]['id']
    section_audio = list(db.execute('SELECT * FROM audio_renditions WHERE section_id=?', (section_id,)))
    assert len(section_audio) == 1
    targets = []
    for rendition_id in [old_id, section_audio[0]['id']]:
        rendition = db.execute('SELECT * FROM audio_renditions WHERE id=?', (rendition_id,)).fetchone()
        file = media_path(rendition['file_path'])
        assert file.is_file(), str(file)
        size = file.stat().st_size
        assert size > 0 and size == rendition['byte_size'], (str(file), size)
        targets.append({'rendition': rendition_id, 'section': rendition['section_id'],
                        'relative_path': rendition['file_path'], 'exact_path': str(file),
                        'exists': True, 'size_bytes': size, 'db_byte_size': rendition['byte_size']})
    (evidence / 'pre-deletion-files.json').write_text(json.dumps(targets, indent=2))
    for item in state['longJobs']:
        revision = db.execute('SELECT * FROM section_revisions WHERE id=?', (item['revision'],)).fetchone()
        assert len(revision['text']) == item['length']
        assert hashlib.sha256(revision['text'].encode()).hexdigest() == item['sha256'] == revision['sha256']
        job = db.execute('SELECT * FROM tts_jobs WHERE id=?', (item['job']['id'],)).fetchone()
        assert job['model_key'] == item['model_key']
        provider = db.execute('SELECT * FROM tts_providers WHERE id=?', (job['provider_id'],)).fetchone()
        expected_default = 600 if item['provider'] == 'voicestudio' else 3000
        cap = {'minimax': 9000, 'xai': 15000, 'voicestudio': 4000}[item['provider']]
        assert provider['chunk_chars'] == expected_default
        model = db.execute('SELECT capabilities_json FROM tts_models WHERE provider_id=? AND model_key=?', (job['provider_id'], job['model_key'])).fetchone()
        capabilities = json.loads(model['capabilities_json'])
        assert capabilities['max_input_chars'] == cap and capabilities['count_rule'] == 'chars'
        rendition = db.execute('SELECT * FROM audio_renditions WHERE id=?', (job['result_rendition_id'],)).fetchone()
        assert rendition['section_revision_id'] == revision['id']
        # Publication deliberately removes temporary chunk rows/files. The
        # durable rendition map retains the original raw scalar ranges.
        chunks = json.loads(rendition['chunk_map_json'])
        assert len(chunks) == job['chunks_total'] == job['chunks_done']
        assert job['status'] == 'completed'
        assert db.execute('SELECT count(*) FROM tts_job_chunks WHERE job_id=?', (job['id'],)).fetchone()[0] == 0
        end = 0
        elapsed = 0
        wire_lengths = []
        for i, chunk in enumerate(chunks):
            assert chunk['start_char'] == end
            end = chunk['end_char']
            length = end - chunk['start_char']
            span = revision['text'][chunk['start_char']:end]
            wire_lengths.append(len(span.strip()))
            assert 0 < length <= min(expected_default, cap)
            assert chunk['start_ms'] == elapsed and chunk['end_ms'] > elapsed
            elapsed = chunk['end_ms']
        assert end == item['length'] == job['chars_total'] == job['chars_done']
        observations = item['mock_speech_requests']
        assert [r['char_count'] for r in observations] == wire_lengths
        file = media_path(rendition['file_path'])
        assert file.stat().st_size == rendition['byte_size']
        output = probe(file)
        probed_ms = float(output['format']['duration']) * 1000
        assert abs(probed_ms - rendition['duration_ms']) < 100
        # Sine output should cover the requested content duration, allowing MP3 padding.
        assert probed_ms >= sum(wire_lengths) * 0.02 * 1000 - 100
        assert probed_ms <= item['length'] * 0.02 * 1000 + len(chunks) * 1500
        records.append({'provider': item['provider'], 'length': item['length'], 'sha256': item['sha256'],
                        'default_chunk_chars': expected_default, 'provider_cap': cap,
                        'model_capabilities': capabilities, 'mock_speech_requests': item.get('mock_speech_requests'),
                        'upstream_scalars': sum(wire_lengths), 'boundary_whitespace_trimmed': item['length'] - sum(wire_lengths),
                        'first_attempt_upstream_scalars': sum(wire_lengths), 'retry_attempt_upstream_scalars': 0,
                        'range_source': 'audio_renditions.chunk_map_json', 'temporary_chunk_rows_reclaimed': True,
                        'job': job['id'], 'chunks_total': len(chunks), 'chunks': chunks,
                        'complete_contiguous_input_coverage': True, 'full_decode_passed': True,
                        'rendition': dict(rendition), 'probe': output})
    retry = dict(db.execute('SELECT * FROM tts_jobs WHERE id=?', (state['retryJob'],)).fetchone())
    assert retry['status'] == 'completed' and retry['chunks_total'] == retry['chunks_done'] == 1
    assert len(state['retryRequests']) == 3
    assert len({r['char_count'] for r in state['retryRequests']}) == 1
    queue = [dict(r) for r in db.execute('SELECT id,started_at_ms,finished_at_ms,status FROM tts_jobs WHERE id IN (%s)' % ','.join('?' for _ in state['queueJobs']), [j['id'] for j in state['queueJobs']])]
    moved = next(j for j in queue if j['id'] == state['queueJobs'][-1]['id'])
    assert moved['started_at_ms'] == min(j['started_at_ms'] for j in queue)
    assert moved['status'] == 'canceled'
    # Pause yields a source slot, so intervals can overlap; request-level maxima
    # are covered by worker CI, not inferred from whole-job intervals here.
    (evidence / 'coverage.json').write_text(json.dumps({'source': os.environ.get('SOURCE_SHA'), 'long_sections': records,
                                                      'busy_retry_job': retry, 'busy_retry_requests': state['retryRequests'], 'queue_order': queue}, indent=2))
else:
    paths = json.loads((evidence / 'pre-deletion-paths.json').read_text())
    deleted = state['deletedRenditions']
    before = json.loads((evidence / 'pre-deletion-files.json').read_text())
    assert len(deleted) == 2 and set(deleted) == {item['rendition'] for item in before}
    for item in before:
        assert item['exists'] and item['size_bytes'] > 0
        assert item['size_bytes'] == item['db_byte_size']
        assert paths[item['rendition']] == item['relative_path']
        assert str(media_path(paths[item['rendition']])) == item['exact_path']
    for _ in range(60):
        remaining = [paths[i] for i in deleted if media_path(paths[i]).exists()]
        if not remaining:
            break
        time.sleep(1)
    assert not remaining, remaining
    for rendition in deleted:
        assert db.execute('SELECT count(*) FROM audio_renditions WHERE id=?', (rendition,)).fetchone()[0] == 0
    assert db.execute('SELECT count(*) FROM sections WHERE id=?', (state['deletedSection'],)).fetchone()[0] == 0
    assert db.execute('SELECT count(*) FROM section_revisions WHERE section_id=?', (state['deletedSection'],)).fetchone()[0] == 0
    result = {'deleted_renditions': deleted, 'exact_removed_paths': [paths[i] for i in deleted],
              'pre_delete_files': before, 'present_positive_size_to_absent': True,
              'deleted_section': state['deletedSection'], 'remaining_deleted_files': remaining}
    (evidence / 'file-cleanup.json').write_text(json.dumps(result, indent=2))
    videos = []
    for file in sorted((evidence / 'videos').glob('*.webm')):
        videos.append({'path': str(file.relative_to(evidence)), 'probe': probe(file)})
    (evidence / 'video-metadata.json').write_text(json.dumps(videos, indent=2))
    with (evidence / 'report.md').open('a') as report:
        report.write('\n自动化测试录像仅覆盖隔离环境。\n\n')
        for video in videos:
            report.write(f'- [{video["path"]}]({video["path"]})，时长 {video["probe"]["format"]["duration"]} 秒。\n')
        if not videos:
            report.write('录像功能已关闭，本次没有核验录像。\n')
print('TTS-09 artifact verification passed:', os.environ['PHASE'])
