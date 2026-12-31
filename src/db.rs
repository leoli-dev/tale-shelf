use fs2::FileExt;
use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    Connection as _, Row, SqlitePool,
};
use std::{path::Path, time::Duration};
pub(crate) static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub(crate) fn sqlite_pool_options(max_connections: u32) -> SqlitePoolOptions {
    // SQLx 0.8.6 中，若等写锁时取消，调用方未确认的 BEGIN 即使成功也会由 SQLite
    // worker 就地回滚。after_release 返回 true 后，池还会在同一队列上 ping 才归还连接。
    // 若已确认自定义 BEGIN IMMEDIATE，却在 lock_handle 处取消，则可能没有 Transaction
    // 负责回滚。仅在事务深度非零时先 ping 等待普通 Transaction 析构排队的回滚，
    // 再丢弃仍有未提交事务的连接。
    SqlitePoolOptions::new()
        .max_connections(max_connections)
        .after_release(|conn, _| {
            Box::pin(async move {
                if conn.is_in_transaction() {
                    conn.ping().await?;
                }
                Ok(!conn.is_in_transaction())
            })
        })
}
async fn connect(path: &Path, create: bool) -> Result<SqlitePool> {
    Ok(sqlite_pool_options(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(create)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(Duration::from_millis(5000)),
        )
        .await?)
}
pub async fn migrate(path: &Path) -> Result<()> {
    let parent = path.parent().ok_or("missing database directory")?;
    std::fs::create_dir_all(parent)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".migration.lock"))?;
    lock.lock_exclusive()?;
    let pool = connect(path, true).await?;
    let tracked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='_sqlx_migrations')",
    )
    .fetch_one(&pool)
    .await?;
    if !tracked {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'")
                .fetch_one(&pool)
                .await?;
        if count != 0 {
            return Err("refusing a nonempty legacy database; use a fresh state directory".into());
        }
    }
    check_retirement(&pool).await?;
    MIGRATOR.run(&pool).await?;
    verify(&pool).await?;
    pool.close().await;
    FileExt::unlock(&lock)?;
    Ok(())
}
async fn verify(pool: &SqlitePool) -> Result<()> {
    let rows =
        sqlx::query("SELECT version,success,checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await?;
    let migrations: Vec<_> = MIGRATOR.iter().collect();
    if rows.len() != migrations.len() {
        return Err("database migration set mismatch".into());
    }
    for (row, m) in rows.iter().zip(migrations) {
        if row.try_get::<i64, _>("version")? != m.version
            || !row.try_get::<bool, _>("success")?
            || row.try_get::<Vec<u8>, _>("checksum")? != m.checksum.as_ref()
        {
            return Err("database migration checksum mismatch".into());
        }
    }
    let tables: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").fetch_all(pool).await?;
    if tables
        != [
            "_sqlx_migrations",
            "alignment_removals",
            "audio_renditions",
            "auth_sessions",
            "backups",
            "book_tts_defaults",
            "bookmarks",
            "books",
            "chapters",
            "file_deletions",
            "idempotency_keys",
            "import_chapters",
            "import_files",
            "imports",
            "listening_state",
            "notifications",
            "playback_progress",
            "queue_history_versions",
            "reading_models",
            "reading_progress",
            "reference_voice_bindings",
            "reference_voices",
            "removal_receipts",
            "rendition_alignments",
            "section_revisions",
            "sections",
            "speech_workflow",
            "stt_settings",
            "system_settings",
            "tts_auto_calls",
            "tts_auto_jobs",
            "tts_batches",
            "tts_demo_clips",
            "tts_factory_attempts",
            "tts_factory_deletions",
            "tts_factory_jobs",
            "tts_factory_reports",
            "tts_finish_parts",
            "tts_job_chunks",
            "tts_jobs",
            "tts_model_speed",
            "tts_models",
            "tts_presets",
            "tts_private_voice_ids",
            "tts_providers",
            "tts_quality",
            "tts_quality_rounds",
            "tts_quality_segments",
            "tts_quality_sends",
            "tts_review_listens",
            "tts_voices",
            "user_preferences",
            "user_queue_state",
            "users",
        ]
    {
        return Err("unexpected database tables".into());
    }
    if !sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(pool)
        .await?
        .is_empty()
    {
        return Err("database foreign key violations".into());
    }
    Ok(())
}
pub async fn open_checked(path: &Path) -> Result<SqlitePool> {
    let pool = connect(path, false).await?;
    verify(&pool).await?;
    Ok(pool)
}

// Upgrade 0034 only. Count jobs independently of their parents, including
// failed batches with uncollected results. Never log user-controlled strings.
async fn check_retirement(pool: &SqlitePool) -> Result<()> {
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='colab_batches')",
    )
    .fetch_one(pool)
    .await?;
    if !present {
        return Ok(());
    }
    let rows = sqlx::query(
        "WITH blockers AS (
            SELECT owner_id,status,0 AS cleanup,0 AS batch FROM colab_staged_jobs
            WHERE status IN ('pending_batch','dispatched','running_remote')
            UNION ALL
            SELECT owner_id,status,cleanup_pending,1 FROM colab_batches
            WHERE status IN ('uploading','waiting_colab','running_colab') OR cleanup_pending=1
        )
        SELECT users.rowid AS account, sum(1-batch) AS jobs, sum(batch) AS batches,
            sum(status='pending_batch') AS pending_batch, sum(status='dispatched') AS dispatched,
            sum(status='running_remote') AS running_remote, sum(status='uploading') AS uploading,
            sum(status='waiting_colab') AS waiting_colab, sum(status='running_colab') AS running_colab,
            sum(cleanup) AS cleanup_pending
        FROM blockers LEFT JOIN users ON users.id=blockers.owner_id GROUP BY owner_id ORDER BY account"
    ).fetch_all(pool).await?;
    if rows.is_empty() {
        return Ok(());
    }
    use std::fmt::Write;
    let mut report =
        String::from("migration 0034 blocked; drain and verify remote cleanup on the old release");
    for row in rows {
        write!(
            report,
            "\nusers.rowid={}",
            row.try_get::<Option<i64>, _>("account")?
                .unwrap_or_default()
        )?;
        for column in [
            "jobs",
            "pending_batch",
            "dispatched",
            "running_remote",
            "batches",
            "uploading",
            "waiting_colab",
            "running_colab",
            "cleanup_pending",
        ] {
            write!(report, " {column}={}", row.try_get::<i64, _>(column)?)?;
        }
    }
    Err(report.into())
}
