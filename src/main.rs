use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
};
mod admin;
#[allow(dead_code)]
mod audio;
mod auth;
mod backup;
#[cfg(test)]
mod baseline_tests;
#[allow(dead_code)]
mod crypto;
mod db;
mod error;
#[allow(dead_code)]
mod files;
mod health;
#[allow(dead_code)]
mod http;
#[allow(dead_code)]
mod import;
#[allow(dead_code)]
mod library;
mod reading;
mod reference_voices;
mod static_web;
mod stt;
#[allow(dead_code)]
mod tts;
mod worker_ops;
async fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let path = PathBuf::from(
        env::var("TALESHELF_DATABASE_PATH").unwrap_or_else(|_| "/data/state/app.sqlite".into()),
    );
    match args.first().map(String::as_str) {
        Some("internal-cover-decoder") => library::cover_decoder::child_main()?,
        Some("migrate") => db::migrate(&path).await.map_err(|e| e as Box<dyn Error>)?,
        Some("restore") => {
            let option = |name: &str| -> Result<PathBuf, Box<dyn Error>> {
                Ok(PathBuf::from(args.windows(2).find(|a| a[0] == name).ok_or("usage: taleshelf restore --archive <tar> --state <empty directory> --media <empty directory>")?[1].clone()))
            };
            backup::restore(
                &option("--archive")?,
                &option("--state")?,
                &option("--media")?,
            )
            .await
            .map_err(|e| e as Box<dyn Error>)?;
        }
        Some("serve") => {
            let pool = db::open_checked(&path)
                .await
                .map_err(|e| e as Box<dyn Error>)?;
            tts::voice_meta::backfill(&pool).await?;
            if let Ok(password) = env::var("TALESHELF_BOOTSTRAP_ADMIN_PASSWORD") {
                if !password.is_empty() {
                    auth::bootstrap_from_config(&pool, &password).await?;
                }
            }
            let media = files::Files::open(Path::new(
                &env::var("TALESHELF_MEDIA_ROOT").unwrap_or_else(|_| "/data/media".into()),
            ))?;
            let state = auth::AuthState::new(
                pool,
                &env::var("TALESHELF_ORIGIN").unwrap_or_else(|_| "https://localhost:8443".into()),
            )?;
            let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
            axum::serve(
                listener,
                http::library_router(state, std::sync::Arc::new(media)),
            )
            .with_graceful_shutdown(shutdown())
            .await?;
        }
        Some("worker") => {
            let pool = db::open_checked(&path)
                .await
                .map_err(|e| e as Box<dyn Error>)?;
            let media = files::Files::open(Path::new(
                &env::var("TALESHELF_MEDIA_ROOT").unwrap_or_else(|_| "/data/media".into()),
            ))?;
            let slots = env::var("TALESHELF_WORKER_SLOTS")
                .unwrap_or_else(|_| "2".into())
                .parse::<usize>()?;
            if !(1..=64).contains(&slots) {
                return Err("worker slots must be between 1 and 64".into());
            }
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let mut int =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
            let (controller, signal) = worker_ops::Shutdown::channel();
            let signal_task = tokio::spawn(async move {
                let kind = tokio::select! {
                    _ = int.recv() => "sigint",
                    _ = term.recv() => "sigterm",
                };
                worker_ops::log_shutdown_signal(kind);
                controller.trigger();
            });
            let worker = tts::worker::Worker::new(pool.clone(), std::sync::Arc::new(media));
            let clean = worker.run_until(slots, signal).await;
            signal_task.abort();
            if clean {
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(2), pool.close()).await;
            }
        }
        Some("admin") => {
            let pool = db::open_checked(&path)
                .await
                .map_err(|e| e as Box<dyn Error>)?;
            match args.get(1).map(String::as_str) {
   Some("create-user")=>auth::bootstrap(&pool,args.get(2).map(String::as_str).unwrap_or("admin")).await?,
   Some("reset-password")=>auth::reset_local_admin_password(&pool,&auth::stdin_password()?).await?,
   Some("rewrap-secrets")=>stt::rewrap(&pool).await?,
   _=>return Err("usage: taleshelf admin create-user [username] | reset-password (password on stdin) | rewrap-secrets".into())
  }
        }
        Some("health") => match args.get(1).map(String::as_str) {
            Some("api") => health::api().await?,
            Some("worker") => health::worker(Path::new("/tmp/taleshelf-worker-heartbeat"))?,
            _ => return Err("unknown health target".into()),
        },
        _ => return Err("usage: taleshelf serve | worker | migrate | restore --archive <tar> --state <empty-dir> --media <empty-dir> | admin | health".into()),
    }
    Ok(())
}
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signal handler");
    tokio::select! { _=tokio::signal::ctrl_c()=>{},_=term.recv()=>{} }
}

fn main() -> Result<(), Box<dyn Error>> {
    let command = env::args().nth(1);
    if command.as_deref() == Some("internal-cover-decoder") {
        return library::cover_decoder::child_main().map_err(Into::into);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    if command.as_deref() == Some("worker") {
        // Fallback only for uninterruptible blocking syscalls; normal shutdown
        // has already joined every worker task before run() returns.
        runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    }
    result
}
