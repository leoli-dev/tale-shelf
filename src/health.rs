use std::{
    env, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const STATUS_LIMIT: usize = 1024;
const API_TIMEOUT: Duration = Duration::from_secs(2);

async fn status_line<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0];
        reader.read_exact(&mut byte).await?;
        line.push(byte[0]);
        if line.len() > STATUS_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP status line too long",
            ));
        }
        if line.ends_with(b"\r\n") {
            return Ok(line);
        }
    }
}

fn healthy_status(line: &[u8]) -> bool {
    let Some(line) = line.strip_suffix(b"\r\n") else {
        return false;
    };
    (line.starts_with(b"HTTP/1.0 204") || line.starts_with(b"HTTP/1.1 204"))
        && (line.len() == 12 || line.get(12) == Some(&b' '))
        && line.iter().all(|&b| (0x20..=0x7e).contains(&b))
}

async fn probe_api(address: &str, limit: Duration) -> io::Result<()> {
    timeout(limit, async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /api/v1/health/live HTTP/1.0\r\nHost: localhost\r\n\r\n")
            .await?;
        if !healthy_status(&status_line(&mut stream).await?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "API health failed",
            ));
        }
        Ok(())
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "API health timed out"))?
}

pub async fn api() -> io::Result<()> {
    probe_api("127.0.0.1:8080", API_TIMEOUT).await
}

fn invoked_binary() -> io::Result<PathBuf> {
    let arg = env::args_os()
        .next()
        .ok_or_else(|| io::Error::other("missing executable"))?;
    let path = Path::new(&arg);
    if path.components().count() > 1 {
        return std::fs::canonicalize(path);
    }
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        if let Ok(found) = std::fs::canonicalize(dir.join(path)) {
            return Ok(found);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "executable not found",
    ))
}

// Under Rosetta /proc/exe names the interpreter for every guest process.
// Match the executable mapping of this same guest binary by device and inode.
fn guest_mapping(pid: &str, binary: &Path) -> io::Result<Option<(String, String)>> {
    use std::os::unix::fs::MetadataExt;
    let inode = std::fs::metadata(binary)?.ino().to_string();
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps"))?;
    Ok(maps
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let _range = fields.next()?;
            let perms = fields.next()?;
            let _offset = fields.next()?;
            let device = fields.next()?;
            let mapped_inode = fields.next()?;
            let path = fields.next()?;
            (perms.as_bytes().get(2) == Some(&b'x')
                && mapped_inode == inode
                && Path::new(path) == binary)
                .then(|| (device.to_owned(), mapped_inode.to_owned()))
        })
        .next())
}

pub fn worker(heartbeat: &Path) -> io::Result<()> {
    worker_process(heartbeat, b"worker")
}
pub(crate) const WORKER_STALE_MS: i64 = 20_000;

