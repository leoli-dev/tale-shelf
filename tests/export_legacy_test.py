"""仅用合成数据测试导出，不访问正式服务或真实用户数据。"""
import hashlib
import importlib.util
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'scripts/legacy/export-legacy-txt.py'
spec = importlib.util.spec_from_file_location('export_legacy', SCRIPT)
exporter = importlib.util.module_from_spec(spec)
spec.loader.exec_module(exporter)


class ExportTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.media = self.root / 'media'
        self.media.mkdir()
        self.db = self.root / 'legacy.sqlite'
        conn = sqlite3.connect(self.db)
        conn.executescript('''
        CREATE TABLE books(id,owner_id,title,trashed_at_ms,created_at_ms,active_revision_id);
        CREATE TABLE book_manifests(owner_id,book_id,id,version);
        CREATE TABLE section_title_events(owner_id,book_id,chapter_id,section_id,version,title);
        CREATE TABLE section_context_titles(owner_id,book_id,chapter_id,section_id,manifest_id,version,title);
        CREATE TABLE section_manifest_publications(owner_id,book_id,manifest_id);
        CREATE TABLE book_manifest_heads(owner_id,book_id,manifest_id);
        CREATE TABLE book_manifest_entries(owner_id,book_id,manifest_id,ordinal,chapter_id,revision_id,title_override);
        CREATE TABLE chapter_revisions(owner_id,book_id,chapter_id,revision_id,content_chapter_id);
        CREATE TABLE chapters(id,owner_id,book_id,title,revision_id,ordinal,display_start_cp,display_end_cp);
        CREATE TABLE chapter_sections(id,owner_id,book_id,chapter_id,revision_id,ordinal,title,display_start_cp,display_end_cp);
        CREATE TABLE text_revisions(id,owner_id,book_id,display_object_id);
        CREATE TABLE storage_objects(id,owner_id,storage_key);
        INSERT INTO books VALUES('b','u','合成/书',NULL,1,NULL),('t','u','已删除',1,2,NULL),('other','v','合成\\书',NULL,3,NULL);
        INSERT INTO book_manifests VALUES('u','b','current',3),('v','other','empty',1);
        INSERT INTO book_manifest_heads VALUES('u','b','current'),('v','other','empty');
        INSERT INTO book_manifest_entries VALUES('u','b','current',9,'stable','r','第一卷/合成'),('u','b','current',20,'empty',NULL,'空章'),('u','b','old',0,'stable','old-r','过时');
        INSERT INTO chapter_revisions VALUES('u','b','stable','r','content');
        INSERT INTO chapters VALUES('content','u','b','原章名','r',0,0,7);
        INSERT INTO chapter_sections VALUES('s2','u','b','content','r',8,'二.txt',4,7),('s1','u','b','content','r',3,'序章.txt',0,4);
        INSERT INTO text_revisions VALUES('r','u','b','o');
        INSERT INTO storage_objects VALUES('o','u','display.txt');
        ''')
        conn.close()
        (self.media / 'display.txt').write_bytes('甲😀乙\n后文\n'.encode())

    def tearDown(self):
        self.temp.cleanup()

    def test_current_manifest_unicode_order_and_read_only(self):
        before = {p: hashlib.sha256(p.read_bytes()).hexdigest() for p in (self.db, self.media/'display.txt')}
        result = subprocess.run([sys.executable, '-I', str(SCRIPT), '--db', str(self.db), '--media', str(self.media), '--out', str(self.root/'out')], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {'books': 2, 'sections': 2})
        self.assertNotIn('合成', result.stdout)
        self.assertEqual((self.root/'out/合成_书/01_第一卷_合成/001_序章.txt').read_text(), '甲😀乙\n')
        self.assertEqual((self.root/'out/合成_书/01_第一卷_合成/002_二.txt').read_text(), '后文\n')
        summary = json.loads((self.root/'out/summary.json').read_text())
        self.assertEqual(summary['books'][0]['chapters'], 2)
        self.assertEqual(summary['books'][0]['sections'], 2)
        self.assertEqual(summary['books'][0]['characters'], 7)
        self.assertTrue((self.root/'out/合成_书/02_空章').is_dir())
        self.assertTrue((self.root/'out/合成_书_2').is_dir())
        self.assertEqual(before, {p: hashlib.sha256(p.read_bytes()).hexdigest() for p in before})
        with self.assertRaises(ValueError):
            exporter.export(self.db, self.media, self.root/'out')

    def test_rejects_wal_and_escaping_media(self):
        wal = Path(str(self.db)+'-wal')
        wal.touch()
        with self.assertRaises(ValueError):
            exporter.export(self.db, self.media, self.root/'out')

        wal.unlink()
        conn = sqlite3.connect(self.db)
        conn.execute("UPDATE storage_objects SET storage_key='../outside'")
        conn.commit()
        conn.close()
        with self.assertRaises(ValueError):
            exporter.export(self.db, self.media, self.root/'out')


    def test_schema72_title_precedence_null_resets_and_owner_scope(self):
        conn=sqlite3.connect(self.db)
        conn.executescript("""
        INSERT INTO section_manifest_publications VALUES('u','b','published');
        INSERT INTO section_context_titles VALUES('u','b','stable','s1','published',1,'上下文'),('u','b','stable','s1','unpublished',2,'未发布不能覆盖'),('foreign','b','stable','s1','published',3,'他人');
        INSERT INTO section_title_events VALUES('u','b','stable','s1',1,'早先改名'),('u','b','stable','s1',2,'当前改名'),('u','b','stable','s1',4,'未来标题');
        """)
        conn.commit()
        def title(out):
            summary=exporter.export(self.db,self.media,self.root/out)
            return summary['books'][0]['chapter_details'][0]['section_details'][0]['title']
        self.assertEqual(title('explicit'),'当前改名')
        conn.execute("INSERT INTO section_title_events VALUES('u','b','stable','s1',3,NULL)")
        conn.commit()
        self.assertEqual(title('context'),'上下文')
        conn.execute("INSERT INTO section_context_titles VALUES('u','b','stable','s1','published',3,NULL)")
        conn.commit()
        self.assertEqual(title('source'),'序章.txt')
        conn.close()

    def test_schema72_active_revision_without_manifest(self):
        conn=sqlite3.connect(self.db)
        conn.executescript("""
        INSERT INTO books VALUES('legacy','u','旧版布局',NULL,4,'legacy-r');
        INSERT INTO chapters VALUES('legacy-c','u','legacy','旧章','legacy-r',0,1,5);
        INSERT INTO text_revisions VALUES('legacy-r','u','legacy','legacy-o');
        INSERT INTO storage_objects VALUES('legacy-o','u','legacy.txt');
        """)
        conn.close()
        (self.media/'legacy.txt').write_text('前甲😀乙末',encoding='utf-8')
        summary=exporter.export(self.db,self.media,self.root/'legacy-out')
        self.assertEqual((self.root/'legacy-out/旧版布局/01_旧章/001_旧章.txt').read_text(),'甲😀乙末')
        self.assertEqual(summary['books'][-1]['characters'],4)
        self.assertEqual((self.root/'legacy-out').stat().st_mode&0o777,0o700)
        self.assertFalse((self.root/'legacy-out/.INCOMPLETE').exists())

    def test_nonnull_missing_binding_is_not_an_empty_chapter(self):
        conn=sqlite3.connect(self.db)
        conn.execute("DELETE FROM chapter_revisions")
        conn.commit()
        conn.close()
        with self.assertRaisesRegex(ValueError,'binding missing'):
            exporter.export(self.db,self.media,self.root/'broken')
        self.assertTrue((self.root/'broken/.INCOMPLETE').exists())
        self.assertFalse((self.root/'broken/summary.json').exists())


if __name__ == '__main__':
    unittest.main()
