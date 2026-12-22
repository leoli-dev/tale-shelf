use super::*;
use crate::tts::VoiceSpec;
fn voice(key: &str, model: &str, language: Option<&str>, gender: Option<&str>) -> VoiceSpec {
    VoiceSpec {
        model_key: model.into(),
        voice_key: key.into(),
        display_name: "同名 Angry Man".into(),
        language: language.map(String::from),
        gender: gender.map(String::from),
        description: Some("合成检索词 synthetic description".into()),
        kind: VoiceKind::Builtin,
    }
}
#[tokio::test]
async fn facets_effective_rows_search_gender_and_cursor_scopes() {
    let (_dir, s) = super::super::lifecycle_tests::state().await;
    let provider = uuid::Uuid::new_v4().to_string();
    let mut tx = s.auth.pool.begin().await.unwrap();
    super::super::lifecycle_tests::insert(&mut tx, &provider).await;
    let mut catalog = adapters::fake::catalog();
    catalog.voices.clear();
    for i in 0..121 {
        catalog.voices.push(voice(
            &format!("synthetic-{i}"),
            "",
            if i < 60 {
                Some("es")
            } else if i < 120 {
                Some("pt")
            } else {
                None
            },
            Some("male"),
        ));
    }
    catalog.voices.extend([
        voice("overlap", "", Some("zh"), Some("female")),
        voice("overlap", "fake-fast", Some("ja"), Some("male")),
        voice("only-other", "fake-slow", Some("ko"), None),
    ]);
    catalog::upsert(&mut tx, &provider, catalog).await.unwrap();
    // A vanished specific row must not hide its provider-wide counterpart.
    sqlx::query("INSERT INTO tts_voices(id,provider_id,model_key,voice_key,display_name,language,kind,present,updated_at_ms) VALUES(?,?, 'fake-fast','absent','Absent','de','builtin',0,1)").bind(uuid::Uuid::new_v4().to_string()).bind(&provider).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,language,kind,updated_at_ms) VALUES(?,?,'absent','Absent','fr','builtin',1)").bind(uuid::Uuid::new_v4().to_string()).bind(&provider).execute(&mut *tx).await.unwrap();
    let mut all_ids = std::collections::HashSet::new();
    let mut cursor = None;
    let mut baseline = None;
    loop {
        let page = voice_page(
            &mut tx,
            &provider,
            VoiceQuery {
                model_key: Some("fake-fast".into()),
                q: Some("合成检索词".into()),
                gender: Some("male".into()),
                cursor: cursor.clone(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        if let Some(ref facets) = baseline {
            assert_eq!(&page["facets"], facets);
        } else {
            baseline = Some(page["facets"].clone());
        }
        for row in page["items"].as_array().unwrap() {
            assert!(all_ids.insert(row["voice_key"].as_str().unwrap().to_owned()));
        }
        cursor = page["next_cursor"].as_str().map(String::from);
        if cursor.is_none() {
            break;
        }
        assert!(voice_page(
            &mut tx,
            &provider,
            VoiceQuery {
                model_key: Some("fake-fast".into()),
                q: Some("合成检索词".into()),
                gender: Some("female".into()),
                cursor: cursor.clone(),
                ..Default::default()
            },
            false
        )
        .await
        .is_err());
    }
    assert_eq!(all_ids.len(), 122);
    assert!(all_ids.contains("overlap"));
    assert!(!all_ids.contains("only-other"));
    assert_eq!(baseline.as_ref().unwrap()["unknown"], 1);
    assert_eq!(
        baseline.as_ref().unwrap()["languages"],
        json!([{"code":"es","count":60},{"code":"pt","count":60},{"code":"ja","count":1}])
    );
    for (filter, count) in [("es", 50), ("unknown", 1), ("zh", 0)] {
        let page = voice_page(
            &mut tx,
            &provider,
            VoiceQuery {
                model_key: Some("fake-fast".into()),
                q: Some("合成检索词".into()),
                gender: Some("male".into()),
                language: Some(filter.into()),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        assert_eq!(page["facets"], *baseline.as_ref().unwrap());
        assert_eq!(page["items"].as_array().unwrap().len(), count);
    }
    let admin = voice_page(
        &mut tx,
        &provider,
        VoiceQuery {
            model_key: Some("fake-fast".into()),
            q: Some("overlap".into()),
            ..Default::default()
        },
        true,
    )
    .await
    .unwrap();
    assert_eq!(admin["items"].as_array().unwrap().len(), 2);
    let page = voice_page(
        &mut tx,
        &provider,
        VoiceQuery {
            model_key: Some("fake-fast".into()),
            q: Some("absent".into()),
            ..Default::default()
        },
        false,
    )
    .await
    .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["language"], "fr");
}
#[tokio::test]
async fn backfill_is_idempotent_preserves_sources_and_refresh_preserves_overrides() {
    let (_dir, s) = super::super::lifecycle_tests::state().await;
    let provider = uuid::Uuid::new_v4().to_string();
    let mut tx = s.auth.pool.begin().await.unwrap();
    super::super::lifecycle_tests::insert(&mut tx, &provider).await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,language_override,gender_override,updated_at_ms) VALUES(?,?,'English_CalmWoman','Woman','builtin','unknown','male',1)").bind(&id).bind(&provider).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,language,gender,kind,updated_at_ms) VALUES(?,?,'Japanese_Girl','Girl','source-language','source-gender','builtin',1)").bind(uuid::Uuid::new_v4().to_string()).bind(&provider).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO tts_voices(id,provider_id,voice_key,display_name,kind,updated_at_ms) VALUES(?,?,'English_Girl','Girl','manual',1)").bind(uuid::Uuid::new_v4().to_string()).bind(&provider).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let checked = crate::db::open_checked(&_dir.path().join("synthetic.sqlite"))
        .await
        .unwrap();
    let before: Option<String> = sqlx::query_scalar("SELECT language FROM tts_voices WHERE id=?")
        .bind(&id)
        .fetch_one(&checked)
        .await
        .unwrap();
    assert!(
        before.is_none(),
        "checked opens must not mutate backup verification snapshots"
    );
    checked.close().await;
    assert_eq!(voice_meta::backfill(&s.auth.pool).await.unwrap(), 1);
    assert_eq!(voice_meta::backfill(&s.auth.pool).await.unwrap(), 0);
    let source = sqlx::query("SELECT * FROM tts_voices WHERE voice_key='Japanese_Girl'")
        .fetch_one(&s.auth.pool)
        .await
        .unwrap();
    assert_eq!(source.get::<String, _>("language"), "source-language");
    assert_eq!(source.get::<String, _>("gender"), "source-gender");
    let manual: Option<String> =
        sqlx::query_scalar("SELECT language FROM tts_voices WHERE kind='manual'")
            .fetch_one(&s.auth.pool)
            .await
            .unwrap();
    assert_eq!(manual, None);
    let mut tx = s.auth.pool.begin().await.unwrap();
    let mut catalog = adapters::fake::catalog();
    catalog.voices = vec![voice("English_CalmWoman", "", Some("fr"), Some("female"))];
    catalog::upsert(&mut tx, &provider, catalog).await.unwrap();
    let row = sqlx::query("SELECT * FROM tts_voices WHERE id=?")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(row.get::<String, _>("language"), "fr");
    assert_eq!(row.get::<String, _>("language_override"), "unknown");
    let public = voice_json(&row, false);
    assert!(public["language"].is_null());
    assert_eq!(public["gender"], "male");
    assert!(public.get("language_override").is_none());
    sqlx::query("UPDATE tts_voices SET language_override=NULL,gender_override=NULL WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let page = voice_page(
        &mut tx,
        &provider,
        VoiceQuery {
            language: Some("fr".into()),
            ..Default::default()
        },
        false,
    )
    .await
    .unwrap();
    assert_eq!(page["items"][0]["language"], "fr");
    assert_eq!(page["items"][0]["gender"], "female");
}
