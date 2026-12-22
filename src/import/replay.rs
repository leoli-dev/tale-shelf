use super::*;
use crate::http::RequestId;
use axum::{
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
pub(super) struct Replay {
    key: String,
    body: Vec<u8>,
}
impl Replay {
    pub fn new(headers: &HeaderMap, scope: &str, input: &impl serde::Serialize) -> Result<Self> {
        let key = headers
            .get("idempotency-key")
            .and_then(|s| s.to_str().ok())
            .ok_or_else(invalid)?
            .to_owned();
        let body = serde_json::to_vec(&(scope, input)).map_err(internal)?;
        Ok(Self { key, body })
    }
    pub async fn get(
        &self,
        tx: &mut crate::library::Tx<'_>,
        user: &str,
    ) -> Result<Option<Response>> {
        Ok(
            crate::http::replay(tx, user, &self.key, &self.body, RequestId)
                .await?
                .map(|(status, body)| {
                    let value: Value = serde_json::from_str(&body).expect("stored response JSON");
                    if let Some(v) = value.get("version").and_then(Value::as_i64) {
                        response(StatusCode::from_u16(status).unwrap(), value, v)
                    } else {
                        (StatusCode::from_u16(status).unwrap(), Json(value)).into_response()
                    }
                }),
        )
    }
    pub async fn save(
        &self,
        tx: &mut crate::library::Tx<'_>,
        user: &str,
        value: &Value,
    ) -> Result<()> {
        sqlx::query("INSERT INTO idempotency_keys(user_id,key,request_sha256,response_status,response_body,created_at_ms)VALUES(?,?,?,201,?,?)").bind(user).bind(&self.key).bind(format!("{:x}",Sha256::digest(&self.body))).bind(value.to_string()).bind(crate::auth::now_ms()).execute(&mut **tx).await.map_err(internal)?;
        Ok(())
    }
}
