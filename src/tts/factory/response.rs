//! 任务响应可能为原文每个码点附带一条问题。用严格类型解码器流式处理响应，
//! 即使在待发队列查询时原章节可能已被删除也按此规则处理。
use super::{check_type, network, task::WireTask, Error};
use axum::body::Bytes;
use reqwest::Response;
use std::io::{self, BufReader, Read};
use tokio::sync::mpsc;

// Matches the library revision ceiling. One issue per character with all
// Factory reason codes fits in 192 bytes plus fixed task/manifest overhead.
pub(super) const MAX_ISSUES: usize = 500_000;

struct Chunks {
    rx: mpsc::Receiver<Bytes>,
    chunk: Bytes,
}

impl Read for Chunks {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.chunk.is_empty() {
            let Some(chunk) = self.rx.blocking_recv() else {
                return Ok(0);
            };
            self.chunk = chunk;
        }
        let n = out.len().min(self.chunk.len());
        out[..n].copy_from_slice(&self.chunk.split_to(n));
        Ok(n)
    }
}

// Bound serde_json's scratch buffer independently of the wire size. There
// are no free-text fields. Count raw bytes across arbitrary HTTP boundaries,
// including escapes. Serde remains responsible for all syntax validation.
#[derive(Default)]
struct TokenLimit {
    quoted: bool,
    escaped: bool,
    len: usize,
}

impl TokenLimit {
    fn check(&mut self, bytes: &[u8]) -> Result<(), Error> {
        for &b in bytes {
            if self.escaped {
                self.escaped = false;
            } else if b == b'"' {
                self.quoted = !self.quoted;
                self.len = 0;
            } else if self.quoted {
                self.escaped = b == b'\\';
            } else if b.is_ascii_whitespace() || b"{}[],:".contains(&b) {
                self.len = 0;
            }
            self.len += 1;
            if self.len > 1024 {
                return Err(Error::TooLarge);
            }
        }
        Ok(())
    }
}

pub(super) async fn task(mut response: Response, chars: usize) -> Result<WireTask, Error> {
    check_type(response.headers(), "application/json")?;
    let mut remaining = (4 << 20).max(8192 + chars.min(MAX_ISSUES) * 192);
    if response
        .content_length()
        .is_some_and(|len| len > remaining as u64)
    {
        return Err(Error::TooLarge);
    }
    let (tx, rx) = mpsc::channel(2);
    let parser = tokio::task::spawn_blocking(move || {
        serde_json::from_reader(BufReader::new(Chunks {
            rx,
            chunk: Bytes::new(),
        }))
    });
    let mut tokens = TokenLimit::default();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        remaining = remaining.checked_sub(chunk.len()).ok_or(Error::TooLarge)?;
        tokens.check(&chunk)?;
        if tx.send(chunk).await.is_err() {
            break;
        }
    }
    drop(tx);
    parser.await.map_err(|_| Error::Transport)?.map_err(|e| {
        // A close-delimited response may be interrupted without a framing
        // error. A partial upload response still requires a same-key GET.
        if e.is_eof() {
            Error::Transport
        } else {
            Error::Protocol
        }
    })
}
