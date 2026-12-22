use super::tts::{admin, fixture};
use super::*;
#[tokio::test]
async fn provider_unknown_labels_share_the_public_facet_and_filter_bucket() {
    let f = fixture(false).await;
    let (c, t) = admin(&f).await;
    let (_, p, _) = f
        .call(
            "POST",
            "/admin/tts/providers",
            &c,
            &t,
            None,
            json!({"kind":"fake","label":"合成来源"}),
        )
        .await;
    let pid = p["id"].as_str().unwrap();
    let mut catalog = crate::tts::adapters::fake::catalog();
    catalog.voices.clear();
    for (i, label) in ["", " \t\n\u{a0}", "unknown", " UNKNOWN ", "en-US"]
        .iter()
        .enumerate()
    {
        catalog.voices.push(crate::tts::VoiceSpec {
            voice_key: format!("synthetic-label-{i}"),
            model_key: String::new(),
            display_name: format!("合成标签 {i}"),
            language: Some((*label).into()),
            gender: None,
            description: None,
            kind: crate::tts::VoiceKind::Builtin,
        });
    }
    let mut tx = f.pool.begin().await.unwrap();
    crate::tts::catalog::upsert(&mut tx, pid, catalog)
        .await
        .unwrap();
    sqlx::query("UPDATE tts_models SET enabled=1 WHERE provider_id=?")
        .bind(pid)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mid: String =
        sqlx::query_scalar("SELECT id FROM tts_models WHERE provider_id=? ORDER BY id LIMIT 1")
            .bind(pid)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    for endpoint in [
        format!("/admin/tts/providers/{pid}/voices"),
        format!("/admin/tts/models/{mid}/voices"),
    ] {
        let (status, all, _) = f
            .call(
                "GET",
                &format!("{endpoint}?q=synthetic-label"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            all["facets"],
            json!({"languages":[{"code":"en-US","count":1}],"unknown":4})
        );
        assert_eq!(
            all["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["language"].is_null())
                .count(),
            4
        );
        let (status, unknown, _) = f
            .call(
                "GET",
                &format!("{endpoint}?q=synthetic-label&language=unknown"),
                &c,
                &t,
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(unknown["items"].as_array().unwrap().len(), 4);
        assert_eq!(unknown["facets"], all["facets"]);
        assert!(unknown["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["language"].is_null()));
    }
    let raw:Vec<String>=sqlx::query_scalar("SELECT language FROM tts_voices WHERE provider_id=? AND voice_key LIKE 'synthetic-label-%' ORDER BY voice_key").bind(pid).fetch_all(&f.pool).await.unwrap();
    assert_eq!(
        raw,
        vec!["", " \t\n\u{a0}", "unknown", " UNKNOWN ", "en-US"]
    );
}
