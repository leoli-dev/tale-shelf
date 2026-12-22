//! 比较口述数量时保留有意义的符号。只调整比较用的键，原文和合成输入保持不变。
use unicode_normalization::UnicodeNormalization;

fn digit(c: char) -> Option<char> {
    match c {
        '0'..='9' => Some(c),
        '〇' => Some('0'),
        '两' | '兩' => Some('2'),
        _ => "零一二三四五六七八九"
            .chars()
            .position(|d| d == c)
            .and_then(|d| char::from_digit(d as u32, 10)),
    }
}

// Normalize unambiguous quantities for ASR comparison only. Keep years,
// phone numbers and leading zeroes digit by digit. Leave ambiguous shorthand
// (such as 一千二) for listening instead of guessing its value.
fn quantity(chunk: &[char]) -> Option<String> {
    if let Some(digits) = chunk.iter().copied().map(digit).collect::<Option<String>>() {
        return Some(digits);
    }
    let (mut total, mut pending, mut previous) = (0, None, 10_000);
    let mut zero = false;
    for (i, &c) in chunk.iter().enumerate() {
        if let Some(d) = digit(c) {
            if pending.is_some() {
                return None;
            }
            let value = d.to_digit(10)?;
            if value == 0 {
                if total == 0 || zero {
                    return None;
                }
                zero = true;
            } else {
                pending = Some(value);
            }
            continue;
        }
        let factor = match c {
            '十' => 10,
            '百' => 100,
            '千' => 1000,
            _ => return None,
        };
        if factor >= previous {
            return None;
        }
        let count = pending
            .take()
            .or_else(|| (i == 0 && factor == 10).then_some(1))?;
        total += factor * count;
        previous = factor;
        zero = false;
    }
    if (pending.is_some() && previous > 10 && !zero) || (zero && pending.is_none()) {
        return None;
    }
    Some((total + pending.unwrap_or(0)).to_string())
}

fn numeric(c: char) -> bool {
    digit(c).is_some() || "十百千".contains(c)
}

// 1.5 and 15 share all their digits. Treat the loss of a single,
// value-changing marker as a contradiction only if everything else
// matches. A paraphrase such as 零下三度 still goes to listening.
pub(super) fn missing_marker(a: &[char], b: &[char]) -> bool {
    let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
    let delta = long.len() - short.len();
    if !(1..=3).contains(&delta) {
        return false;
    }
    let at = long.iter().zip(short).take_while(|(x, y)| x == y).count();
    let end = at + delta;
    if long[end..] != short[at..] {
        return false;
    }
    let left = long[..at].last().is_some_and(char::is_ascii_digit);
    let right = long.get(end).is_some_and(char::is_ascii_digit);
    match long[at..end] {
        ['负'] | ['百' | '千', '分', '之'] | ['0', '点'] => right && !left,
        ['点' | ':' | '/' | '-' | '−' | '×' | '÷'] => left && right,
        ['摄' | '华', '氏', '度'] => left,
        [sign] if "¥$€£±∓+<>≥≤≠≦≧".contains(sign) => right,
        _ => false,
    }
}

fn write_quantity(out: &mut Vec<char>, run: &[char]) {
    if let Some(value) = quantity(run) {
        out.extend(value.chars());
    } else {
        out.extend(run);
    }
}

// A colon can also separate scores, ratios or time codes. Only expand a
// valid H:MM or HH:MM in an explicit time context. Preserve other colons.
fn clock(text: &[char], i: usize, j: usize) -> Option<(u8, u8, usize)> {
    let sep = *text.get(j)?;
    if !matches!(sep, ':' | '点' | '點' | '时' | '時') {
        return None;
    }
    let prefix = text[i.saturating_sub(6)..i].iter().collect::<String>();
    let time = [
        "凌晨", "早上", "早晨", "清晨", "上午", "中午", "下午", "傍晚", "晚上", "今晚", "明早",
        "午夜", "早间", "昨晚", "明晚", "时间", "時間",
    ];
    if !time.iter().any(|s| prefix.trim_end().ends_with(s)) {
        return None;
    }
    let field = |s: &[char]| {
        let value = quantity(s)?;
        if value.len() > 2 {
            return None;
        }
        value.parse::<u8>().ok()
    };
    let h = field(&text[i..j])?;
    if h >= 24 {
        return None;
    }
    if sep != ':' && text.get(j + 1) == Some(&'半') {
        return Some((h, 30, j + 2));
    }
    let end = j + 1 + text[j + 1..].iter().take_while(|&&c| numeric(c)).count();
    let minutes = &text[j + 1..end];
    let has_unit = text.get(end) == Some(&'分');
    if sep == ':' {
        if minutes.len() != 2
            || !text[i..j].iter().chain(minutes).all(char::is_ascii_digit)
            || text.get(end) == Some(&':')
        {
            return None;
        }
    } else if !has_unit {
        return None;
    }
    let m = field(minutes)?;
    (m < 60).then_some((h, m, end + usize::from(has_unit)))
}

