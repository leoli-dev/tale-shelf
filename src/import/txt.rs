use super::*;
use axum::{
    extract::{FromRequest, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json,
};
use std::collections::HashSet;
pub(crate) fn routes() -> Router<LibraryState> {
    Router::new().route("/api/v1/imports/decode-preview", post(preview))
}
pub(crate) struct Upload {
    pub bytes: Vec<u8>,
    pub name: String,
    pub title: Option<String>,
    pub encoding: String,
    pub position: Option<i64>,
    pub confirmed_factory_replacements: usize,
}
async fn parse(req: Request, state: &LibraryState, creation: bool) -> Result<Upload> {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, decode::IMPORT_MAX_BYTES + 64 * 1024)
        .await
        .map_err(|_| {
            fail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "上传内容过大",
            )
        })?;
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    let crate::http::StrictMultipart(mut multipart) =
        crate::http::StrictMultipart::from_request(req, state).await?;
    let mut seen = HashSet::new();
    let mut data = None;
    let mut name = String::new();
    let mut title = None;
    let mut encoding = "auto".to_owned();
    let mut position = None;
    let mut confirmed_factory_replacements = 0;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "INVALID_MULTIPART", "上传格式无效"))?
    {
        let key = field.name().unwrap_or("").to_owned();
        if !creation && !["file", "encoding"].contains(&key.as_str()) {
            return Err(invalid());
        }
        if !seen.insert(key.clone()) {
            return Err(invalid());
        }
        match key.as_str() {
            "file" => {
                name = field.file_name().ok_or_else(invalid)?.to_owned();
                if name.len() > 4096
                    || !name.to_lowercase().ends_with(".txt")
                    || name.contains(['/', '\\', '\0'])
                {
                    return Err(invalid());
                }
                let bytes = field.bytes().await.map_err(|error| {
                    fail(
                        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                            StatusCode::PAYLOAD_TOO_LARGE
                        } else {
                            StatusCode::BAD_REQUEST
                        },
                        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                            "FILE_TOO_LARGE"
                        } else {
                            "INVALID_MULTIPART"
                        },
                        "上传格式无效",
                    )
                })?;
                if bytes.len() > decode::IMPORT_MAX_BYTES {
                    return Err(fail(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "FILE_TOO_LARGE",
                        "TXT 文件不能超过 5 MiB",
                    ));
                }
                data = Some(bytes.to_vec());
            }
            "title" => {
                title = Some(field.text().await.map_err(|_| {
                    fail(StatusCode::BAD_REQUEST, "INVALID_MULTIPART", "上传格式无效")
                })?)
            }
            "encoding" => {
                encoding = field.text().await.map_err(|_| {
                    fail(StatusCode::BAD_REQUEST, "INVALID_MULTIPART", "上传格式无效")
                })?
            }
            "confirmed_factory_replacements" => {
                confirmed_factory_replacements = field
                    .text()
                    .await
                    .map_err(|_| invalid())?
                    .parse()
                    .map_err(|_| invalid())?;
            }
            "position" => {
                position = Some(
                    field
                        .text()
                        .await
                        .map_err(|_| {
                            fail(StatusCode::BAD_REQUEST, "INVALID_MULTIPART", "上传格式无效")
                        })?
                        .parse()
                        .map_err(|_| invalid())?,
                )
            }
            _ => return Err(invalid()),
        }
    }
    Ok(Upload {
        bytes: data.ok_or_else(invalid)?,
        name,
        title,
        encoding,
        position,
        confirmed_factory_replacements,
    })
}
async fn preview(
    State(state): State<LibraryState>,
    headers: HeaderMap,
    req: Request,
) -> Result<Response> {
    let (tx, _) = begin(&state, &headers, true).await?;
    tx.commit().await.map_err(internal)?;
    let upload = parse(req, &state, false).await?;
    Ok(Json(decode::import_text(&upload.bytes, &upload.encoding)?).into_response())
}
pub(crate) async fn create(
    state: LibraryState,
    headers: HeaderMap,
    chapter: String,
    req: Request,
) -> Result<Response> {
    // Reject invalid credentials, visibility and preconditions before consuming
    // the upload, then release the transaction/connection during body IO.
    {
        let (mut tx, user) = begin(&state, &headers, true).await?;
        let v = owned_chapter(&mut tx, &user, &chapter).await?;
        precondition(&headers, v)?;
        tx.commit().await.map_err(internal)?;
    }
    let input = parse(req, &state, true).await?;
    let decoded = decode::import_text(&input.bytes, &input.encoding)?;
    let Some(text) = decoded.text else {
        return Err(fail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ENCODING_UNCERTAIN",
            "请选择读起来正常的编码",
        )
        .with_candidates(serde_json::to_value(decoded.candidates).map_err(internal)?));
    };
    if decoded.factory_replacement_count != input.confirmed_factory_replacements {
        return Err(confirmation_required());
    }
    let title = input
        .title
        .as_deref()
        .unwrap_or(&input.name[..input.name.len() - 4]);
    // Session, authorization and chapter version can change while bytes arrive
    // or decoding runs. Recheck all three in the final writer transaction.
    let (mut tx, user) = begin(&state, &headers, true).await?;
    let v = owned_chapter(&mut tx, &user, &chapter).await?;
    precondition(&headers, v)?;
    let (id, v) = section(
        &mut tx,
        &user,
        &chapter,
        crate::library::import::Section {
            title,
            text: &text,
            position: input.position,
            source: Some((&input.name, decoded.encoding.as_str())),
        },
    )
    .await?;
    let value = section_view(&mut tx, &user, &id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response(StatusCode::CREATED, value, v))
}
