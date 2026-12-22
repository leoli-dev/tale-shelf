use super::*;
use crate::{
    admin::users::{require_admin, require_admin_in},
    auth::AuthState,
    http::{ApiError, RequestId, StrictJson},
};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
fn error(message: &str) -> ApiError {
    if message == "stt key unavailable" {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "KEYRING_UNAVAILABLE",
            "密钥存储暂时不可用",
            RequestId,
        )
    } else {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            "请检查语音识别地址、模型和密钥设置",
            RequestId,
        )
    }
}
fn internal(_: sqlx::Error) -> ApiError {
    ApiError::internal(RequestId)
}
fn condition(h: &HeaderMap, version: i64) -> std::result::Result<(), ApiError> {
    crate::tts::routes::condition(h, version)
}
fn response(v: View) -> Response {
    ([(header::ETAG, format!("\"{}\"", v.version))], Json(v)).into_response()
}
async fn read(State(s): State<AuthState>, h: HeaderMap) -> std::result::Result<Response, ApiError> {
    require_admin(&s, &h, RequestId, false).await?;
    let mut c = s.pool.acquire().await.map_err(internal)?;
    Ok(response(Config::load(&mut c).await.map_err(internal)?.view))
}
async fn save(
    State(s): State<AuthState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Edit>,
) -> std::result::Result<Response, ApiError> {
    require_admin(&s, &h, RequestId, true).await?;
    let mut tx = s
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    require_admin_in(&mut tx, &h, RequestId, true).await?;
    let old = Config::load(&mut tx).await.map_err(internal)?;
    condition(&h, old.view.version)?;
    let next = input.apply(&old).map_err(error)?;
    let v = &next.view;
    sqlx::query("UPDATE stt_settings SET generation_quality=?,enabled=?,endpoint_url=?,model=?,secret_envelope=?,segment_max_seconds=?,timeout_seconds=?,health_status='unknown',connectivity_status='unknown',auth_failed_at_ms=NULL,last_checked_at_ms=NULL,last_latency_ms=NULL,last_observation_id=NULL,last_successful_test_at_ms=NULL,last_test_at_ms=NULL,last_test_result=NULL,version=version+1,updated_at_ms=? WHERE singleton=1")
  .bind(v.generation_quality).bind(v.enabled).bind(&v.endpoint_url).bind(&v.model).bind(&next.envelope).bind(v.segment_max_seconds).bind(v.timeout_seconds).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    // Fence in-flight work, including an old request which completes after this save.
    sqlx::query("UPDATE rendition_alignments SET status='queued',generation=generation+1,lease_owner=NULL,lease_expires_at_ms=NULL,next_attempt_at_ms=0,suspend_count=0,last_error=NULL,attempts=CASE WHEN status='running' THEN max(0,attempts-1) ELSE attempts END WHERE status IN ('queued','running')").execute(&mut *tx).await.map_err(internal)?;
    let view = Config::load(&mut tx).await.map_err(internal)?.view;
    tx.commit().await.map_err(internal)?;
    Ok(response(view))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    #[serde(default, deserialize_with = "non_null")]
    draft: Option<Edit>,
}
async fn test(
    State(s): State<AuthState>,
    h: HeaderMap,
    StrictJson(input): StrictJson<Test>,
) -> std::result::Result<Json<serde_json::Value>, ApiError> {
    require_admin(&s, &h, RequestId, true).await?;
    let mut c = s.pool.acquire().await.map_err(internal)?;
    let old = Config::load(&mut c).await.map_err(internal)?;
    drop(c);
    condition(&h, old.view.version)?;
    let version = old.view.version;
    let saved = input.draft.is_none();
    let config = if let Some(draft) = input.draft {
        draft.apply(&old).map_err(error)?
    } else {
        old
    };
    endpoint(&config.view.endpoint_url).map_err(error)?;
    let started = crate::auth::now_ms();
    let timer = std::time::Instant::now();
    let wav = std::fs::read("/usr/share/taleshelf/stt-probe.wav")
        .map_err(|_| ApiError::internal(RequestId))?;
    if wav.len() > 512 * 1024 {
        return Err(ApiError::internal(RequestId));
    }
    let duration = openai::pcm_duration(&wav).map_err(|_| ApiError::internal(RequestId))?;
    if duration > 6. {
        return Err(ApiError::internal(RequestId));
    }
    // Reserve an ordering slot before network I/O, even for same-ms requests.
    let serial: Option<i64> = if saved {
        let mut tx = s
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(internal)?;
        require_admin_in(&mut tx, &h, RequestId, true).await?;
        let serial=sqlx::query_scalar("UPDATE stt_settings SET probe_serial=probe_serial+1 WHERE singleton=1 AND version=? RETURNING probe_serial").bind(version).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(||ApiError::new(StatusCode::PRECONDITION_FAILED,"VERSION_MISMATCH","配置已变更",RequestId))?;
        tx.commit().await.map_err(internal)?;
        Some(serial)
    } else {
        None
    };
    let engine = OpenAiCompatibleTimestamper::new(config);
    let mut matched_anchors = 0;
    let result = engine.request(wav, "zh", duration).await.and_then(|v| {
        let alignment = crate::audio::align::align_cancellable_with_evidence(
            PROBE_TEXT,
            &v,
            None,
            duration,
            crate::audio::align::Limits::default(),
            || false,
        );
        matched_anchors = alignment.matched_anchors;
        if matched_anchors == 0 {
            Err("unmatched stt response")
        } else {
            Ok(v)
        }
    });
    use crate::audio::speech::SpeechTimestamper;
    let observation = engine.observation();
    let started = observation.map_or(started, |o| o.started_at_ms);
    let latency = observation.map_or_else(
        || timer.elapsed().as_millis().min(i64::MAX as u128) as i64,
        |o| o.latency_ms,
    );
    if matches!(&result, Err("stt key unavailable")) {
        return Err(error("stt key unavailable"));
    }
    let status = match &result {
        Ok(_) => "ok",
        Err("stt offline") => "offline",
        Err("stt auth failed") => "auth_failed",
        Err(_) => "error",
    };
    // A slow probe cannot overwrite a newer configuration or newer observation.
    let mut tx = s
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(internal)?;
    require_admin_in(&mut tx, &h, RequestId, true).await?;
    let current = Config::load(&mut tx).await.map_err(internal)?;
    condition(&h, current.view.version)?;
    let observation_id = uuid::Uuid::new_v4().to_string();
    if let Some(serial) = serial {
        let outcome = if matches!(result, Err("stt timeout")) {
            "timeout"
        } else {
            status
        };
        record_probe(&mut tx, version, serial, started, outcome).await?;
        let applied = observe_with_id(
            &mut tx,
            version,
            started,
            status,
            latency,
            true,
            &observation_id,
        )
        .await
        .map_err(internal)?;
        if applied && status == "ok" {
            sqlx::query("UPDATE rendition_alignments SET next_attempt_at_ms=0,suspend_count=0 WHERE status='queued' AND stt_version=?").bind(version).execute(&mut *tx).await.map_err(internal)?;
        }
    }
    tx.commit().await.map_err(internal)?;
    let message = match status {
        "ok" => "识别测试通过，时间锚点已返回。",
        "offline" => "暂时无法连接外部识别节点。",
        "auth_failed" => "外部识别服务拒绝了当前密钥，请在编辑配置中更新 API 密钥。",
        _ => "识别测试未通过，请检查接口与模型设置。",
    };
    Ok(Json(
        serde_json::json!({"ok":result.is_ok(),"status":status,"latency_ms":latency,"token_count":result.ok().map(|v|v.len()),"matched_anchor_count":matched_anchors,"sample_duration_ms":(duration*1000.).round() as i64,"observation_id":if saved {Some(observation_id)} else {None},"message":message}),
    ))
}
async fn record_probe(
    c: &mut sqlx::SqliteConnection,
    version: i64,
    serial: i64,
    started: i64,
    outcome: &str,
) -> std::result::Result<(), ApiError> {
    let recorded=sqlx::query("UPDATE stt_settings SET last_test_at_ms=?,last_test_result=? WHERE singleton=1 AND version=? AND probe_serial=?").bind(started).bind(outcome).bind(version).bind(serial).execute(c).await.map_err(internal)?;
    if recorded.rows_affected() != 1 {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "VERSION_MISMATCH",
            "已有更新的识别测试",
            RequestId,
        ));
    }
    Ok(())
}