pub fn worker_process(heartbeat: &Path, command: &[u8]) -> io::Result<()> {
    let (meta, bytes) = crate::worker_ops::read_heartbeat_regular(heartbeat)?;
    if meta.modified()?.elapsed().map_err(io::Error::other)?
        > Duration::from_millis(WORKER_STALE_MS as u64)
    {
        return Err(io::Error::other("worker heartbeat stale"));
    }
    let pid: u32 = std::str::from_utf8(&bytes)
        .map_err(io::Error::other)?
        .parse()
        .map_err(io::Error::other)?;
    if pid == 0 {
        return Err(io::Error::other("invalid worker PID"));
    }
    let proc_dir = format!("/proc/{pid}");
    let cmdline = std::fs::read(format!("{proc_dir}/cmdline"))?;
    let args: Vec<_> = cmdline.split(|b| *b == 0).collect();
    if args.len() != 3 || args[1] != command || !args[2].is_empty() {
        return Err(io::Error::other("worker heartbeat process mismatch"));
    }
    let binary = invoked_binary()?;
    let own = guest_mapping("self", &binary)?;
    let same = own.is_some() && own == guest_mapping(&pid.to_string(), &binary)?;
    if !same {
        return Err(io::Error::other("worker heartbeat process mismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn response(chunks: Vec<(u64, Vec<u8>)>, limit: Duration) -> io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 256];
            let _ = socket.read(&mut request).await;
            for (delay, chunk) in chunks {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                if socket.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        });
        let result = probe_api(&address.to_string(), limit).await;
        task.abort();
        result
    }

    #[tokio::test]
    async fn api_accepts_fragmented_complete_status_only() {
        assert!(response(
            vec![
                (0, b"HTTP/1.".to_vec()),
                (10, b"1 204 No Content\r".to_vec()),
                (10, b"\n".to_vec())
            ],
            Duration::from_secs(1)
        )
        .await
        .is_ok());
        for line in [
            b"HTTP/1.1 2040 nope\r\n".as_slice(),
            b"HTTP/1.1 503 unavailable\r\n",
            b"HTTP/1.1 204\n",
            b"HTTP/1.1 204 \x01\r\n",
        ] {
            assert!(response(vec![(0, line.to_vec())], Duration::from_secs(1))
                .await
                .is_err());
        }
        assert!(response(
            vec![(0, vec![b'x'; STATUS_LIMIT + 1])],
            Duration::from_secs(1)
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn api_deadline_is_total_not_per_read() {
        let chunks = (0..20).map(|_| (20, vec![b'x'])).collect();
        assert_eq!(
            response(chunks, Duration::from_millis(80))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn rejects_missing_bad_and_non_worker_heartbeats() {
        let tmp = tempfile::tempdir().unwrap();
        let heartbeat = tmp.path().join("heartbeat");
        assert!(worker(&heartbeat).is_err());
        std::fs::write(&heartbeat, "not a pid").unwrap();
        assert!(worker(&heartbeat).is_err());
        std::fs::write(&heartbeat, std::process::id().to_string()).unwrap();
        assert!(worker(&heartbeat).is_err());
        std::fs::write(&heartbeat, "4294967295").unwrap();
        assert!(worker(&heartbeat).is_err());
    }

    #[test]
    fn rejects_other_executable_with_forged_worker_arguments() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("worker"), "while :; do :; done\n").unwrap();
        let mut child = std::process::Command::new("bash")
            .args(["-c", "exec -a /usr/local/bin/taleshelf /bin/bash worker"])
            .current_dir(tmp.path())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let heartbeat = tmp.path().join("heartbeat");
        std::fs::write(&heartbeat, child.id().to_string()).unwrap();
        let result = worker(&heartbeat);
        let _ = child.kill();
        let _ = child.wait();
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_fifo_oversized_and_special_heartbeats() {
        let tmp = tempfile::tempdir().unwrap();

        let oversized = tmp.path().join("oversized");
        std::fs::write(&oversized, "1".repeat(64)).unwrap();
        assert_eq!(
            worker(&oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        let target = tmp.path().join("target");
        std::fs::write(&target, std::process::id().to_string()).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            worker(&link).unwrap_err().raw_os_error(),
            Some(libc::ELOOP),
            "symlink heartbeat must be rejected by O_NOFOLLOW"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            std::process::id().to_string()
        );

        let hard_target = tmp.path().join("hard_target");
        std::fs::write(&hard_target, std::process::id().to_string()).unwrap();
        let hard_link = tmp.path().join("hard_link");
        std::fs::hard_link(&hard_target, &hard_link).unwrap();
        assert_eq!(
            worker(&hard_link).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "hardlinked heartbeat must be rejected"
        );
        assert!(hard_link.exists() && hard_target.exists());
        assert_eq!(
            std::fs::read_to_string(&hard_target).unwrap(),
            std::process::id().to_string()
        );

        let fifo = tmp.path().join("fifo");
        let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert_eq!(
            worker(&fifo).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "FIFO heartbeat must be rejected as non-regular file"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "health::worker must not block on a no-writer FIFO"
        );

        let dir_hb = tmp.path().join("dir_hb");
        std::fs::create_dir(&dir_hb).unwrap();
        assert_eq!(
            worker(&dir_hb).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            worker(Path::new("/dev/null")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
