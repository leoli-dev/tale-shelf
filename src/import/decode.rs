//! 对单个 TXT 做有大小限制的严格解码，规范化显示文本和朗读文本。自动探测只推荐候选编码，
//! 不能代替确认。
use encoding_rs::{BIG5, GB18030, UTF_16BE, UTF_16LE, UTF_8};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_SOURCE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_CODEPOINTS: usize = 2_000_000;
pub const NORMALIZATION_VERSION: &str = "newline-v1";
/// 使用 Unicode 16.0 的 `White_Space` 定义，结果标识包含处理策略版本。
pub const BLANK_LINES_NORMALIZATION_VERSION: &str = "newline-v1+blank-lines-unicode16-v1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NormalizationOptions {
    pub remove_blank_lines: bool,
}

// Frozen from Unicode 16.0 PropList.txt White_Space (25 code points).
// This is intentionally independent of the toolchain's Unicode tables.
pub(crate) fn unicode16_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{0085}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum SourceEncoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    Utf16Be,
    #[serde(rename = "gb18030")]
    Gb18030,
    #[serde(rename = "big5")]
    Big5,
}
impl SourceEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Gb18030 => "gb18030",
            Self::Big5 => "big5",
        }
    }
    pub(crate) fn decoder(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
            Self::Gb18030 => GB18030,
            Self::Big5 => BIG5,
        }
    }
    fn strip_bom(self, source: &[u8]) -> &[u8] {
        let bom: &[u8] = match self {
            Self::Utf8 => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            Self::Gb18030 | Self::Big5 => b"",
        };
        source.strip_prefix(bom).unwrap_or(source)
    }
}
const ENCODINGS: [SourceEncoding; 5] = [
    SourceEncoding::Utf8,
    SourceEncoding::Utf16Le,
    SourceEncoding::Utf16Be,
    SourceEncoding::Gb18030,
    SourceEncoding::Big5,
];

