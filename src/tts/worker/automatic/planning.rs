use super::*;
use planner::{Phrasing, Policy, READING_WINDOW};
use unicode_segmentation::UnicodeSegmentation;

// The range is in revision scalars. Windows partition model input only,
// never the audio plan, which must see quotes, seeds and readings globally.
fn windows(text: &str) -> Result<Vec<(usize, &str)>> {
    let mut result = Vec::new();
    let (mut byte, mut start, mut len) = (0, 0, 0);
    for (at, cluster) in text.grapheme_indices(true) {
        let size = cluster.chars().count();
        if size > READING_WINDOW {
            return Err(Stop::Changed.into());
        }
        if len + size > READING_WINDOW {
            result.push((start, &text[byte..at]));
            start += len;
            byte = at;
            len = 0;
        }
        len += size;
    }
    result.push((start, &text[byte..]));
    Ok(result)
}

fn append(layout: &mut Phrasing, local: Phrasing, offset: usize, len: usize) -> Result<()> {
    // Validate replayed offsets before translating them. Ordered, disjoint
    // windows then guarantee ordered boundaries within the revision.
    if !local.valid_window(len) {
        return Err(Stop::Changed.into());
    }
    layout
        .protect
        .extend(local.protect.into_iter().map(|x| offset + x));
    layout
        .prefer
        .extend(local.prefer.into_iter().map(|x| offset + x));
    Ok(())
}

impl Task<'_> {
    pub(super) async fn plan(
        self,
        original: Policy,
        text: String,
        rev: &str,
    ) -> Result<(Policy, usize, Option<String>)> {
        let settings = self.settings().await?;
        let manual = original.cosy_readings.as_deref().unwrap_or_default();
        let room = manual.lines().filter(|s| !s.trim().is_empty()).count() < 32;
        let ranges = windows(&text)?;
        let multiple = ranges.len() > 1;
        let mut proposed = original.clone();
        let mut layout = Phrasing::default();
        let mut lines = Vec::new();
        for (i, (start, source)) in ranges.into_iter().enumerate() {
            let len = source.chars().count();
            let task = Task {
                ordinal: -(i as i64) - 1,
                ..self
            };
            let fingerprint = |stage: &str| -> Result<String> {
                // Old single-pass reservations must replay their original
                // digest and response type, including uncertain calls.
                Ok(if multiple {
                    digest(serde_json::to_vec(&(
                        "window-v1",
                        rev,
                        &original,
                        stage,
                        start,
                        start + len,
                        source,
                    ))?)
                } else {
                    digest(serde_json::to_vec(&(rev, source, &original))?)
                })
            };
            if let Some(w) = &settings {
                let annotate =
                    room && w.annotate.is_some() && (original.cosy_narration() || w.tones);
                let together = annotate && w.annotate == w.segment;
                if w.segment.is_some() {
                    let (local, items) = task
                        .call(0, "reading", &fingerprint("reading")?)
                        .run(|conn| async move {
                            automatic::planning(&conn, source, together.then_some(manual), true)
                                .await
                        })
                        .await?;
                    append(&mut layout, local, start, len)?;
                    lines.extend(items);
                }
                if annotate && !together {
                    let (_, items) = task
                        .call(0, "annotation", &fingerprint("annotation")?)
                        .run(|conn| async move {
                            automatic::planning(&conn, source, Some(manual), false).await
                        })
                        .await?;
                    lines.extend(items);
                }
            } else if room {
                let first = &original;
                let (local, count) = task
                    .call(0, "reading", &fingerprint("legacy")?)
                    .run(|conn| async move { automatic::annotate(&conn, first, source).await })
                    .await?;
                if let Some(p) = local.phrasing {
                    append(&mut layout, p, start, len)?;
                }
                if count > 0 {
                    let raw = local.cosy_readings.ok_or(Stop::Changed)?;
                    let hints = raw.strip_prefix(manual.trim()).ok_or(Stop::Changed)?.trim();
                    if hints.lines().count() != count {
                        return Err(Stop::Changed.into());
                    }
                    lines.extend(hints.lines().map(str::to_owned));
                }
            }
        }
        if !layout.protect.is_empty() || !layout.prefer.is_empty() {
            proposed.phrasing = Some(layout);
        }
        let permit = planner::SLOTS.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let manual = original.cosy_readings.as_deref().unwrap_or_default().trim();
            if multiple && !lines.is_empty() {
                lines = automatic::merge_windows(&text, manual, &lines).ok_or(Stop::Changed)?;
            }
            let mut expected = None;
            if !lines.is_empty() {
                let merged = std::iter::once(manual)
                    .chain(lines.iter().map(String::as_str))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if proposed.cosy_narration() {
                    proposed.cosy_readings = Some(merged.clone());
                }
                if settings.is_some() {
                    expected = Some(merged);
                }
            }
            // Never retain tone expectations for hints that failed the
            // actual speech plan (including frozen seed range validation).
            if proposed.plan(&text).is_ok() {
                Ok((proposed, lines.len(), expected))
            } else if original.plan(&text).is_ok() {
                Ok((original, 0, None))
            } else {
                Err(Stop::Changed.into())
            }
        })
        .await?
    }
}

#[test]
fn reading_windows_preserve_clusters_and_scalar_coordinates() {
    for size in [12160usize, 12161, 12398, 45057, 48641, 60000, 60801, 500000] {
        let text = "风".repeat(size);
        let slices = windows(&text).unwrap();
        assert_eq!(slices.len(), size.div_ceil(READING_WINDOW));
        assert_eq!(slices.iter().map(|x| x.1).collect::<String>(), text);
    }
    let text = format!("{}👩‍👩‍👧‍👦e\u{301}春天，风起", "甲".repeat(12159));
    let parts = windows(&text).unwrap();
    assert_eq!(parts[1], (12159, "👩‍👩‍👧‍👦e\u{301}春天，风起"));
    let mut layout = Phrasing::default();
    append(
        &mut layout,
        Phrasing {
            protect: vec![10],
            prefer: vec![12],
        },
        parts[1].0,
        parts[1].1.chars().count(),
    )
    .unwrap();
    assert_eq!(layout.protect, [12169]);
    assert_eq!(layout.prefer, [12171]);
}

#[test]
fn malformed_window_offsets_are_rejected_before_stitching() {
    for protect in [vec![0], vec![3, 2], vec![2, 2], vec![8], vec![usize::MAX]] {
        let local = Phrasing {
            protect,
            prefer: vec![],
        };
        assert!(append(&mut Phrasing::default(), local, READING_WINDOW, 8).is_err());
    }
}
