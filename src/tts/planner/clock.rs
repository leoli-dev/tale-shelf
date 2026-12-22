//! 为 Qwen 处理钟点读法。仅有冒号不足以判断时间。只修改最终发送的片段，
//! 保持原文偏移和读音规则不变。

fn decimal(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        '０'..='９' => Some((c as u32 - '０' as u32) as u8),
        _ => None,
    }
}

fn digits(chars: &[char]) -> Option<u8> {
    match *chars {
        [a] => decimal(a),
        [a, b] => Some(10 * decimal(a)? + decimal(b)?),
        _ => None,
    }
}

fn in_context(text: &[char], start: usize, end: usize) -> bool {
    let before = text[..start].iter().rev().find(|c| !c.is_whitespace());
    let after = text[end..].iter().find(|c| !c.is_whitespace());
    // No dates, identifiers, time codes, durations or nested fields.
    let joined = |c: &char| c.is_numeric() || c.is_ascii_alphabetic() || ":：/／_－-".contains(*c);
    if before.is_some_and(joined)
        || after.is_some_and(|c| joined(c) || "分秒点點".contains(*c))
        || (matches!(text.get(end), Some('.' | '．'))
            && text.get(end + 1).is_some_and(|c| c.is_numeric()))
    {
        return false;
    }
    let left = text[start.saturating_sub(6)..start]
        .iter()
        .collect::<String>();
    let left = left.trim_end();
    let right = text[end..].iter().take(6).collect::<String>();
    let right = right.trim_start();
    let day = [
        "凌晨",
        "早上",
        "早晨",
        "清晨",
        "上午",
        "中午",
        "下午",
        "傍晚",
        "晚上",
        "今晚",
        "明早",
        "午夜",
        "昨晚",
        "明晚",
        "北京时间",
        "北京時間",
    ];
    let event = [
        "发车", "發車", "到站", "起飞", "起飛", "抵达", "抵達", "到达", "到達", "开门", "開門",
        "散场", "散場", "开演", "開演", "出发", "出發",
    ];
    day.iter().any(|word| left.ends_with(word))
        || (left.ends_with(['在', '于', '於']) && event.iter().any(|w| right.starts_with(w)))
}

fn number(n: u8, pad: bool, out: &mut String) {
    const NUM: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    if pad && n < 10 {
        out.push('零');
    }
    if n >= 20 {
        out.push(NUM[usize::from(n / 10)]);
    }
    if n >= 10 {
        out.push('十');
    }
    if n < 10 || !n.is_multiple_of(10) {
        out.push(NUM[usize::from(n % 10)]);
    }
}

pub(super) fn spoken(text: &str) -> Option<String> {
    if !text.contains([':', '：']) {
        return None;
    }
    let chars: Vec<_> = text.chars().collect();
    let mut copy = String::new();
    let mut from = 0;
    for (i, c) in chars.iter().enumerate() {
        if !matches!(c, ':' | '：') || i <= from || i + 3 > chars.len() {
            continue;
        }
        let start = if i >= 2 && decimal(chars[i - 2]).is_some() {
            i - 2
        } else {
            i - 1
        };
        let end = i + 3;
        let (Some(hour), Some(minute)) = (digits(&chars[start..i]), digits(&chars[i + 1..end]))
        else {
            continue;
        };
        if start < from || hour > 23 || minute > 59 || !in_context(&chars, start, end) {
            continue;
        }
        copy.extend(&chars[from..start]);
        number(hour, false, &mut copy);
        copy.push('点');
        if minute == 0 {
            copy.push('整');
        } else {
            number(minute, true, &mut copy);
            copy.push('分');
        }
        from = end;
    }
    if from == 0 {
        return None;
    }
    copy.extend(&chars[from..]);
    Some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_times_and_no_other_numerals_change() {
        for (raw, expected) in [
            ("闹钟定在早上6:05。", "闹钟定在早上六点零五分。"),
            ("末班车将在19:30发车。", "末班车将在十九点三十分发车。"),
            (
                "凌晨00:05来电，上午 ８：００ 开门。",
                "凌晨零点零五分来电，上午 八点整 开门。",
            ),
            ("列车将于11:15到站。", "列车将于十一点十五分到站。"),
            ("电影在22：45散场。", "电影在二十二点四十五分散场。"),
            (
                "比分1:12，昨晚23:59看完。",
                "比分1:12，昨晚二十三点五十九分看完。",
            ),
        ] {
            assert_eq!(spoken(raw).as_deref(), Some(expected));
            assert_eq!(spoken(expected), None);
        }
        for raw in [
            "1:20",
            "比分1:12",
            "按1:12混合",
            "用时1:30",
            "播放时间1:30",
            "第10章3:16",
            "她说：今晚8:7",
            "明早6:05:10",
            "早晨8:00.5",
            "晚上8:15分",
            "凌晨1:05秒",
            "晚上24:01",
            "上午09:60",
            "下午012:30",
            "早上12:300",
            "今晚7:30pm",
            "比分在1:12时反超",
            "IP 127.0.0.1:80",
            "A6:05到站",
            "上午8:00-9:00",
        ] {
            assert_eq!(spoken(raw), None, "{raw}");
        }
    }
}