pub const IMPORT_MAX_BYTES: usize = 5 * 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub encoding: SourceEncoding,
    pub preview: String,
    pub replacement_count: usize,
}
#[derive(Serialize)]
pub struct ImportText {
    pub encoding: SourceEncoding,
    pub confident: bool,
    pub replacement_count: usize,
    pub factory_replacement_count: usize,
    pub candidates: Vec<Candidate>,
    pub text: Option<String>,
}
pub fn import_text(source: &[u8], requested: &str) -> super::Result<ImportText> {
    use super::{fail, invalid, prepare_text};
    use axum::http::StatusCode;
    if source.len() > IMPORT_MAX_BYTES {
        return Err(fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "FILE_TOO_LARGE",
            "TXT 文件不能超过 5 MiB",
        ));
    }
    let explicit = if requested == "auto" {
        None
    } else {
        Some(
            serde_json::from_value::<SourceEncoding>(serde_json::json!(requested))
                .map_err(|_| invalid())?,
        )
    };
    // Preserve the existing strict GB18030/Big5 candidate heuristic: if both
    // decode without errors there is no safe automatic choice.
    let detected = bom_encoding(source).or_else(|| {
        std::str::from_utf8(source)
            .ok()
            .map(|_| SourceEncoding::Utf8)
    });
    let legacy: Vec<_> = [SourceEncoding::Gb18030, SourceEncoding::Big5]
        .into_iter()
        .filter(|enc| strict_text(source, *enc).is_ok())
        .collect();
    let encoding = explicit
        .or(detected)
        .or_else(|| legacy.first().copied())
        .unwrap_or(SourceEncoding::Gb18030);
    let confident = explicit.is_some() || detected.is_some() || legacy.len() == 1;
    let candidates: Vec<Candidate> = if !confident {
        [SourceEncoding::Gb18030, SourceEncoding::Big5]
            .into_iter()
            .map(|enc| {
                let (text, _) = enc
                    .decoder()
                    .decode_without_bom_handling(enc.strip_bom(source));
                Candidate {
                    encoding: enc,
                    preview: text.chars().take(200).collect(),
                    replacement_count: text.chars().filter(|c| *c == '\u{fffd}').count(),
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let (text, factory_replacement_count) = if confident {
        let raw = strict_text(source, encoding).map_err(|_| {
            fail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "INVALID_ENCODING",
                "所选编码无法读取这个文件",
            )
        })?;
        let (text, count) = prepare_text(&raw)?;
        (Some(text), count)
    } else {
        (None, 0)
    };
    Ok(ImportText {
        encoding,
        confident,
        factory_replacement_count,
        replacement_count: candidates
            .iter()
            .find(|c| c.encoding == encoding)
            .map(|c| c.replacement_count)
            .unwrap_or(0),
        candidates,
        text,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    SourceTooLarge,
    MalformedSequence,
    ConflictingBom,
    TooManyCodepoints,
    NoValidEncoding,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectionWarning {
    ConfirmationRequired,
    InvalidBomEncoding,
    PossibleUnsupportedBom,
}
pub struct Detection {
    pub candidates: Vec<SourceEncoding>,
    pub suggested: SourceEncoding,
    pub warnings: Vec<DetectionWarning>,
}

fn bom_encoding(source: &[u8]) -> Option<SourceEncoding> {
    if source.starts_with(b"\xef\xbb\xbf") {
        Some(SourceEncoding::Utf8)
    } else if source.starts_with(b"\xff\xfe") {
        Some(SourceEncoding::Utf16Le)
    } else if source.starts_with(b"\xfe\xff") {
        Some(SourceEncoding::Utf16Be)
    } else {
        None
    }
}
fn strict_text(
    source: &[u8],
    encoding: SourceEncoding,
) -> Result<std::borrow::Cow<'_, str>, DecodeError> {
    encoding
        .decoder()
        .decode_without_bom_handling_and_without_replacement(encoding.strip_bom(source))
        .ok_or(DecodeError::MalformedSequence)
}

/// 返回能严格解码的候选项。没有有效 BOM 时，推荐编码只用于预览，调用方必须确认，
/// 也可明确重选。
pub fn detect(source: &[u8]) -> Result<Detection, DecodeError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(DecodeError::SourceTooLarge);
    }
    let mut candidates = Vec::new();
    for encoding in ENCODINGS {
        if strict_text(source, encoding).is_ok() {
            candidates.push(encoding);
        }
    }
    let bom = bom_encoding(source);
    let suggested = bom
        .filter(|enc| candidates.contains(enc))
        .or_else(|| candidates.first().copied())
        .ok_or(DecodeError::NoValidEncoding)?;
    let mut warnings = Vec::new();
    let possible_utf32 =
        source.starts_with(b"\xff\xfe\x00\x00") || source.starts_with(b"\x00\x00\xfe\xff");
    if possible_utf32 {
        warnings.push(DetectionWarning::PossibleUnsupportedBom);
    }
    if bom.is_some() && bom != Some(suggested) {
        warnings.push(DetectionWarning::InvalidBomEncoding);
    }
    if bom != Some(suggested) || possible_utf32 {
        warnings.push(DetectionWarning::ConfirmationRequired);
    }
    Ok(Detection {
        candidates,
        suggested,
        warnings,
    })
}

#[derive(Serialize)]
pub struct MappingSpan {
    pub display_start_cp: usize,
    pub display_end_cp: usize,
    pub spoken_start_cp: usize,
    pub spoken_end_cp: usize,
    pub kind: &'static str,
}
#[derive(Serialize)]
pub struct Mapping {
    pub schema_version: u32,
    pub display_sha256: String,
    pub spoken_sha256: String,
    pub spans: Vec<MappingSpan>,
}
// No Debug implementation: these values contain private source text.
pub struct NormalizedText {
    pub source_encoding: SourceEncoding,
    pub source_sha256: String,
    pub display: String,
    pub spoken: String,
    pub display_length_cp: usize,
    pub spoken_length_cp: usize,
    pub display_sha256: String,
    pub spoken_sha256: String,
    pub normalization_version: &'static str,
    pub mapping: Mapping,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// 即使已探测编码也必须明确选择，禁止以有损解码回退。
pub fn decode(source: &[u8], encoding: SourceEncoding) -> Result<NormalizedText, DecodeError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(DecodeError::SourceTooLarge);
    }
    if bom_encoding(source).is_some_and(|bom| bom != encoding) {
        return Err(DecodeError::ConflictingBom);
    }
    let decoded = strict_text(source, encoding)?;
    // Limit applies before CRLF contraction as well as after it.
    if decoded.chars().take(MAX_CODEPOINTS + 1).count() > MAX_CODEPOINTS {
        return Err(DecodeError::TooManyCodepoints);
    }
    let mut display = String::with_capacity(decoded.len());
    let mut chars = decoded.chars().peekable();
    let mut count = 0;
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            display.push('\n');
        } else {
            display.push(ch);
        }
        count += 1;
    }
    let display_sha256 = digest(display.as_bytes());
    let spoken = display.clone();
    let spoken_sha256 = display_sha256.clone();
    let spans = if count == 0 {
        Vec::new()
    } else {
        vec![MappingSpan {
            display_start_cp: 0,
            display_end_cp: count,
            spoken_start_cp: 0,
            spoken_end_cp: count,
            kind: "copy",
        }]
    };
    let mapping = Mapping {
        schema_version: 1,
        display_sha256: display_sha256.clone(),
        spoken_sha256: spoken_sha256.clone(),
        spans,
    };
    Ok(NormalizedText {
        source_encoding: encoding,
        source_sha256: digest(source),
        display,
        spoken,
        display_length_cp: count,
        spoken_length_cp: count,
        display_sha256,
        spoken_sha256,
        normalization_version: NORMALIZATION_VERSION,
        mapping,
    })
}

