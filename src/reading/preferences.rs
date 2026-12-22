use super::*;
use axum::routing::get;
pub(super) fn routes() -> Router<LibraryState> {
    Router::new().route("/api/v1/me/preferences", get(read).patch(patch))
}
fn defaults() -> Value {
    json!({"reader_background":"theme","reader_text":"theme","theme":"system","font_family":"serif","font_size":18,"line_height":1.8,"reader_width":"medium","playback_rate":1.0})
}
async fn current(tx: &mut Tx<'_>, user: &str) -> Result<(Value, i64)> {
    let row = sqlx::query("SELECT prefs_json,version FROM user_preferences WHERE user_id=?")
        .bind(user)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
    let mut prefs = defaults();
    let mut version = 1;
    if let Some(row) = row {
        let saved: Value = serde_json::from_str(row.get("prefs_json")).map_err(internal)?;
        if let Some(fields) = saved.as_object() {
            for (k, v) in fields {
                if validate(k, v) {
                    prefs[k] = v.clone();
                }
            }
        }
        version = row.get("version");
    }
    if prefs.get("style").is_none() {
        prefs["style"] = json!(crate::admin::appearance::legacy_style(tx).await?);
    }
    Ok((prefs, version))
}
async fn read(State(s): State<LibraryState>, h: HeaderMap) -> Result<Response> {
    let (mut tx, user) = begin(&s, &h, false).await?;
    let (p, v) = current(&mut tx, &user).await?;
    Ok(crate::library::response(StatusCode::OK, p, v))
}
fn validate(k: &str, v: &Value) -> bool {
    match k {
        "style" => serde_json::from_value::<crate::admin::appearance::Style>(v.clone()).is_ok(),
        "reader_background" => v
            .as_str()
            .is_some_and(|s| ["theme", "white", "ivory", "yellow", "blue", "green"].contains(&s)),
        "reader_text" => v
            .as_str()
            .is_some_and(|s| ["theme", "ink", "brown", "slate"].contains(&s)),
        "theme" => v
            .as_str()
            .is_some_and(|s| ["system", "light", "dark"].contains(&s)),
        "font_family" => v.as_str().is_some_and(|s| ["serif", "sans"].contains(&s)),
        "reader_width" => v
            .as_str()
            .is_some_and(|s| ["narrow", "medium", "wide"].contains(&s)),
        "font_size" => v.as_i64().is_some_and(|n| (14..=32).contains(&n)),
        "line_height" | "playback_rate" => v.as_f64().is_some_and(|n| {
            let (min, max, step) = if k == "line_height" {
                (1.4, 2.4, 10.)
            } else {
                (0.5, 3., 20.)
            };
            n >= min && n <= max && (n * step - (n * step).round()).abs() < 0.000001
        }),
        _ => false,
    }
}
// Deserialize the original map entries before JSON object normalization can
// silently collapse duplicate choices into the last one.
struct Changes(serde_json::Map<String, Value>);
impl<'de> Deserialize<'de> for Changes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Fields;
        impl<'de> serde::de::Visitor<'de> for Fields {
            type Value = Changes;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a preference object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Changes, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    if !validate(&k, &v) || fields.insert(k, v).is_some() {
                        return Err(serde::de::Error::custom("invalid or duplicate preference"));
                    }
                }
                Ok(Changes(fields))
            }
        }
        d.deserialize_map(Fields)
    }
}

async fn patch(
    State(s): State<LibraryState>,
    h: HeaderMap,
    StrictJson(Changes(fields)): StrictJson<Changes>,
) -> Result<Response> {
    let (mut tx, user) = begin(&s, &h, true).await?;
    let (mut p, v) = current(&mut tx, &user).await?;
    crate::library::precondition(&h, v)?;
    for (k, value) in fields {
        p[k] = value;
    }
    sqlx::query("INSERT INTO user_preferences(user_id,prefs_json,version,updated_at_ms) VALUES(?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET prefs_json=excluded.prefs_json,version=excluded.version,updated_at_ms=excluded.updated_at_ms").bind(user).bind(p.to_string()).bind(v+1).bind(crate::auth::now_ms()).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(crate::library::response(StatusCode::OK, p, v + 1))
}
