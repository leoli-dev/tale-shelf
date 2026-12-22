#!/usr/bin/env python3
"""导出停服后取得的一致快照。请用 python3 -I 运行，仅需标准库。输入须为已完成 WAL 检查点的临时副本。只读访问，不打印书名和正文。"""
import argparse
import json
from pathlib import Path
import re
import sqlite3
import sys
import os


def write_private(path, text):
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w', encoding='utf-8', newline='\n') as dest:
        dest.write(text)


def current_title(conn, book, entry, section, version):
    binding = (book['owner_id'], book['id'], entry['chapter_id'], section['id'], version)
    explicit = conn.execute('SELECT title FROM section_title_events WHERE owner_id=? AND book_id=? AND chapter_id=? AND section_id=? AND version<=? ORDER BY version DESC LIMIT 1', binding).fetchone()
    if explicit is not None and explicit['title'] is not None:
        return explicit['title']
    context = conn.execute('SELECT c.title FROM section_context_titles c JOIN section_manifest_publications p USING(owner_id,book_id,manifest_id) WHERE c.owner_id=? AND c.book_id=? AND c.chapter_id=? AND c.section_id=? AND c.version<=? ORDER BY c.version DESC LIMIT 1', binding).fetchone()
    return context['title'] if context is not None and context['title'] is not None else section['title']


def active_layout(conn, book):
    head = conn.execute('SELECT h.manifest_id,m.version FROM book_manifest_heads h JOIN book_manifests m ON m.owner_id=h.owner_id AND m.book_id=h.book_id AND m.id=h.manifest_id WHERE h.owner_id=? AND h.book_id=?', (book['owner_id'], book['id'])).fetchone()
    if head is not None:
        entries = conn.execute('SELECT * FROM book_manifest_entries WHERE owner_id=? AND book_id=? AND manifest_id=? ORDER BY ordinal', (book['owner_id'], book['id'], head['manifest_id'])).fetchall()
        result = []
        for entry in entries:
            chapter = None
            if entry['revision_id'] is not None:
                chapter = conn.execute('SELECT c.* FROM chapter_revisions r JOIN chapters c ON c.owner_id=r.owner_id AND c.book_id=r.book_id AND c.id=r.content_chapter_id AND c.revision_id=r.revision_id WHERE r.owner_id=? AND r.book_id=? AND r.chapter_id=? AND r.revision_id=?', (book['owner_id'], book['id'], entry['chapter_id'], entry['revision_id'])).fetchone()
                if chapter is None:
                    raise ValueError('nonempty chapter binding missing')
            title = entry['title_override'] if entry['title_override'] is not None else chapter['title'] if chapter is not None else None
            if title is None:
                raise ValueError('chapter title missing')
            sections = [] if chapter is None else conn.execute('SELECT * FROM chapter_sections WHERE owner_id=? AND book_id=? AND revision_id=? AND chapter_id=? ORDER BY ordinal', (book['owner_id'], book['id'], entry['revision_id'], chapter['id'])).fetchall()
            projected = [dict(section, title=current_title(conn, book, entry, section, head['version'])) for section in sections]
            result.append((title, entry['revision_id'], projected))
        return result
    # Schema-72 still exposes revision-backed books without a manifest. Their
    # original reader unit is a chapter: preserve each as one section, with its
    # revision-wide codepoint range, rather than dropping visible body text.
    revision = book['active_revision_id']
    if revision is None:
        return []
    exists = conn.execute('SELECT 1 FROM text_revisions WHERE owner_id=? AND book_id=? AND id=?', (book['owner_id'], book['id'], revision)).fetchone()
    if exists is None:
        raise ValueError('active text binding missing')
    chapters = conn.execute('SELECT * FROM chapters WHERE owner_id=? AND book_id=? AND revision_id=? ORDER BY ordinal', (book['owner_id'], book['id'], revision)).fetchall()
    return [(c['title'], revision, [dict(c)]) for c in chapters]