/// 严格解码并按换行和 BOM 规则处理后，按需执行转换。映射从显示文本指向朗读文本。
/// 原文件摘要覆盖全部输入字节，包含原始 BOM。
pub fn decode_with_options(
    source: &[u8],
    encoding: SourceEncoding,
    options: NormalizationOptions,
) -> Result<NormalizedText, DecodeError> {
    let mut doc = decode(source, encoding)?;
    if !options.remove_blank_lines {
        return Ok(doc);
    }
    let mut display = String::with_capacity(doc.display.len());
    for line in doc.display.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if !content.chars().all(unicode16_whitespace) {
            display.push_str(line);
        }
    }
    let count = display.chars().count();
    let hash = digest(display.as_bytes());
    let spans = if count == 0 {
        Vec::new()
    } else {
        vec![MappingSpan {
            display_start_cp: 0,
            display_end_cp: count,
            spoken_start_cp: 0,
            spoken_end_cp: count,
            kind: "copy",
        }]
    };
    doc.display = display;
    doc.spoken = doc.display.clone();
    doc.display_length_cp = count;
    doc.spoken_length_cp = count;
    doc.display_sha256 = hash.clone();
    doc.spoken_sha256 = hash.clone();
    doc.normalization_version = BLANK_LINES_NORMALIZATION_VERSION;
    doc.mapping = Mapping {
        schema_version: 1,
        display_sha256: hash.clone(),
        spoken_sha256: hash,
        spans,
    };
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_detects_bom_utf8_gb18030_big5_utf16() {
        for (source, encoding, text) in [
            (b"\xef\xbb\xbfabc\r\n".to_vec(), "utf-8", "abc\n"),
            ("合成😀".as_bytes().to_vec(), "utf-8", "合成😀"),
            (b"\xff\xfe\x32\x75".to_vec(), "utf-16le", "甲"),
            (b"\xfe\xff\x75\x32".to_vec(), "utf-16be", "甲"),
            (
                b"\xd6\xd0\xce\xc4\x95\x34\xb2\x35\x94\x39\xfc\x36".to_vec(),
                "gb18030",
                "中文𠮷😀",
            ),
        ] {
            let decoded = import_text(&source, "auto").unwrap();
            assert!(decoded.confident);
            assert_eq!(decoded.encoding.as_str(), encoding);
            assert_eq!(decoded.text.as_deref(), Some(text));
        }
        let uncertain = import_text(&b"\xc1\x63\xc5\xe9".repeat(300), "auto").unwrap();
        assert!(!uncertain.confident);
        assert!(uncertain.text.is_none());
        assert!(uncertain
            .candidates
            .iter()
            .all(|c| c.preview.chars().count() <= 200));
        assert_eq!(
            import_text(b"\xc1\x63\xc5\xe9", "big5")
                .unwrap()
                .text
                .as_deref(),
            Some("繁體")
        );
        assert!(import_text(b"\xff", "utf-8").is_err());
        assert!(import_text(&vec![b'a'; IMPORT_MAX_BYTES + 1], "auto").is_err());
    }

    #[test]
    fn utf8_bom_newlines_hashes_and_codepoint_mapping() {
        let input = b"\xef\xbb\xbfA\r\n\xf0\x9f\x98\x80e\xcc\x81\r";
        let doc = decode(input, SourceEncoding::Utf8).unwrap();
        assert_eq!(doc.display, "A\n😀e\u{301}\n");
        assert_eq!(doc.spoken, doc.display);
        assert_eq!(doc.source_encoding.as_str(), "utf-8");
        assert_eq!(
            doc.source_sha256,
            "dcb4860018ed00e72cef144e35fcf51eb93867e0bb71be0f243f86e923920197"
        );
        assert_eq!(
            doc.display_sha256,
            "0caae285c60e659a4cd470568a9eeb27e956835440df24399968fd3ef3b6c6dc"
        );
        assert_eq!(doc.spoken_sha256, doc.display_sha256);
        assert_eq!(doc.display_length_cp, 6);
        assert_eq!(doc.spoken_length_cp, 6);
        let map = serde_json::to_value(doc.mapping).unwrap();
        assert_eq!(map["schema_version"], 1);
        assert_eq!(map["display_sha256"], doc.display_sha256);
        assert_eq!(map["spoken_sha256"], doc.spoken_sha256);
        assert_eq!(
            map["spans"][0],
            serde_json::json!({"display_start_cp":0,"display_end_cp":6,"spoken_start_cp":0,"spoken_end_cp":6,"kind":"copy"})
        );
        assert_eq!(doc.normalization_version, NORMALIZATION_VERSION);
    }

    #[test]
    fn utf16_both_endiannesses_and_unpaired_surrogates() {
        for encoding in [SourceEncoding::Utf16Le, SourceEncoding::Utf16Be] {
            for with_bom in [false, true] {
                let mut bytes = Vec::new();
                if with_bom {
                    bytes.extend_from_slice(if encoding == SourceEncoding::Utf16Le {
                        b"\xff\xfe"
                    } else {
                        b"\xfe\xff"
                    });
                }
                for u in "甲😀\r\n乙".encode_utf16() {
                    bytes.extend_from_slice(&if encoding == SourceEncoding::Utf16Le {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    });
                }
                let doc = decode(&bytes, encoding).unwrap();
                assert_eq!(doc.display, "甲😀\n乙");
                assert_eq!(doc.display_length_cp, 4);
                if with_bom {
                    let found = detect(&bytes).unwrap();
                    assert_eq!(found.suggested, encoding);
                    assert!(found.warnings.is_empty());
                }
            }
        }
        assert!(matches!(
            decode(b"\x00", SourceEncoding::Utf16Le),
            Err(DecodeError::MalformedSequence)
        ));
        assert!(matches!(
            decode(b"\x00\xd8", SourceEncoding::Utf16Le),
            Err(DecodeError::MalformedSequence)
        ));
        assert!(matches!(
            decode(b"\xd8\x00", SourceEncoding::Utf16Be),
            Err(DecodeError::MalformedSequence)
        ));
    }

    #[test]
    fn explicit_encoding_rejects_conflicting_bom() {
        for (source, bom_encoding) in [
            (&b"\xef\xbb\xbfhello"[..], SourceEncoding::Utf8),
            (&b"\xff\xfeh\x00"[..], SourceEncoding::Utf16Le),
            (&b"\xfe\xff\x00h"[..], SourceEncoding::Utf16Be),
        ] {
            assert!(decode(source, bom_encoding).is_ok());
            for encoding in ENCODINGS {
                if encoding != bom_encoding {
                    assert!(matches!(
                        decode(source, encoding),
                        Err(DecodeError::ConflictingBom)
                    ));
                }
            }
        }
    }

    #[test]
    fn chinese_encodings_strict_and_reselectable() {
        let gb = b"\xd6\xd0\xce\xc4\x95\x34\xb2\x35\x94\x39\xfc\x36";
        assert_eq!(
            decode(gb, SourceEncoding::Gb18030).unwrap().display,
            "中文𠮷😀"
        );
        let big = b"\xc1\x63\xc5\xe9";
        assert_eq!(decode(big, SourceEncoding::Big5).unwrap().display, "繁體");
        let auto = detect(big).unwrap();
        assert!(auto.candidates.contains(&SourceEncoding::Big5));
        assert!(auto
            .warnings
            .contains(&DetectionWarning::ConfirmationRequired));
        assert!(matches!(
            decode(b"\xf0\x9f\x98", SourceEncoding::Utf8),
            Err(DecodeError::MalformedSequence)
        ));
        assert!(matches!(
            decode(b"\x81\x30", SourceEncoding::Gb18030),
            Err(DecodeError::MalformedSequence)
        ));
        assert!(matches!(
            decode(b"\x81", SourceEncoding::Big5),
            Err(DecodeError::MalformedSequence)
        ));
        let ascii = detect(b"plain").unwrap();
        assert_eq!(ascii.suggested, SourceEncoding::Utf8);
        assert!(ascii
            .warnings
            .contains(&DetectionWarning::ConfirmationRequired));
        assert!(ascii.candidates.contains(&SourceEncoding::Big5));
        let bom = detect(b"\xef\xbb\xbfhello").unwrap();
        assert_eq!(bom.suggested, SourceEncoding::Utf8);
        assert!(bom.warnings.is_empty());
        let maybe_utf32 = detect(b"\xff\xfe\x00\x00a\x00\x00\x00").unwrap();
        assert!(maybe_utf32
            .warnings
            .contains(&DetectionWarning::PossibleUnsupportedBom));
        assert!(maybe_utf32
            .warnings
            .contains(&DetectionWarning::ConfirmationRequired));
    }

    #[test]
    fn source_and_codepoint_limits_apply_before_newline_contraction() {
        let source_at_limit = vec![b'a'; MAX_SOURCE_BYTES];
        assert!(matches!(
            decode(&source_at_limit, SourceEncoding::Utf8),
            Err(DecodeError::TooManyCodepoints)
        ));
        let mut source_over = source_at_limit;
        source_over.push(b'a');
        assert!(matches!(
            decode(&source_over, SourceEncoding::Utf8),
            Err(DecodeError::SourceTooLarge)
        ));
        assert!(matches!(
            detect(&source_over),
            Err(DecodeError::SourceTooLarge)
        ));
        let at_cp = "字".repeat(MAX_CODEPOINTS);
        assert_eq!(
            decode(at_cp.as_bytes(), SourceEncoding::Utf8)
                .unwrap()
                .display_length_cp,
            MAX_CODEPOINTS
        );
        let over_cp = format!("{at_cp}字");
        assert!(matches!(
            decode(over_cp.as_bytes(), SourceEncoding::Utf8),
            Err(DecodeError::TooManyCodepoints)
        ));
        let contracted = "\r\n".repeat(MAX_CODEPOINTS / 2 + 1);
        assert!(matches!(
            decode(contracted.as_bytes(), SourceEncoding::Utf8),
            Err(DecodeError::TooManyCodepoints)
        ));
    }

    #[test]
    fn repeated_million_codepoints_stay_intact_and_empty_maps_cleanly() {
        let line = "重复😀e\u{301}\n";
        let original = line.repeat(200_000);
        let expected = original.chars().count();
        assert!((1_000_000..=MAX_CODEPOINTS).contains(&expected));
        let doc = decode(original.as_bytes(), SourceEncoding::Utf8).unwrap();
        assert_eq!(doc.display, original);
        assert_eq!(doc.display_length_cp, expected);
        assert_eq!(doc.mapping.spans.len(), 1);
        assert_eq!(doc.mapping.spans[0].display_end_cp, expected);
        let empty = decode(b"", SourceEncoding::Utf8).unwrap();
        assert!(empty.mapping.spans.is_empty());
        assert_eq!(empty.display_length_cp, 0);
    }
}

