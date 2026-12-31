use super::{fixes::Http, *};
use crate::tts::worker::TestGate;
use batches::test_hooks::{install_control, HookAction};

impl Fixture {
    // Keep the real provider and attempt on the tail. A paused prefix makes
    // this job the only eligible lease before the first control page commits.
    pub(super) async fn seed_control_tail(&self, id: &str) -> String {
        let batch = uuid::Uuid::new_v4().to_string();
        let mut tx = self.w.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        sqlx::query("INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms) VALUES(?,?,?,'跨片测试',1)")
            .bind(&batch).bind(&self.user).bind(&self.book).execute(&mut *tx).await.unwrap();
        sqlx::query("WITH RECURSIVE n(x) AS (VALUES(0) UNION ALL SELECT x+1 FROM n WHERE x<1999)
            INSERT INTO tts_jobs(id,owner_id,kind,book_id,section_id,section_revision_id,provider_id,model_key,voice_key,
                options_json,status,queue_rank,created_at_ms,updated_at_ms,batch_id,batch_ordinal)
            SELECT 'prefix-'||n.x,owner_id,kind,book_id,section_id,section_revision_id,?,'fake-fast','fake-low',
                '{}','paused',n.x,1,1,?,n.x FROM tts_jobs CROSS JOIN n WHERE id=?")
            .bind(&self.provider).bind(&batch).bind(id).execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE tts_jobs SET batch_id=?,batch_ordinal=2000,queue_rank=2000 WHERE id=?")
            .bind(&batch)
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        batch
    }

    pub(super) async fn interrupt_control(&self, http: &mut Http, batch: &str, action: &str) {
        let _hook = install_control(
            batch,
            action,
            Arc::new(|ev| {
                assert_eq!(ev.processed_in_tx, 2000);
                Box::pin(async { HookAction::AbortCrash })
            }),
        );
        let (status, _) = http
            .call(
                "POST",
                &format!("/batches/{batch}/{action}"),
                None,
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let checkpoint: (String, i64) = sqlx::query_as(
            "SELECT pending_control,pending_control_ord FROM tts_batches WHERE id=?",
        )
        .bind(batch)
        .fetch_one(&self.w.pool)
        .await
        .unwrap();
        assert_eq!(checkpoint, (action.into(), 1999));
    }
}

#[tokio::test]
async fn batch_pending_control_fences_plain_synthesis_and_publication() {
    for (action, publish, expected) in [("pause", false, "paused"), ("cancel", true, "canceled")] {
        let mut f = Fixture::new().await;
        let mut http = Http::new(&f).await;
        let id = f.add("待处理的尾节").await;
        let batch = f.seed_control_tail(&id).await;
        let gate = Arc::new(TestGate::new());
        let checkpoint = Arc::new(crate::tts::worker::PublicationCheckpoints::default());
        if publish {
            f.w.publication_checkpoints = Some(checkpoint.clone());
        } else {
            gate.arm();
            f.w.boundary_gate = Some(gate.clone());
        }
        assert_eq!(f.w.claim().await.unwrap().as_deref(), Some(id.as_str()));
        let w = f.w.clone();
        let job = id.clone();
        let handle = tokio::spawn(async move { w.execute(&job).await.unwrap() });
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            if publish {
                checkpoint.before.notified().await;
            } else {
                gate.entered().await;
            }
        })
        .await
        .unwrap();
        f.interrupt_control(&mut http, &batch, action).await;
        assert_eq!(f.status(&id).await, "running");
        if publish {
            checkpoint.enter.notify_one();
            checkpoint.apply.notify_one();
        } else {
            gate.release();
        }
        handle.await.unwrap();
        assert_eq!(f.status(&id).await, expected);
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT chunks_done,(SELECT count(*) FROM audio_renditions) FROM tts_jobs WHERE id=?",
        )
        .bind(&id)
        .fetch_one(&f.w.pool)
        .await
        .unwrap();
        assert_eq!(counts, (0, 0));
        f.w.recover().await.unwrap();
        assert_eq!(f.status(&id).await, expected);
    }
}

#[tokio::test]
async fn batch_resume_skips_revoked_clone_and_isolates_recovery_errors() {
    let f = Fixture::new().await;
    let mut http = Http::new(&f).await;
    let reference = f.add_reference(5000, "测试参考文本", "暂停声音").await;
    let id = f.add_with_reference("尾节", Some(&reference)).await;
    f.control(&id, "pause").await;
    let batch = f.seed_control_tail(&id).await;
    f.interrupt_control(&mut http, &batch, "resume").await;
    let pool = &f.w.pool;
    sqlx::raw_sql("UPDATE tts_models SET clone_enabled=0;
        UPDATE tts_batches SET updated_at_ms=1;
        INSERT INTO users(id,username,username_normalized,display_name,password_hash,role,created_at_ms,updated_at_ms)
          SELECT 'other','other','other','其他用户',password_hash,'user',1,1 FROM users LIMIT 1;
        INSERT INTO books(id,owner_id,title,created_at_ms,updated_at_ms) VALUES('other','other','测试',1,1);
        INSERT INTO tts_batches(id,owner_id,book_id,label,created_at_ms,pending_control)
          VALUES ('pausing','other','other','暂停',2,'pause'),('canceling','other','other','取消',3,'cancel');
        UPDATE tts_jobs SET owner_id='other',book_id='other',batch_id=CASE id WHEN 'prefix-0' THEN 'pausing' ELSE 'canceling' END
          WHERE id IN ('prefix-0','prefix-1');
        CREATE TRIGGER fail_checkpoint BEFORE UPDATE OF pending_control ON tts_batches WHEN OLD.pending_control='resume'
          BEGIN SELECT RAISE(ABORT,'retryable checkpoint failure'); END;").execute(pool).await.unwrap();
    assert!(f.w.recover().await.is_err());
    assert_eq!(f.status("prefix-0").await, "paused");
    assert_eq!(f.status("prefix-1").await, "canceled");
    sqlx::query("DROP TRIGGER fail_checkpoint")
        .execute(pool)
        .await
        .unwrap();
    f.w.recover().await.unwrap();
    assert_eq!(f.status(&id).await, "paused");
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM tts_batches WHERE pending_control IS NOT NULL"
        )
        .fetch_one(pool)
        .await
        .unwrap(),
        0
    );
    sqlx::query("UPDATE tts_models SET clone_enabled=1")
        .execute(pool)
        .await
        .unwrap();
    f.control(&id, "resume").await;
    assert_eq!(f.status(&id).await, "queued");
}
