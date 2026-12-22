use super::replay::Replay;
use super::*;
use crate::{
    auth,
    http::{StrictJson, StrictQuery},
};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{sqlite::SqliteRow, Row};
use std::collections::HashSet;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new()
        .route(
            "/api/v1/imports",
            get(list)
                .post(create)
                .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/v1/imports/{id}", get(detail).delete(remove))
        .route(
            "/api/v1/imports/{id}/files/{idx}",
            put(upload)
                .patch(redecode)
                .layer(axum::extract::DefaultBodyLimit::max(
                    decode::IMPORT_MAX_BYTES,
                )),
        )
        .route("/api/v1/imports/{id}/commit", axum::routing::post(commit))
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Create {
    book_title: Option<String>,
    target_book_id: Option<String>,
    #[serde(default)]
    book_author: String,
    chapters: Vec<Chapter>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Chapter {
    title: String,
    files: Vec<File>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    rel_path: String,
    title: String,
    byte_size: i64,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Encoding {
    encoding: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Commit {
    skip_failed: bool,
    target_book_version: Option<i64>,
    // Keep the replay identity of requests without replacements unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    confirmed_factory_replacements: Vec<Confirmation>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    idx: i64,
    encoding: String,
    count: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    status: Option<String>,
    cursor: Option<String>,
    limit: Option<i64>,
}
fn raw_path(id: &str, idx: i64) -> String {
    format!("tmp/imports/{id}/{idx}")
}
async fn owned(tx: &mut crate::library::Tx<'_>, user: &str, id: &str) -> Result<SqliteRow> {
    sqlx::query("SELECT * FROM imports WHERE id=? AND owner_id=?")
        .bind(id)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}
fn uploading(row: &SqliteRow) -> Result<()> {
    if row.get::<String, _>("status") != "uploading" {
        return Err(fail(
            StatusCode::CONFLICT,
            "IMPORT_COMMITTED",
            "导入已经完成",
        ));
    }
    Ok(())
}
async fn file_row(tx: &mut crate::library::Tx<'_>, id: &str, idx: i64) -> Result<SqliteRow> {
    sqlx::query(&format!(
        "SELECT {FILE_METADATA} FROM import_files WHERE import_id=? AND idx=?"
    ))
    .bind(id)
    .bind(idx)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}
// Only old, uncommitted rows lack counts. Do not load ordinary file bodies
// when listing metadata or expose any text in the replacement report.
const FILE_METADATA: &str = "idx,chapter_idx,position,rel_path,title,byte_size,sha256,
    status,encoding,char_count,error_code,candidates_json,factory_replacement_count,
    CASE WHEN status='ready' AND factory_replacement_count IS NULL THEN text END AS legacy_text";

fn replacement_count(row: &SqliteRow) -> usize {
    if let Some(text) = row.get::<Option<&str>, _>("legacy_text") {
        return crate::tts::factory::symbols::for_import(text).1;
    }
    row.get::<Option<i64>, _>("factory_replacement_count")
        .unwrap_or(0) as usize
}

fn file_value(row: &SqliteRow) -> Result<Value> {
    let candidates: Value = serde_json::from_str(
        row.get::<Option<&str>, _>("candidates_json")
            .unwrap_or("[]"),
    )
    .map_err(internal)?;
    Ok(json!({
        "idx": row.get::<i64,_>("idx"),
        "chapter_idx": row.get::<i64,_>("chapter_idx"),
        "position": row.get::<i64,_>("position"),
        "rel_path": row.get::<String,_>("rel_path"),
        "title": row.get::<String,_>("title"),
        "byte_size": row.get::<i64,_>("byte_size"),
        "sha256": row.get::<String,_>("sha256"),
        "status": row.get::<String,_>("status"),
        "encoding": row.get::<Option<String>,_>("encoding"),
        "char_count": row.get::<Option<i64>,_>("char_count"),
        "error_code": row.get::<Option<String>,_>("error_code"),
        "candidates": candidates,
        "factory_replacement_count": replacement_count(row),
    }))
}
async fn value(tx: &mut crate::library::Tx<'_>, row: &SqliteRow) -> Result<Value> {
    let id: &str = row.get("id");
    let chapters =
        sqlx::query("SELECT idx,title FROM import_chapters WHERE import_id=? ORDER BY idx")
            .bind(id)
            .fetch_all(&mut **tx)
            .await
            .map_err(internal)?;
    let rows = sqlx::query(&format!(
        "SELECT {FILE_METADATA} FROM import_files WHERE import_id=? ORDER BY idx"
    ))
    .bind(id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let files: Vec<_> = rows.iter().map(file_value).collect::<Result<_>>()?;
    let mut counts = json!({"pending":0,"ready":0,"needs_encoding":0,"failed":0});
    for f in &files {
        let s = f["status"].as_str().unwrap();
        counts[s] = json!(counts[s].as_i64().unwrap() + 1);
    }
    Ok(
        json!({"id":id,"status":row.get::<String,_>("status"),"book_title":row.get::<Option<String>,_>("book_title"),"book_author":row.get::<String,_>("book_author"),"target_book_id":row.get::<Option<String>,_>("target_book_id"),"committed_book_id":row.get::<Option<String>,_>("committed_book_id"),"created_at_ms":row.get::<i64,_>("created_at_ms"),"chapters":chapters.iter().map(|c|json!({"idx":c.get::<i64,_>("idx"),"title":c.get::<String,_>("title")})).collect::<Vec<_>>(),"files":files,"counts":counts}),
    )
}
async fn create(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    StrictJson(input): StrictJson<Create>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let replay = Replay::new(&headers, "POST /imports", &input)?;
    if let Some(r) = replay.get(&mut tx, &user).await? {
        return Ok(r);
    }
    match (&input.book_title, &input.target_book_id) {
        (Some(name), None) => title(name)?,
        (None, Some(id)) => {
            owned_book(&mut tx, &user, id).await?;
        }
        _ => return Err(invalid()),
    }
    if input.book_author.chars().count() > 200
        || input.book_author.contains('\0')
        || input.chapters.is_empty()
        || input.chapters.len() > 3000
    {
        return Err(invalid());
    }
    let mut paths = HashSet::new();
    let mut count = 0i64;
    let mut size = 0i64;
    for c in &input.chapters {
        title(&c.title)?;
        for f in &c.files {
            title(&f.title)?;
            let parts: Vec<_> = f.rel_path.split('/').collect();
            if parts
                .iter()
                .any(|p| p.is_empty() || *p == "." || *p == "..")
                || f.rel_path.contains(['\\', '\0'])
                || f.rel_path.len() > 4096
                || !f.rel_path.to_lowercase().ends_with(".txt")
                || !paths.insert(&f.rel_path)
                || !(1..=5 * 1024 * 1024).contains(&f.byte_size)
                || f.sha256.len() != 64
                || !f
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(invalid());
            }
            count += 1;
            size += f.byte_size;
        }
    }
    if count == 0 || count > 3000 || size > 300 * 1024 * 1024 {
        return Err(fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "IMPORT_TOO_LARGE",
            "每次导入最多 3000 个文件，共 300 MiB",
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = auth::now_ms();
    sqlx::query("INSERT INTO imports(id,owner_id,target_book_id,book_title,book_author,status,file_count,total_bytes,created_at_ms,updated_at_ms)VALUES(?,?,?,?,?,'uploading',?,?,?,?)").bind(&id).bind(&user).bind(&input.target_book_id).bind(&input.book_title).bind(&input.book_author).bind(count).bind(size).bind(now).bind(now).execute(&mut *tx).await.map_err(internal)?;
    let mut idx = 0i64;
    for (ci, c) in input.chapters.iter().enumerate() {
        sqlx::query("INSERT INTO import_chapters(import_id,idx,title)VALUES(?,?,?)")
            .bind(&id)
            .bind(ci as i64)
            .bind(&c.title)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        for (position, f) in c.files.iter().enumerate() {
            sqlx::query("INSERT INTO import_files(import_id,idx,chapter_idx,position,rel_path,title,byte_size,sha256,status)VALUES(?,?,?,?,?,?,?,?,'pending')").bind(&id).bind(idx).bind(ci as i64).bind(position as i64).bind(&f.rel_path).bind(&f.title).bind(f.byte_size).bind(&f.sha256).execute(&mut *tx).await.map_err(internal)?;
            idx += 1;
        }
    }
    let row = owned(&mut tx, &user, &id).await?;
    let body = value(&mut tx, &row).await?;
    replay.save(&mut tx, &user, &body).await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(body)).into_response())
}
async fn detail(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let row = owned(&mut tx, &user, &id).await?;
    let body = value(&mut tx, &row).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(body).into_response())
}
async fn list(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    StrictQuery(query): StrictQuery<List>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, false).await?;
    let status = query.status.as_deref().unwrap_or("uploading");
    if !["uploading", "committed"].contains(&status) {
        return Err(invalid());
    }
    let page = crate::library::Page {
        cursor: query.cursor,
        limit: query.limit,
    };
    let limit = page.limit()?;
    let scope = format!("{user}:imports:{status}");
    let (time, id) = page.decode(&scope)?.unwrap_or((i64::MAX, String::new()));
    let rows=sqlx::query("SELECT * FROM imports WHERE owner_id=? AND status=? AND (created_at_ms<? OR (created_at_ms=? AND id<?)) ORDER BY created_at_ms DESC,id DESC LIMIT ?").bind(&user).bind(status).bind(time).bind(time).bind(id).bind(limit+1).fetch_all(&mut *tx).await.map_err(internal)?;
    let next = if rows.len() > limit as usize {
        let row = &rows[limit as usize - 1];
        Some(crate::library::cursor(
            &scope,
            row.get("created_at_ms"),
            row.get("id"),
        ))
    } else {
        None
    };
    let mut items = Vec::new();
    for row in rows.iter().take(limit as usize) {
        let counts = sqlx::query(
            "SELECT status,count(*) AS n FROM import_files WHERE import_id=? GROUP BY status",
        )
        .bind(row.get::<&str, _>("id"))
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let mut counted = json!({"pending":0,"ready":0,"needs_encoding":0,"failed":0});
        for c in counts {
            counted[c.get::<&str, _>("status")] = json!(c.get::<i64, _>("n"));
        }
        let v = json!({"id":row.get::<String,_>("id"),"status":row.get::<String,_>("status"),"book_title":row.get::<Option<String>,_>("book_title"),"book_author":row.get::<String,_>("book_author"),"target_book_id":row.get::<Option<String>,_>("target_book_id"),"committed_book_id":row.get::<Option<String>,_>("committed_book_id"),"created_at_ms":row.get::<i64,_>("created_at_ms"),"counts":counted});
        items.push(v);
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({"items":items,"next_cursor":next})).into_response())
}
async fn touch(tx: &mut crate::library::Tx<'_>, id: &str) -> Result<()> {
    sqlx::query("UPDATE imports SET updated_at_ms=max(updated_at_ms+1,?) WHERE id=?")
        .bind(auth::now_ms())
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    Ok(())
}
async fn set_text(
    tx: &mut crate::library::Tx<'_>,
    id: &str,
    idx: i64,
    bytes: &[u8],
    encoding: &str,
) -> Result<()> {
    // Decoder failures are persisted as per-file failures so skip_failed and
    // review can make progress without losing the original bytes.
    let (status, enc, text, count, replacements, error, candidates) =
        match decode::import_text(bytes, encoding) {
            Ok(decoded) => {
                let count = decoded.text.as_ref().map(|s| s.chars().count() as i64);
                (
                    if decoded.confident {
                        "ready"
                    } else {
                        "needs_encoding"
                    },
                    Some(decoded.encoding.as_str()),
                    decoded.text,
                    count,
                    decoded.factory_replacement_count as i64,
                    if decoded.confident {
                        None
                    } else {
                        Some("ENCODING_UNCERTAIN")
                    },
                    serde_json::to_string(&decoded.candidates).map_err(internal)?,
                )
            }
            Err(error) => (
                "failed",
                None,
                None,
                None,
                0,
                Some(error.code()),
                "[]".to_owned(),
            ),
        };
    sqlx::query(
        "UPDATE import_files SET requested_encoding=?,status=?,encoding=?,text=?,char_count=?,
         factory_replacement_count=?,error_code=?,candidates_json=? WHERE import_id=? AND idx=?",
    )
    .bind(encoding)
    .bind(status)
    .bind(enc)
    .bind(text)
    .bind(count)
    .bind(replacements)
    .bind(error)
    .bind(candidates)
    .bind(id)
    .bind(idx)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    touch(tx, id).await
}
fn validate_encoding(encoding: &str) -> Result<()> {
    if !["auto", "utf-8", "utf-16le", "utf-16be", "gb18030", "big5"].contains(&encoding) {
        return Err(invalid());
    }
    Ok(())
}
async fn upload(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path((id, idx)): Path<(String, i64)>,
    StrictQuery(query): StrictQuery<Encoding>,
    bytes: std::result::Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let row = owned(&mut tx, &user, &id).await?;
    uploading(&row)?;
    let file = file_row(&mut tx, &id, idx).await?;
    let bytes = bytes.map_err(|e| {
        fail(
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            },
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                "FILE_TOO_LARGE"
            } else {
                "INVALID_BODY"
            },
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                "TXT 文件不能超过 5 MiB"
            } else {
                "上传格式无效"
            },
        )
    })?;
    let encoding = query.encoding.as_deref().unwrap_or("auto");
    validate_encoding(encoding)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let hash = file.get::<String, _>("sha256");
    if bytes.len() as i64 != file.get::<i64, _>("byte_size")
        || digest != hash
        || headers
            .get("x-content-sha256")
            .and_then(|s| s.to_str().ok())
            != Some(hash.as_str())
    {
        sqlx::query("UPDATE import_files SET status='failed',error_code='CONTENT_MISMATCH' WHERE import_id=? AND idx=? AND status<>'ready'").bind(&id).bind(idx).execute(&mut *tx).await.map_err(internal)?;
        touch(&mut tx, &id).await?;
        tx.commit().await.map_err(internal)?;
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CONTENT_MISMATCH",
            "内容与选择的文件不一致",
        ));
    }
    if file.get::<String, _>("status") != "ready" {
        // Hold writer lock across rename and row update: expiry/deletion cannot
        // queue and unlink this manifest path concurrently.
        state
            .files
            .write_atomic(&raw_path(&id, idx), &bytes)
            .map_err(internal)?;
        set_text(&mut tx, &id, idx, &bytes, encoding).await?;
    }
    let body = file_value(&file_row(&mut tx, &id, idx).await?)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(body).into_response())
}
async fn redecode(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path((id, idx)): Path<(String, i64)>,
    StrictJson(query): StrictJson<Encoding>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let row = owned(&mut tx, &user, &id).await?;
    uploading(&row)?;
    file_row(&mut tx, &id, idx).await?;
    let encoding = query.encoding.as_deref().ok_or_else(invalid)?;
    validate_encoding(encoding)?;
    if encoding == "auto" {
        return Err(invalid());
    }
    let bytes = std::fs::read(state.files.resolve(&raw_path(&id, idx)).map_err(internal)?)
        .map_err(|_| {
            fail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "UPLOAD_REQUIRED",
                "请重新选择文件夹上传这个文件",
            )
        })?;
    set_text(&mut tx, &id, idx, &bytes, encoding).await?;
    let body = file_value(&file_row(&mut tx, &id, idx).await?)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(body).into_response())
}

