use super::*;
#[test]
fn seed_preserves_utf16_and_stored_ms_without_retiming() {
    let t = seed(
        "中😀A",
        r#"[{"start_char":0,"end_char":2,"start_ms":0,"end_ms":1100},{"start_char":2,"end_char":3,"start_ms":1100,"end_ms":2500}]"#,
    );
    assert_eq!(
        t.chunks,
        vec![Span::new(0, 3, 0., 1.1), Span::new(3, 4, 1.1, 2.5)]
    );
    assert!(seed("abc", "[]").chunks.is_empty());
}