pub(super) fn folded(s: &str) -> Vec<char> {
    // Make the leading zero explicit before interpreting a sign or percent.
    // Keep dotted versions and identifiers out of this expansion.
    let mut text = Vec::new();
    let mut input = s.nfkc().flat_map(char::to_lowercase).peekable();
    while let Some(c) = input.next() {
        if c == '.'
            && input.peek().is_some_and(char::is_ascii_digit)
            && text
                .last()
                .is_none_or(|&x| !numeric(x) && !x.is_ascii_alphabetic() && !matches!(x, '.' | '_'))
        {
            text.push('0');
        }
        text.push(c);
    }
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if numeric(c) {
            let j = i + text[i..].iter().take_while(|&&c| numeric(c)).count();
            if let Some((hour, minute, end)) = clock(&text, i, j) {
                out.extend(format!("{hour}点{minute:02}分").chars());
                i = end;
                continue;
            }
            // Keep the fraction separate so 1.5 cannot match 15. Look ahead
            // over it so that a trailing percent applies to the whole number.
            let mut end = j;
            if matches!(text.get(j), Some('.' | '点' | '點')) {
                let fraction = text[j + 1..].iter().take_while(|&&c| numeric(c)).count();
                if fraction > 0 {
                    end = j + 1 + fraction;
                }
            }
            let unit = match text.get(end) {
                Some('%') => Some("百分之"),
                Some('‰') => Some("千分之"),
                _ => None,
            };
            if let Some(prefix) = unit {
                out.extend(prefix.chars());
            }
            if text[i..j] == ['百'] && text[..i].ends_with(&['百', '分', '之']) {
                out.extend(['1', '0', '0']);
            } else {
                write_quantity(&mut out, &text[i..j]);
            }
            if end > j {
                out.push('点');
                write_quantity(&mut out, &text[j + 1..end]);
            }
            i = end + usize::from(unit.is_some());
            continue;
        }
        if c.is_alphanumeric() {
            out.push(c);
        } else if !c.is_whitespace() {
            let before = text[..i]
                .iter()
                .rev()
                .find(|v| !v.is_whitespace())
                .is_some_and(|&v| numeric(v));
            let after = text[i + 1..]
                .iter()
                .find(|v| !v.is_whitespace())
                .is_some_and(|&v| numeric(v));
            // NFKC expands ℃ and ℉ into a degree sign and a letter.
            match c {
                '°' if before && matches!(text.get(i + 1), Some('c' | 'f')) => {
                    out.extend(
                        if text[i + 1] == 'c' {
                            "摄氏度"
                        } else {
                            "华氏度"
                        }
                        .chars(),
                    );
                    i += 1;
                }
                '-' | '−' if after && !before => out.push('负'),
                _ if (before || after) && "%‰°¥$€£±∓+-−×÷=<>≥≤≠≈≦≧~".contains(c) => {
                    out.push(c)
                }
                '⁄' | '∕' if before && after => out.push('/'),
                ',' if before
                    && after
                    && text[i + 1..]
                        .iter()
                        .take_while(|v| v.is_ascii_digit())
                        .count()
                        != 3 =>
                {
                    out.push(c)
                }
                '.' if after => out.push(c),
                _ if before && after && ":/—–∶、".contains(c) => out.push(c),
                _ => (),
            }
        }
        i += 1;
    }
    out
}
