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
            .map_err(backup::restore_cli_error)?;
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
        Some("worker") => unreachable!("worker is handled by run_worker"),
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
            Some("worker") => health::worker(Path::new(worker_ops::WORKER_HEARTBEAT_PATH))?,
            _ => return Err("unknown health target".into()),
        },
        _ => return Err("usage: taleshelf serve | worker | migrate | restore --archive <tar> --state <empty-dir> --media <empty-dir> | admin | health".into()),
    }
    Ok(())
}
fn worker_env_path(
    name: &str,
    default: &str,
    invalid: worker_ops::WorkerOpError,
) -> Result<PathBuf, worker_ops::WorkerOpError> {
    match env::var(name) {
        Ok(raw) => Ok(PathBuf::from(raw)),
        Err(env::VarError::NotPresent) => Ok(PathBuf::from(default)),
        Err(env::VarError::NotUnicode(_)) => Err(invalid),
    }
}
async fn run_worker() -> Result<tts::worker::RunOutcome, Box<dyn Error + Send + Sync>> {
    let path = worker_env_path(
        "TALESHELF_DATABASE_PATH",
        "/data/state/app.sqlite",
        worker_ops::WorkerOpError::InvalidDatabasePath,
    )?;
    let media_root = worker_env_path(
        "TALESHELF_MEDIA_ROOT",
        "/data/media",
        worker_ops::WorkerOpError::InvalidMediaRoot,
    )?;
    let slots = match env::var("TALESHELF_WORKER_SLOTS") {
        Ok(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|s| (1..=64).contains(s))
            .ok_or(worker_ops::WorkerOpError::InvalidWorkerSlots)?,
        Err(env::VarError::NotPresent) => 2,
        Err(env::VarError::NotUnicode(_)) => {
            return Err(worker_ops::WorkerOpError::InvalidWorkerSlots.into());
        }
    };
    let pool = db::open_checked(&path).await?;
    let media = files::Files::open(&media_root)?;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let (controller, signal) = worker_ops::Shutdown::channel();
    let mut signal_task = tokio::spawn(async move {
        let kind = tokio::select! {
            _ = int.recv() => "sigint",
            _ = term.recv() => "sigterm",
        };
        controller.trigger();
        worker_ops::log_shutdown_signal(kind);
    });
    let worker = tts::worker::Worker::new(pool.clone(), std::sync::Arc::new(media));
    let outcome = worker.run_until(slots, signal.clone()).await;
    if signal.is_triggered() {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(100), &mut signal_task).await;
    }
    signal_task.abort();
    if outcome.clean {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), pool.close()).await;
    }
    Ok(outcome)
}
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("signal handler");
    tokio::select! { _=tokio::signal::ctrl_c()=>{},_=term.recv()=>{} }
}

fn main() -> std::process::ExitCode {
    let command = env::args().nth(1);
    if command.as_deref() == Some("internal-cover-decoder") {
        return match library::cover_decoder::child_main() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("Error: {err:?}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if command.as_deref() == Some("worker") {
        worker_ops::init_worker_logging();
        worker_ops::remove_own_heartbeat(Path::new(worker_ops::WORKER_HEARTBEAT_PATH));
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(err) => {
                worker_ops::log_error("worker_startup", None, &err);
                worker_ops::flush_worker_logs();
                return std::process::ExitCode::FAILURE;
            }
        };
        let result = runtime.block_on(run_worker());
        // Fallback only for uninterruptible blocking syscalls; normal shutdown
        // has already joined every worker task before run_worker() returns.
        runtime.shutdown_timeout(std::time::Duration::from_secs(2));
        let exit = match result {
            Ok(outcome) if outcome.exit_success() => std::process::ExitCode::SUCCESS,
            Ok(_) => std::process::ExitCode::FAILURE,
            Err(err) => {
                worker_ops::log_error("worker_startup", None, err.as_ref());
                std::process::ExitCode::FAILURE
            }
        };
        worker_ops::flush_worker_logs();
        return exit;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("Error: {err:?}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err:?}");
            std::process::ExitCode::FAILURE
        }
    }
}