pub fn routes(s: AuthState) -> Router {
    Router::new()
        .route("/api/v1/admin/stt", get(read).put(save))
        .route("/api/v1/admin/stt/test", post(test))
        .with_state(s)
}

/// 在同一事务内用当前密钥重新封装服务端所有凭据。操作成功且相关旧备份过期前，必须保留旧密钥。
pub async fn rewrap(
    pool: &sqlx::SqlitePool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let ring = ring()?;
    rewrap_with_ring(pool, &ring).await
}
pub(super) async fn rewrap_with_ring(
    pool: &sqlx::SqlitePool,
    ring: &MasterKeyRing,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let providers = sqlx::query(
        "SELECT id,kind,secret_envelope FROM tts_providers WHERE secret_envelope IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    for r in providers {
        let id: String = r.get("id");
        let kind: String = r.get("kind");
        let bytes: Vec<u8> = r.get("secret_envelope");
        let uuid = uuid::Uuid::parse_str(&id)?;
        let secret = secrets::decrypt(ring, uuid, &kind, &bytes)?;
        let encrypted = secrets::encrypt(ring, uuid, &kind, &secret)?;
        sqlx::query("UPDATE tts_providers SET secret_envelope=? WHERE id=?")
            .bind(encrypted)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    crate::tts::reading_ai::rewrap(&mut tx, ring).await?;
    let stt = Config::load(&mut tx).await?;
    if let Some(bytes) = stt.envelope {
        let id = uuid::Uuid::parse_str(ID)?;
        let secret = secrets::decrypt(ring, id, "stt", &bytes)?;
        let encrypted = secrets::encrypt(ring, id, "stt", &secret)?;
        sqlx::query("UPDATE stt_settings SET secret_envelope=? WHERE singleton=1")
            .bind(encrypted)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn saved_test_fences_older_response_and_previous_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        crate::db::migrate(&path).await.unwrap();
        let pool = crate::db::open_checked(&path).await.unwrap();
        let mut c = pool.acquire().await.unwrap();
        sqlx::query("UPDATE stt_settings SET probe_serial=2")
            .execute(&mut *c)
            .await
            .unwrap();
        assert!(record_probe(&mut c, 1, 2, 50, "timeout").await.is_ok());
        assert!(record_probe(&mut c, 1, 1, 50, "ok").await.is_err());
        assert!(record_probe(&mut c, 0, 2, 51, "ok").await.is_err());
        let view = Config::load(&mut c).await.unwrap().view;
        assert_eq!(view.last_test_result.as_deref(), Some("timeout"));
        assert_eq!(view.last_test_at_ms, Some(50));
    }
}
