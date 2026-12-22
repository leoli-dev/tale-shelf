use super::*;
use std::collections::HashSet;
#[derive(Clone, Copy)]
pub(super) enum Parent<'a> {
    Book(&'a str),
    Chapter(&'a str),
}
impl Parent<'_> {
    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::Book(_) => ("chapters", "book_id"),
            Self::Chapter(_) => ("sections", "chapter_id"),
        }
    }
    fn id(self) -> String {
        match self {
            Self::Book(s) | Self::Chapter(s) => s.to_owned(),
        }
    }
}
pub(super) async fn ids(tx: &mut Tx<'_>, parent: Parent<'_>) -> Result<Vec<String>> {
    let (t, p) = parent.parts();
    sqlx::query_scalar(&format!("SELECT id FROM {t} WHERE {p}=? ORDER BY position"))
        .bind(parent.id())
        .fetch_all(&mut **tx)
        .await
        .map_err(internal)
}
pub(super) fn permutation(current: &[String], ordered: &[String]) -> Result<()> {
    let a: HashSet<_> = current.iter().collect();
    let b: HashSet<_> = ordered.iter().collect();
    if current.len() != ordered.len() || a != b || b.len() != ordered.len() {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ORDER_MISMATCH",
            "顺序必须包含全部项目且不能重复",
        ));
    }
    Ok(())
}
pub(super) fn insert(ids: &mut Vec<String>, id: String, position: Option<i64>) -> Result<()> {
    let p = position.unwrap_or(ids.len() as i64);
    if p < 0 || p > ids.len() as i64 {
        return Err(invalid());
    }
    ids.insert(p as usize, id);
    Ok(())
}
pub(super) async fn reposition(
    tx: &mut Tx<'_>,
    parent: Parent<'_>,
    ordered: &[String],
) -> Result<()> {
    let (t, p) = parent.parts();
    // Shift beyond the existing maximum, including libraries larger than one million.
    let offset: i64 = sqlx::query_scalar(&format!(
        "SELECT coalesce(max(position),0)+1000000 FROM {t} WHERE {p}=?"
    ))
    .bind(parent.id())
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    sqlx::query(&format!("UPDATE {t} SET position=position+? WHERE {p}=?"))
        .bind(offset)
        .bind(parent.id())
        .execute(&mut **tx)
        .await
        .map_err(internal)?;
    for (position, id) in ordered.iter().enumerate() {
        sqlx::query(&format!("UPDATE {t} SET position=? WHERE id=? AND {p}=?"))
            .bind(position as i64)
            .bind(id)
            .bind(parent.id())
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
    }
    Ok(())
}
pub(super) async fn bump(tx: &mut Tx<'_>, parent: Parent<'_>) -> Result<i64> {
    let t = match parent {
        Parent::Book(_) => "books",
        Parent::Chapter(_) => "chapters",
    };
    sqlx::query_scalar(&format!("UPDATE {t} SET version=version+1,updated_at_ms=max(updated_at_ms+1,?) WHERE id=? RETURNING version")).bind(auth::now_ms()).bind(parent.id()).fetch_one(&mut **tx).await.map_err(internal)
}
