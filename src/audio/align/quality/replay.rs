//! 为 `scripts/replay-quality.py` 适配标准输入，输出中不包含转写正文。
use super::{scan, RecToken, Scan};
use serde::Deserialize;

#[derive(Deserialize)]
struct Input {
    reference: String,
    product: Vec<RecToken>,
    pieces: Vec<RecToken>,
    local: Option<Local>,
}

#[derive(Deserialize)]
struct Local {
    time: f64,
    neg: String,
}

fn metrics(view: &str, pass: &Scan, other: &Scan) {
    println!(
        "metric {view} units={} recognized={} anchors={} candidates={} findings={}",
        pass.units,
        pass.recognized,
        pass.anchors,
        pass.findings
            .iter()
            .filter(|f| f.candidate(&other.findings))
            .count(),
        pass.findings.len()
    );
    for f in &pass.findings {
        let level = if f.candidate(&other.findings) {
            "candidate"
        } else {
            "review"
        };
        let extra = f
            .first_extra
            .map(|t| format!(" first_extra={t:.2}"))
            .unwrap_or_default();
        println!("metric {view} {level} {:?} utf16={:?} reference={} recognized={} net_gap={} points={:.2}..{:.2}{extra}",
            f.kind, f.utf16, f.reference, f.recognized, f.net_gap(), f.left, f.right);
    }
}

#[test]
#[ignore = "requires explicit offline ZIP replay"]
fn offline() {
    let Ok(input) = serde_json::from_reader::<_, Input>(std::io::stdin().lock()) else {
        panic!("invalid replay input");
    };
    let product = scan(&input.reference, &input.product);
    let pieces = scan(&input.reference, &input.pieces);
    metrics("product", &product, &pieces);
    metrics("pieces", &pieces, &product);
    // Exercise the production short-gap policy independently on both
    // recognition passes. These are review prompts, never error labels.
    let units = super::speech_text::units(&input.reference, None);
    for (view, tokens) in [("product", &input.product), ("pieces", &input.pieces)] {
        let duration = tokens.iter().map(|t| t.end.max(t.start)).fold(0., f64::max);
        if let Some(super::Outcome::Review(d)) = super::inspect_window(
            &units,
            super::Progress::default(),
            tokens,
            true,
            duration,
            true,
            || false,
        ) {
            println!("metric {view} narration review {d}");
        } else {
            println!("metric {view} narration no review cue");
        }
    }

    let longest = input
        .product
        .windows(2)
        .map(|w| w[1].start - w[0].start)
        .fold(0., f64::max);
    println!("metric product max_point_delta={longest:.2}");
    // A partial transcript has no token timestamps. Compare anchors in
    // a nominal six-second neighborhood only, never as a full third pass.
    if let Some(local) = input.local {
        let nearby: Vec<_> = input
            .product
            .into_iter()
            .filter(|t| (t.start - local.time).abs() <= 3.)
            .collect();
        let comparison = scan(&local.neg, &nearby);
        println!(
            "metric local review_only center={:.2} nearby_units={} local_units={} anchors={}",
            local.time, comparison.recognized, comparison.units, comparison.anchors
        );
    }
}