def export(db_path, media, out):
    db_path, media, out = db_path.resolve(), media.resolve(), out.resolve()
    if out.exists():
        raise ValueError('output directory must not already exist')
    if out == media or media in out.parents or out in media.parents:
        raise ValueError('output and source media must be separate')
    if any(Path(str(db_path) + suffix).exists() for suffix in ('-wal', '-journal')):
        raise ValueError('checkpoint the disposable snapshot before immutable export')
    conn = sqlite3.connect(db_path.as_uri() + '?mode=ro&immutable=1', uri=True)
    conn.row_factory = sqlite3.Row
    try:
        conn.execute('PRAGMA query_only=ON')
        for table, columns in {
            'books': {'owner_id', 'id', 'title', 'active_revision_id', 'trashed_at_ms', 'created_at_ms'},
            'book_manifests': {'owner_id', 'book_id', 'id', 'version'},
            'book_manifest_heads': {'owner_id', 'book_id', 'manifest_id'},
            'book_manifest_entries': {'owner_id', 'book_id', 'manifest_id', 'ordinal', 'chapter_id', 'revision_id', 'title_override'},
            'chapter_revisions': {'owner_id', 'book_id', 'chapter_id', 'revision_id', 'content_chapter_id'},
            'chapters': {'id', 'owner_id', 'book_id', 'revision_id', 'ordinal', 'title', 'display_start_cp', 'display_end_cp'},
            'chapter_sections': {'id', 'owner_id', 'book_id', 'chapter_id', 'revision_id', 'ordinal', 'title', 'display_start_cp', 'display_end_cp'},
            'section_title_events': {'owner_id', 'book_id', 'chapter_id', 'section_id', 'version', 'title'},
            'section_context_titles': {'owner_id', 'book_id', 'chapter_id', 'section_id', 'manifest_id', 'version', 'title'},
            'section_manifest_publications': {'owner_id', 'book_id', 'manifest_id'},
            'text_revisions': {'id', 'owner_id', 'book_id', 'display_object_id'},
            'storage_objects': {'id', 'owner_id', 'storage_key'},
        }.items():
            actual = {r['name'] for r in conn.execute('PRAGMA table_info(' + table + ')')}
            if not columns <= actual:
                raise ValueError('unsupported legacy schema')
        out.mkdir(parents=True, mode=0o700)
        os.chmod(out, 0o700)
        marker = out / '.INCOMPLETE'
        write_private(marker, 'Interrupted exports are not complete; discard this directory before retrying.\n')
        summary = {'books': []}
        used = {'summary.json', '.incomplete'}
        for book in conn.execute('SELECT * FROM books WHERE trashed_at_ms IS NULL ORDER BY created_at_ms,id'):
            folder = name(book['title'])
            base, suffix = folder, 2
            while folder.casefold() in used:
                folder = base + '_' + str(suffix)
                suffix += 1
            used.add(folder.casefold())
            book_dir = out / folder
            book_dir.mkdir(mode=0o700)
            entries = active_layout(conn, book)
            stats = {'title': book['title'], 'directory': folder, 'chapters': len(entries), 'sections': 0, 'characters': 0, 'chapter_details': []}
            for index, (title, revision, sections) in enumerate(entries, 1):
                chapter_dir = book_dir / (str(index).zfill(max(2, len(str(len(entries))))) + '_' + name(title))
                chapter_dir.mkdir(mode=0o700)
                detail = {'title': title, 'sections': 0, 'characters': 0, 'section_details': []}
                if revision is not None:
                    obj = conn.execute('SELECT o.storage_key FROM text_revisions t JOIN storage_objects o ON o.owner_id=t.owner_id AND o.id=t.display_object_id WHERE t.owner_id=? AND t.book_id=? AND t.id=?', (book['owner_id'], book['id'], revision)).fetchone()
                    if obj is None:
                        raise ValueError('display object missing')
                    key = obj['storage_key']
                    source = (media / key).resolve()
                    if Path(key).is_absolute() or '\\' in key or '..' in Path(key).parts or media not in source.parents:
                        raise ValueError('unsafe media path')
                    text = source.read_bytes().decode('utf-8')
                    for section_index, section in enumerate(sections, 1):
                        start, end = section['display_start_cp'], section['display_end_cp']
                        if not 0 <= start <= end <= len(text):
                            raise ValueError('invalid display codepoint range')
                        body = text[start:end].replace('\r\n', '\n').replace('\r', '\n')
                        section_title = re.sub(r'\.txt$', '', section['title'], flags=re.IGNORECASE)
                        filename = str(section_index).zfill(max(3, len(str(len(sections))))) + '_' + name(section_title) + '.txt'
                        write_private(chapter_dir / filename, body)
                        detail['sections'] += 1
                        detail['characters'] += len(body)
                        detail['section_details'].append({'title': section['title'], 'characters': len(body)})
                stats['sections'] += detail['sections']
                stats['characters'] += detail['characters']
                stats['chapter_details'].append(detail)
            summary['books'].append(stats)
        write_private(out / 'summary.json', json.dumps(summary, ensure_ascii=False, indent=2) + '\n')
        marker.unlink()
        return summary
    finally:
        conn.close()


def name(value):
    value = re.sub(r'[/\\:*?"<>|\x00-\x1f]', '_', value).strip().rstrip('.')
    return value if value not in ('', '.', '..') else '_'



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('db', 'media', 'out'):
        parser.add_argument('--' + arg, type=Path, required=True)
    args = parser.parse_args()
    try:
        summary = export(args.db, args.media, args.out)
        print(json.dumps({'books': len(summary['books']), 'sections': sum(b['sections'] for b in summary['books'])}))
    except (ValueError, OSError, sqlite3.Error):
        print('Export failed; check the snapshot/schema/paths. Discard any output marked .INCOMPLETE before retrying.', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
