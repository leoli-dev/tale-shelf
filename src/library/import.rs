//! JSON、TXT 和文件夹导入共用的事务式创建逻辑。
use super::*;
use sqlx::Row;

/// 生成预览和统计数量前只规范化一次。修改版本、
/// 恢复版本和读取书库已有内容都不经过这条导入路径。
pub(crate) fn prepare_text(raw: &str) -> Result<(String, usize)> {
    let text = revisions::normalize(raw)?;
    Ok(match crate::tts::factory::symbols::for_import(&text) {
        (std::borrow::Cow::Borrowed(_), _) => (text, 0),
        (std::borrow::Cow::Owned(clean), count) => (clean, count),
    })
}

pub(crate) fn confirmation_required() -> ApiError {
    fail(
        StatusCode::UNPROCESSABLE_ENTITY,
        "IMPORT_REPLACEMENTS_UNCONFIRMED",
        "请重新核对正文中需要替换的符号，确认后再导入。",
    )
}
pub(crate) async fn book(tx: &mut Tx<'_>, user: &str, name: &str, author: &str) -> Result<String> {
    title(name)?;
    if author.chars().count() > 200 || author.contains('\0') {
        return Err(invalid());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = auth::now_ms();
    sqlx::query("INSERT INTO books(id,owner_id,title,author,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?)").bind(&id).bind(user).bind(name).bind(author).bind(now).bind(now).execute(&mut **tx).await.map_err(internal)?;
    Ok(id)
}
pub(crate) async fn chapter(tx: &mut Tx<'_>, book: &str, name: &str) -> Result<String> {
    title(name)?;
    let position: i64 = sqlx::query_scalar("SELECT count(*) FROM chapters WHERE book_id=?")
        .bind(book)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = auth::now_ms();
    sqlx::query("INSERT INTO chapters(id,book_id,title,position,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?)").bind(&id).bind(book).bind(name).bind(position).bind(now).bind(now).execute(&mut **tx).await.map_err(internal)?;
    Ok(id)
}
pub(crate) struct Section<'a> {
    pub title: &'a str,
    pub text: &'a str,
    pub position: Option<i64>,
    pub source: Option<(&'a str, &'a str)>,
}
pub(crate) async fn section(
    tx: &mut Tx<'_>,
    user: &str,
    chapter: &str,
    input: Section<'_>,
) -> Result<(String, i64)> {
    title(input.title)?;
    // Both JSON and TXT callers have already prepared and confirmed the text.
    // In particular, do not strip another leading BOM here.
    // Append uses the parent's unique position index and never shifts siblings.
    // Explicit insertion keeps the shared permutation/reposition behavior.
    let mut ids = if input.position.is_some() {
        Some(ordering::ids(tx, ordering::Parent::Chapter(chapter)).await?)
    } else {
        None
    };
    let id = uuid::Uuid::new_v4().to_string();
    let rev = uuid::Uuid::new_v4().to_string();
    let end = if let Some(ref ids) = ids {
        ids.len() as i64
    } else {
        sqlx::query_scalar("SELECT coalesce(max(position)+1,0) FROM sections WHERE chapter_id=?")
            .bind(chapter)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?
    };
    if let Some(ref mut ids) = ids {
        ordering::insert(ids, id.clone(), input.position)?;
    }
    let now = auth::now_ms();
    sqlx::query("INSERT INTO sections(id,chapter_id,title,position,current_revision_id,created_at_ms,updated_at_ms) VALUES(?,?,?,?,?,?,?)").bind(&id).bind(chapter).bind(input.title).bind(end).bind(&rev).bind(now).bind(now).execute(&mut **tx).await.map_err(internal)?;
    revisions::insert(
        tx,
        revisions::NewRevision {
            id: &rev,
            section: &id,
            number: 1,
            text: input.text,
            origin: if input.source.is_some() {
                "import_txt"
            } else {
                "paste"
            },
            restored: None,
            user,
        },
    )
    .await?;
    if let Some((name, encoding)) = input.source {
        sqlx::query("UPDATE section_revisions SET source_name=?,source_encoding=? WHERE id=?")
            .bind(name)
            .bind(encoding)
            .bind(&rev)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
    }
    if let Some(ids) = ids {
        ordering::reposition(tx, ordering::Parent::Chapter(chapter), &ids).await?;
    }
    let v = ordering::bump(tx, ordering::Parent::Chapter(chapter)).await?;
    Ok((id, v))
}
pub(crate) async fn owned_book(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<i64> {
    Ok(access::book_for_owner(tx, user, id, false)
        .await?
        .get("version"))
}
pub(crate) async fn owned_chapter(tx: &mut Tx<'_>, user: &str, id: &str) -> Result<i64> {
    Ok(access::chapter_for_owner(tx, user, id)
        .await?
        .get("version"))
}
pub(crate) use super::views::{book as book_view, section as section_view};
pub(crate) async fn bump_book(tx: &mut Tx<'_>, id: &str) -> Result<i64> {
    ordering::bump(tx, ordering::Parent::Book(id)).await
}
pub(crate) use super::{begin, fail, internal, invalid, missing, precondition, response, title};