/// 在提交事务中重新检查受影响的文件集。后到的上传或改变后的解码不能沿用先前确认。
async fn confirm_replacements(
    tx: &mut crate::library::Tx<'_>,
    id: &str,
    confirmed: &[Confirmation],
) -> Result<()> {
    let files = sqlx::query(&format!(
        "SELECT {FILE_METADATA} FROM import_files WHERE import_id=? AND status='ready'
         AND factory_replacement_count IS NOT 0 ORDER BY idx"
    ))
    .bind(id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let mut confirmations = confirmed.iter();
    for file in files {
        let idx = file.get::<i64, _>("idx");
        let count = replacement_count(&file);
        if count == 0 {
            continue;
        }
        let expected = Confirmation {
            idx,
            encoding: file.get("encoding"),
            count,
        };
        if confirmations.next() != Some(&expected) {
            return Err(confirmation_required());
        }
        if let Some(old) = file.get::<Option<&str>, _>("legacy_text") {
            let (clean, _) = crate::tts::factory::symbols::for_import(old);
            sqlx::query("UPDATE import_files SET text=?,factory_replacement_count=? WHERE import_id=? AND idx=?")
                .bind(clean.as_ref()).bind(count as i64).bind(id).bind(idx)
                .execute(&mut **tx).await.map_err(internal)?;
        }
    }
    if confirmations.next().is_some() {
        return Err(confirmation_required());
    }
    Ok(())
}

async fn commit_chapter_sections(
    tx: &mut crate::library::Tx<'_>,
    user: &str,
    import_id: &str,
    chapter_idx: i64,
    chapter_id: &str,
) -> Result<()> {
    let files = sqlx::query(
        "SELECT idx,text FROM import_files
         WHERE import_id=? AND chapter_idx=? AND status='ready' ORDER BY position",
    )
    .bind(import_id)
    .bind(chapter_idx)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    let count = files.len() as i64;
    if count == 0 {
        return Ok(());
    }

    let sections: Vec<_> = files
        .into_iter()
        .map(|file| {
            let text: &str = file.get("text");
            json!({
                "file_idx": file.get::<i64, _>("idx"),
                "section_id": uuid::Uuid::new_v4().to_string(),
                "revision_id": uuid::Uuid::new_v4().to_string(),
                "sha256": format!("{:x}", Sha256::digest(text.as_bytes())),
            })
        })
        .collect();
    let sections = serde_json::to_string(&sections).map_err(internal)?;
    let now = auth::now_ms();

    // Chapter creation and both inserts share the import's writer transaction.
    // The array index gives contiguous positions even when some files were skipped.
    sqlx::query(
        "INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms)
         SELECT item.value->>'section_id', ?, f.title, item.key, item.value->>'revision_id', ?, ?
         FROM json_each(?) item CROSS JOIN import_files f
         WHERE f.import_id=? AND f.idx=item.value->>'file_idx'",
    )
    .bind(chapter_id)
    .bind(now)
    .bind(now)
    .bind(&sections)
    .bind(import_id)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "INSERT INTO section_revisions(id,section_id,number,text,char_count,sha256,origin,
                                       source_name,source_encoding,created_by,created_at_ms)
         SELECT item.value->>'revision_id', item.value->>'section_id', 1, f.text, f.char_count,
                item.value->>'sha256', 'import_txt', f.rel_path, f.encoding, ?, ?
         FROM json_each(?) item CROSS JOIN import_files f
         WHERE f.import_id=? AND f.idx=item.value->>'file_idx'",
    )
    .bind(user)
    .bind(now)
    .bind(&sections)
    .bind(import_id)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        "UPDATE chapters SET version=version+?,updated_at_ms=max(updated_at_ms+?,?) WHERE id=?",
    )
    .bind(count)
    .bind(count)
    .bind(now)
    .bind(chapter_id)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

