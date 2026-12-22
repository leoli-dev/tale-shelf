//! 从标准输入读取原始 PCM 数据进行离线复现，无需文件名或元数据。
mod signal;
use std::{
    io::{self, Read},
    sync::atomic::AtomicBool,
};
fn main() -> io::Result<()> {
    let mut input = Vec::new();
    let limit = 48000 * 600;
    io::stdin().take(limit + 1).read_to_end(&mut input)?;
    if input.is_empty() || input.len() % 2 != 0 || input.len() as u64 > limit {
        return Err(io::Error::other("invalid PCM"));
    }
    let report = signal::analyze(&input, None, &[], &AtomicBool::new(false)).unwrap();
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}
