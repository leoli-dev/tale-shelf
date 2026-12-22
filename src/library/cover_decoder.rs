//! 在资源受限的一次性 Linux 进程中运行图像解析器和编解码器。
use crate::library::cover_image::{self, CoverImage, Error, Variant, MAX_UPLOAD_BYTES};
use std::io::{self, Read, Write};

pub(crate) const COMMAND: &str = "internal-cover-decoder";
const THUMBNAIL_BYTES: usize = 1024 * 1024;
const DISPLAY_BYTES: usize = 8 * 1024 * 1024;
const VARIANT_HEADER: usize = 12;

#[cfg(target_os = "linux")]
fn enforce_limits() -> io::Result<()> {
    const ADDRESS_SPACE: libc::rlim_t = 512 * 1024 * 1024;
    const CPU_SECONDS: libc::rlim_t = 15;
    for (resource, ceiling) in [
        (libc::RLIMIT_AS, ADDRESS_SPACE),
        (libc::RLIMIT_CPU, CPU_SECONDS),
        (libc::RLIMIT_CORE, 0),
    ] {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // The pointer is to a live rlimit for both syscalls. Keep stricter
        // inherited limits and lower the hard limit as well as the soft one.
        if unsafe { libc::getrlimit(resource, &mut limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
        limit.rlim_cur = limit.rlim_cur.min(ceiling);
        limit.rlim_max = limit.rlim_max.min(ceiling);
        if unsafe { libc::setrlimit(resource, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // RLIMIT_CORE alone does not prevent a host core-pattern pipe handler.
    // Do not let rejected input bytes appear in a child process dump.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0_u64, 0_u64, 0_u64, 0_u64) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn enforce_limits() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn transcode_stdin() -> Result<CoverImage, Error> {
    enforce_limits().map_err(|_| Error::Unavailable)?;
    let mut input = Vec::new();
    io::stdin()
        .take((MAX_UPLOAD_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|_| Error::Invalid)?;
    if input.len() > MAX_UPLOAD_BYTES {
        return Err(Error::Invalid);
    }
    let image = cover_image::process(&input)?;
    if image.thumbnail.webp.len() > THUMBNAIL_BYTES || image.display.webp.len() > DISPLAY_BYTES {
        return Err(Error::Unavailable);
    }
    Ok(image)
}

pub(crate) fn child_main() -> io::Result<()> {
    let result = transcode_stdin();
    let mut out = io::stdout().lock();
    match result {
        Ok(image) => {
            out.write_all(&[0])?;
            for variant in [image.thumbnail, image.display] {
                out.write_all(&variant.width.to_le_bytes())?;
                out.write_all(&variant.height.to_le_bytes())?;
                out.write_all(&(variant.webp.len() as u32).to_le_bytes())?;
                out.write_all(&variant.webp)?;
            }
        }
        Err(error) => out.write_all(&[error as u8])?,
    }
    out.flush()
}

fn read_variant(input: &mut &[u8], limit: usize, edge: u32) -> Result<Variant, Error> {
    let (header, rest) = input
        .split_at_checked(VARIANT_HEADER)
        .ok_or(Error::Unavailable)?;
    let width = u32::from_le_bytes(header[..4].try_into().unwrap());
    let height = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let len = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
    if !(1..=edge).contains(&width) || !(1..=edge).contains(&height) || !(1..=limit).contains(&len)
    {
        return Err(Error::Unavailable);
    }
    let (webp, tail) = rest.split_at_checked(len).ok_or(Error::Unavailable)?;
    *input = tail;
    Ok(Variant {
        width,
        height,
        webp: webp.to_vec(),
    })
}

fn read_reply(reply: &[u8]) -> Result<CoverImage, Error> {
    match reply {
        [0, rest @ ..] => {
            let mut rest = rest;
            let thumbnail = read_variant(&mut rest, THUMBNAIL_BYTES, cover_image::THUMBNAIL_EDGE)?;
            let display = read_variant(&mut rest, DISPLAY_BYTES, cover_image::DISPLAY_EDGE)?;
            if !rest.is_empty() {
                return Err(Error::Unavailable);
            }
            Ok(CoverImage { thumbnail, display })
        }
        [code] if *code == Error::Format as u8 => Err(Error::Format),
        [code] if *code == Error::Dimensions as u8 => Err(Error::Dimensions),
        [code] if *code == Error::Invalid as u8 => Err(Error::Invalid),
        _ => Err(Error::Unavailable),
    }
}

#[cfg(not(test))]
pub(crate) async fn transform(input: &[u8]) -> Result<CoverImage, Error> {
    use std::{process::Stdio, time::Duration};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const MAX_REPLY: usize = 1 + 2 * VARIANT_HEADER + THUMBNAIL_BYTES + DISPLAY_BYTES;
    let executable = std::env::current_exe().map_err(|_| Error::Unavailable)?;
    let mut child = tokio::process::Command::new(executable)
        .arg(COMMAND)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Error::Unavailable)?;
    let mut stdin = child.stdin.take().expect("piped decoder stdin");
    let stdout = child.stdout.take().expect("piped decoder stdout");
    let mut reply = Vec::new();
    let transfer = async {
        // Drain and close both pipes without waiting on the peer's other pipe.
        tokio::join!(
            async move { stdin.write_all(input).await },
            async {
                stdout
                    .take((MAX_REPLY + 1) as u64)
                    .read_to_end(&mut reply)
                    .await
            },
            child.wait(),
        )
    };
    let Ok((sent, received, status)) =
        tokio::time::timeout(Duration::from_secs(20), transfer).await
    else {
        let _ = child.kill().await;
        return Err(Error::Invalid);
    };
    if !status.map_err(|_| Error::Unavailable)?.success() {
        // A codec panic, allocation failure or CPU limit is local to this child.
        return Err(Error::Invalid);
    }
    if received.is_err() || reply.len() > MAX_REPLY {
        return Err(Error::Unavailable);
    }
    let decoded = read_reply(&reply)?;
    sent.map_err(|_| Error::Unavailable)?;
    Ok(decoded)
}

#[cfg(test)]
pub(crate) async fn transform(input: &[u8]) -> Result<CoverImage, Error> {
    cover_image::process(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_worker_reply_checks_variant_bounds_and_framing() {
        let mut reply = vec![0];
        for (width, height, webp) in [
            (3_u32, 2_u32, b"small".as_slice()),
            (6, 4, b"large".as_slice()),
        ] {
            reply.extend(width.to_le_bytes());
            reply.extend(height.to_le_bytes());
            reply.extend((webp.len() as u32).to_le_bytes());
            reply.extend(webp);
        }
        assert_eq!(read_reply(&reply).unwrap().display.webp, b"large");
        assert_eq!(
            read_reply(&reply[..reply.len() - 1]).err(),
            Some(Error::Unavailable)
        );
        reply.push(0);
        assert_eq!(read_reply(&reply).err(), Some(Error::Unavailable));
        for error in [
            Error::Format,
            Error::Invalid,
            Error::Dimensions,
            Error::Unavailable,
        ] {
            let code = error as u8;
            assert_eq!(read_reply(&[code]).err().map(|e| e as u8), Some(code));
        }
    }
}
