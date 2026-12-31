use crate::http::RequestId;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
#[derive(Debug, Default)]
struct ErrorExtra {
    current_revision_id: Option<String>,
    batch_id: Option<String>,
    diagnostic: Option<serde_json::Value>,
}
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    candidates: Option<Box<serde_json::Value>>,
    field_errors: Option<Vec<crate::tts::schema::FieldError>>,
    job_id: Option<Box<serde_json::Value>>,
    affected_jobs: Option<i64>,
    extra: Option<Box<ErrorExtra>>,
}
impl ApiError {
    pub(crate) fn code(&self) -> &'static str {
        self.code
    }
    pub(crate) fn message(&self) -> &'static str {
        self.message
    }
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }
    pub(crate) fn new(
        status: StatusCode,
        code: &'static str,
        message: &'static str,
        _: RequestId,
    ) -> Self {
        Self {
            status,
            code,
            message,
            candidates: None,
            field_errors: None,
            job_id: None,
            affected_jobs: None,
            extra: None,
        }
    }
    pub(crate) fn with_current_revision(mut self, revision: String) -> Self {
        self.extra
            .get_or_insert_with(Default::default)
            .current_revision_id = Some(revision);
        self
    }
    pub(crate) fn with_job_id(mut self, job: String) -> Self {
        self.job_id = Some(Box::new(serde_json::json!(job)));
        self
    }
    pub(crate) fn with_batch_id(mut self, batch: String) -> Self {
        self.extra.get_or_insert_with(Default::default).batch_id = Some(batch);
        self
    }
    pub(crate) fn with_affected_jobs(mut self, count: i64) -> Self {
        self.affected_jobs = Some(count);
        self
    }
    pub(crate) fn with_candidates(mut self, candidates: serde_json::Value) -> Self {
        self.candidates = Some(Box::new(candidates));
        self
    }
    pub(crate) fn with_field_errors(
        mut self,
        mut errors: Vec<crate::tts::schema::FieldError>,
    ) -> Self {
        errors.truncate(32);
        self.field_errors = Some(errors);
        self
    }
    pub(crate) fn with_diagnostic(mut self, diagnostic: serde_json::Value) -> Self {
        self.extra.get_or_insert_with(Default::default).diagnostic = Some(diagnostic);
        self
    }
    pub(crate) fn internal(id: RequestId) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "服务器错误",
            id,
        )
    }
    pub(crate) fn invalid_origin(id: RequestId) -> Self {
        Self::new(StatusCode::FORBIDDEN, "ORIGIN_INVALID", "请求来源无效", id)
    }
    pub(crate) fn into_status_body(self) -> (StatusCode, String) {
        let status = self.status;
        (status, self.body_value().to_string())
    }
    fn body_value(self) -> serde_json::Value {
        let mut value = serde_json::json!({"error":{"code":self.code,"message":self.message}});
        if let Some(job) = self.job_id {
            value["error"]["job_id"] = serde_json::json!(job);
        }
        if let Some(count) = self.affected_jobs {
            value["error"]["affected_jobs"] = serde_json::json!(count);
        }
        if let Some(candidates) = self.candidates {
            value["error"]["candidates"] = *candidates;
        }
        if let Some(fields) = self.field_errors {
            value["error"]["field_errors"] = serde_json::json!(fields);
        }
        if let Some(extra) = self.extra {
            if let Some(revision) = extra.current_revision_id {
                value["error"]["current_revision_id"] = serde_json::json!(revision);
            }
            if let Some(batch) = extra.batch_id {
                value["error"]["batch_id"] = serde_json::json!(batch);
            }
            if let Some(diagnostic) = extra.diagnostic {
                value["error"]["diagnostic"] = diagnostic;
            }
        }
        value
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status;
        (status, Json(self.body_value())).into_response()
    }
}
