use crate::{
    auth::AuthState,
    http::ApiError,
    library::{internal, response},
};
use axum::{extract::State, http::StatusCode, response::Response, routing::get, Router};
use serde::{Deserialize, Serialize};

const MAX_VERSION: i64 = 9_007_199_254_740_991;
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", try_from = "String")]
pub(crate) enum Style {
    ReadingRoom,
    OrbitGlass,
}
impl TryFrom<String> for Style {
    type Error = &'static str;
    fn try_from(name: String) -> Result<Self, Self::Error> {
        match name.as_str() {
            "reading-room" => Ok(Self::ReadingRoom),
            "orbit-glass" => Ok(Self::OrbitGlass),
            _ => Err("unknown style"),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteAppearance {
    style: Style,
    version: i64,
}

async fn load(conn: &mut sqlx::SqliteConnection) -> Result<SiteAppearance, ApiError> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT value_json FROM system_settings WHERE key='site_appearance'")
            .fetch_optional(conn)
            .await
            .map_err(internal)?;
    // An invalid legacy setting must never prevent sign-in or preference recovery.
    Ok(raw
        .filter(|s| s.trim_start().starts_with('{'))
        .and_then(|s| serde_json::from_str::<SiteAppearance>(&s).ok())
        .filter(|value| (1..=MAX_VERSION).contains(&value.version))
        .unwrap_or(SiteAppearance {
            style: Style::ReadingRoom,
            version: 0,
        }))
}

pub(crate) async fn legacy_style(conn: &mut sqlx::SqliteConnection) -> Result<Style, ApiError> {
    Ok(load(conn).await?.style)
}

async fn read(State(state): State<AuthState>) -> Result<Response, ApiError> {
    let mut conn = state.pool.acquire().await.map_err(internal)?;
    let current = load(&mut conn).await?;
    Ok(response(StatusCode::OK, &current, current.version))
}

// Older web bundles wait for this public snapshot before rendering login.
pub(crate) fn routes() -> Router<AuthState> {
    Router::new().route("/api/v1/site/appearance", get(read))
}
