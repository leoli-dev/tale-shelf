#![cfg(target_os = "linux")]

use image::{ImageEncoder, ImageFormat};
use std::{
    io::Write,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn worker() -> Child {
    Command::new(env!("CARGO_BIN_EXE_taleshelf"))
        .arg("internal-cover-decoder")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn convert(mut child: Child, input: &[u8]) -> Vec<u8> {
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    result.stdout
}

fn verify_variants(reply: &[u8], expect_alpha: bool) {
    assert_eq!(reply.first(), Some(&0));
    let mut cursor = &reply[1..];
    for (width, height) in [(320, 160), (640, 320)] {
        assert_eq!(cursor[..4], u32::to_le_bytes(width));
        assert_eq!(cursor[4..8], u32::to_le_bytes(height));
        let len = u32::from_le_bytes(cursor[8..12].try_into().unwrap()) as usize;
        let source =
            image::load_from_memory_with_format(&cursor[12..12 + len], ImageFormat::WebP).unwrap();
        assert_eq!((source.width(), source.height()), (width, height));
        assert_eq!(source.has_alpha(), expect_alpha);
        cursor = &cursor[12 + len..];
    }
    assert!(cursor.is_empty());
}

fn ffmpeg_picture(codec: &str, container: &str, frames: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("synthetic");
    let result = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x320:rate=2,format=rgba,colorchannelmixer=aa=0.5",
            "-frames:v",
            frames,
            "-threads",
            "1",
            "-c:v",
            codec,
            "-f",
            container,
        ])
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::read(file).unwrap()
}

#[test]
fn cover_worker_enforces_os_limits_and_decodes_ordinary_static_formats() {
    let child = worker();
    let limits_path = format!("/proc/{}/limits", child.id());
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let limits = std::fs::read_to_string(&limits_path).unwrap();
        let has = |resource: &str, value: &str| {
            limits
                .lines()
                .find_map(|line| line.strip_prefix(resource))
                .is_some_and(|limits| limits.split_whitespace().take(2).eq([value, value]))
        };
        if has("Max address space", "536870912")
            && has("Max cpu time", "15")
            && has("Max core file size", "0")
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "cover decoder did not apply resource limits"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let rgb = [200, 40, 20].repeat(640 * 320);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .write_image(&rgb, 640, 320, image::ExtendedColorType::Rgb8)
        .unwrap();
    verify_variants(&convert(child, &jpeg), false);
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&rgb, 640, 320, image::ExtendedColorType::Rgb8)
        .unwrap();
    verify_variants(&convert(worker(), &png), false);
    let mut lossless = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut lossless)
        .write_image(&rgb, 640, 320, image::ExtendedColorType::Rgb8)
        .unwrap();
    verify_variants(&convert(worker(), &lossless), false);
    let lossy_with_alpha = ffmpeg_picture("libwebp", "webp", "1");
    assert!(lossy_with_alpha.windows(4).any(|v| v == b"VP8 "));
    assert!(lossy_with_alpha.windows(4).any(|v| v == b"ALPH"));
    verify_variants(&convert(worker(), &lossy_with_alpha), true);
}

#[test]
fn cover_worker_rejects_animated_and_unsupported_formats() {
    let animation = ffmpeg_picture("libwebp_anim", "webp", "2");
    let apng = ffmpeg_picture("apng", "apng", "2");
    assert!(animation.windows(4).any(|v| v == b"ANIM"));
    assert!(apng.windows(4).any(|v| v == b"acTL"));
    for (name, unsupported) in [
        ("WebP", &animation[..]),
        ("APNG", &apng[..]),
        ("SVG", b"<svg/>".as_slice()),
    ] {
        assert_eq!(convert(worker(), unsupported), [1], "{name}");
    }
}