async fn commit(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    StrictJson(input): StrictJson<Commit>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let row = owned(&mut tx, &user, &id).await?;
    let replay = Replay::new(&headers, &format!("POST /imports/{id}/commit"), &input)?;
    // A committed import is itself the long-lived duplicate guard after the
    // baseline replay table expires. Always recheck access before returning it.
    if let Some(book) = row.get::<Option<String>, _>("committed_book_id") {
        let body = book_view(&mut tx, &user, &book).await?;
        if let Some(r) = replay.get(&mut tx, &user).await? {
            return Ok(r);
        }
        replay.save(&mut tx, &user, &body).await?;
        let v = body["version"].as_i64().unwrap();
        tx.commit().await.map_err(internal)?;
        return Ok(response(StatusCode::CREATED, body, v));
    }
    if let Some(r) = replay.get(&mut tx, &user).await? {
        return Ok(r);
    }
    let incomplete: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM import_files WHERE import_id=? AND status<>'ready'",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if incomplete > 0 && !input.skip_failed {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "IMPORT_INCOMPLETE",
            "还有文件没有就绪",
        ));
    }
    confirm_replacements(&mut tx, &id, &input.confirmed_factory_replacements).await?;
    let target = row.get::<Option<String>, _>("target_book_id");
    let book = if let Some(ref book) = target {
        let v = owned_book(&mut tx, &user, book).await?;
        if input.target_book_version != Some(v) {
            return Err(fail(
                StatusCode::PRECONDITION_FAILED,
                "VERSION_MISMATCH",
                "目录已更新，请刷新后重试",
            ));
        }
        book.clone()
    } else {
        book(
            &mut tx,
            &user,
            row.get("book_title"),
            row.get("book_author"),
        )
        .await?
    };
    let chapters =
        sqlx::query("SELECT idx,title FROM import_chapters WHERE import_id=? ORDER BY idx")
            .bind(&id)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
    for c in chapters {
        let chapter = chapter(&mut tx, &book, c.get("title")).await?;
        commit_chapter_sections(&mut tx, &user, &id, c.get("idx"), &chapter).await?;
    }
    if target.is_some() {
        bump_book(&mut tx, &book).await?;
    }
    sqlx::query(
        "UPDATE imports SET status='committed',committed_book_id=?,updated_at_ms=? WHERE id=?",
    )
    .bind(&book)
    .bind(auth::now_ms())
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    // Candidate previews also contain source text and are no longer needed.
    sqlx::query("UPDATE import_files SET text=NULL,candidates_json=NULL WHERE import_id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let body = book_view(&mut tx, &user, &book).await?;
    let v = body["version"].as_i64().unwrap();
    replay.save(&mut tx, &user, &body).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, body, v))
}
async fn remove(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    let (mut tx, user) = begin(&state, &headers, true).await?;
    owned(&mut tx, &user, &id).await?;
    sqlx::query("DELETE FROM imports WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