#[cfg(test)]
mod blank_line_tests {
    use super::*;
    fn clean(s: &str) -> NormalizedText {
        decode_with_options(
            s.as_bytes(),
            SourceEncoding::Utf8,
            NormalizationOptions {
                remove_blank_lines: true,
            },
        )
        .unwrap()
    }
    fn check_mapping(doc: &NormalizedText) {
        assert_eq!(doc.display, doc.spoken);
        let count = doc.display.chars().count();
        assert_eq!(doc.display_length_cp, count);
        assert_eq!(doc.spoken_length_cp, count);
        assert_eq!(doc.display_sha256, digest(doc.display.as_bytes()));
        assert_eq!(doc.spoken_sha256, doc.display_sha256);
        assert_eq!(doc.mapping.display_sha256, doc.display_sha256);
        assert_eq!(doc.mapping.spoken_sha256, doc.spoken_sha256);
        if count == 0 {
            assert!(doc.mapping.spans.is_empty());
        } else {
            assert_eq!(doc.mapping.spans.len(), 1);
            let span = &doc.mapping.spans[0];
            assert_eq!(
                (
                    span.display_start_cp,
                    span.display_end_cp,
                    span.spoken_start_cp,
                    span.spoken_end_cp,
                    span.kind
                ),
                (0, count, 0, count, "copy")
            );
        }
    }
    #[test]
    fn default_keeps_old_bytes_hash_version_and_mapping() {
        let source = b"\xef\xbb\xbfA\r\n \r\n\xf0\x9f\x98\x80\r";
        let original = decode(source, SourceEncoding::Utf8).unwrap();
        let unchanged = decode_with_options(
            source,
            SourceEncoding::Utf8,
            NormalizationOptions::default(),
        )
        .unwrap();
        assert_eq!(unchanged.display, original.display);
        assert_eq!(unchanged.spoken, original.spoken);
        assert_eq!(unchanged.source_sha256, original.source_sha256);
        assert_eq!(unchanged.display_sha256, original.display_sha256);
        assert_eq!(unchanged.normalization_version, NORMALIZATION_VERSION);
        assert_eq!(
            serde_json::to_vec(&unchanged.mapping).unwrap(),
            serde_json::to_vec(&original.mapping).unwrap()
        );
        let clean = decode_with_options(
            source,
            SourceEncoding::Utf8,
            NormalizationOptions {
                remove_blank_lines: true,
            },
        )
        .unwrap();
        assert_eq!(clean.display, "A\n😀\n");
        assert_eq!(clean.source_sha256, original.source_sha256);
        assert_eq!(
            clean.normalization_version,
            BLANK_LINES_NORMALIZATION_VERSION
        );
        check_mapping(&clean);
    }
    #[test]
    fn unicode_16_white_space_is_frozen_and_nonblank_characters_are_kept() {
        let chars: Vec<char> = (0..=0x3000)
            .filter_map(char::from_u32)
            .filter(|c| unicode16_whitespace(*c))
            .collect();
        assert_eq!(chars.len(), 25);
        let expected:Vec<char>="\u{9}\u{a}\u{b}\u{c}\u{d}\u{20}\u{85}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}".chars().collect();
        assert_eq!(chars, expected);
        let input = "\u{feff}\r\n\u{a0}\u{3000}\r  A \r\n\u{200b}\n\u{feff}\n\0\n😀 e\u{301}\n \t";
        let doc = clean(input);
        assert_eq!(doc.display, "  A \n\u{200b}\n\u{feff}\n\0\n😀 e\u{301}\n");
        assert_eq!(doc.source_sha256, digest(input.as_bytes()));
        check_mapping(&doc);
    }
    #[test]
    fn boundaries_empty_all_blank_and_retained_terminators() {
        for input in ["", "\n", " \r\n\u{a0}\r\n", "\r\n\r"] {
            let doc = clean(input);
            assert_eq!(doc.display, "");
            check_mapping(&doc);
        }
        for (input, expected) in [
            (" a ", " a "),
            ("\nkeep\n\n", "keep\n"),
            ("a\n \nb", "a\nb"),
            ("a\n \n b \n\n", "a\n b \n"),
        ] {
            let doc = clean(input);
            assert_eq!(doc.display, expected);
            check_mapping(&doc);
        }
    }
    #[test]
    fn synthetic_line_partition_and_two_million_codepoints() {
        let mut source = String::new();
        let mut expected = String::new();
        for n in 0..3000 {
            let line = match n % 4 {
                0 => "\u{2009}\n",
                1 => "x\n",
                2 => " 😀 \n",
                _ => "\u{200b}\n",
            };
            source.push_str(line);
            if n % 4 != 0 {
                expected.push_str(line);
            }
        }
        let doc = clean(&source);
        assert_eq!(doc.display, expected);
        assert_eq!(doc.source_sha256, digest(source.as_bytes()));
        check_mapping(&doc);
        let maximal = format!("{}😀", " ".repeat(MAX_CODEPOINTS - 1));
        let doc = clean(&maximal);
        assert_eq!(doc.display, maximal);
        check_mapping(&doc);
        let all_blank = " ".repeat(MAX_CODEPOINTS);
        let doc = clean(&all_blank);
        assert!(doc.display.is_empty());
        check_mapping(&doc);
        assert!(matches!(
            decode_with_options(
                " ".repeat(MAX_CODEPOINTS + 1).as_bytes(),
                SourceEncoding::Utf8,
                NormalizationOptions {
                    remove_blank_lines: true
                }
            ),
            Err(DecodeError::TooManyCodepoints)
        ));
    }
}
