"""在内存 SQLite 中用合成数据检查仓库的书库查询。请在 Docker 的 Python 环境运行，将标准输出存到仓库外。不会打开应用数据库。"""
import json
import pathlib
import re
import sqlite3

source = pathlib.Path("src/library/books.rs").read_text()
query = re.search(r'let query\s*=\s*format!\(\s*r#"(.*?)"#\s*\)', source, re.S).group(1)
query = query.replace("{predicate}", "(CAST(? AS INTEGER)>activity_ms OR (activity_ms=CAST(? AS INTEGER) AND id<?))")
query = query.replace("{sort_key}", "activity_ms").replace("{direction}", "DESC")
db = sqlite3.connect(":memory:")
db.executescript("""
CREATE TABLE books(id TEXT PRIMARY KEY, owner_id TEXT, title TEXT, author TEXT,
 trashed_at_ms INTEGER, updated_at_ms INTEGER);
CREATE TABLE reading_progress(user_id TEXT,book_id TEXT,section_id TEXT,updated_at_ms INTEGER,PRIMARY KEY(user_id,book_id));
CREATE TABLE listening_state(user_id TEXT,book_id TEXT,updated_at_ms INTEGER,PRIMARY KEY(user_id,book_id));
CREATE TABLE chapters(id TEXT PRIMARY KEY,book_id TEXT,position INTEGER);
CREATE INDEX chapter_book ON chapters(book_id);
CREATE TABLE sections(id TEXT PRIMARY KEY,chapter_id TEXT,position INTEGER,current_revision_id TEXT);
CREATE INDEX section_chapter ON sections(chapter_id);
CREATE TABLE section_revisions(id TEXT PRIMARY KEY,char_count INTEGER);
""")
for book in range(80):
    bid = f"b{book:03}"
    db.execute("INSERT INTO books VALUES(?,?,?,?,NULL,?)", (bid,"owner",bid,"",book))
    db.execute("INSERT INTO chapters VALUES(?,?,0)",(bid,bid))
    for section in range(40):
        sid = f"{bid}-{section}"
        db.execute("INSERT INTO sections VALUES(?,?,?,?)",(sid,bid,section,sid))
        db.execute("INSERT INTO section_revisions VALUES(?,100)",(sid,))
db.execute("INSERT INTO listening_state VALUES('owner','b000',1000)")
db.execute("INSERT INTO reading_progress VALUES('owner','b001','b001-5',999)")
params=("owner",False,"","",2**63-1,2**63-1,"",3)
plan=[list(row) for row in db.execute("EXPLAIN QUERY PLAN "+query,params)]
rows=list(db.execute(query,params))
assert len(rows)==3
columns=[c[0] for c in db.execute(query,params).description]
values=[dict(zip(columns,row)) for row in rows]
assert [row["id"] for row in values]==["b000","b001","b079"]
assert all(row["section_count"]==40 and row["char_count"]==4000 for row in values)
assert sum("listening_state" in row[3] or "SEARCH l " in row[3] for row in plan)==1
assert any("MATERIALIZE page" in row[3] for row in plan)
print(json.dumps({"sqlite":sqlite3.sqlite_version,"books":80,"sections":3200,"page_limit_including_sentinel":3,"plan":plan,"wire_projection":values},indent=2))
