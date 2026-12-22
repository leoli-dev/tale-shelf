//! 语音工厂各测试共用的原创中英混排样例。

/// 原文坐标。“录入：kid”位于第 7 行开头，
/// 其中 ASCII 单词占从 0 起算的 Unicode 码点范围 `43..46`，即第 44 至 46 个字符。
pub(crate) const KID_LINE: usize = 7;
pub(crate) const KID_START: usize = 43;
pub(crate) const KID_END: usize = 46;
pub(crate) const LONG_CHARS: usize = 4731;

pub(crate) fn long_mixed() -> String {
    let opening =
        "晨光落在书页上\n风从窗缝里吹过\n茶香慢慢散开\n楼下有人喊\n我合上旧书\n抬头看云\n";
    assert_eq!(opening.chars().count(), 40);
    let mut text = String::from(opening);
    text.push_str(
        "录入：kid，A.I. 助手检查了 USB 设备与 Qwen3-TTS 的日志，日期是 2026 年 6 月 5 日，时间 6:05。她把结果发到群里 📚。\n",
    );
    text.push_str("USB 与 Qwen3-TTS 使用笔记\n");
    text.push_str("第1章 晨读\n");
    let sentences = [
        "午后的光线落在桌面上，她把旧笔记本翻开，在页边写下几个小字。",
        "USB 线与充电器放在旁边，A.I. 助手提醒她检查接口，又把时间 6:05 记在便签上。",
        "窗外的树叶轻轻摇动，远处传来孩子们的说话声，空气里有淡淡的茶香。",
        "她读到一段关于 Qwen3-TTS 的说明，便用铅笔在 2026 年的日历上画了一个圈。",
        "傍晚的风带着凉意，她把书本摞好，关掉台灯，准备明天继续整理这些记录。",
        "桌上的水杯映出一小片光，她停下笔听了一会儿窗外的声音，然后继续往下读。",
    ];
    let mut index = 0;
    loop {
        let line: String = (0..6)
            .map(|offset| sentences[(index + offset) % sentences.len()])
            .collect();
        let current = text.chars().count();
        if current + line.chars().count() + 1 > LONG_CHARS.saturating_sub(30) {
            break;
        }
        text.push_str(&line);
        text.push('\n');
        index += 6;
    }
    let current = text.chars().count();
    let remaining = LONG_CHARS - current;
    let closing =
        "她把最后一页轻轻合上，又回头核对了纸上的英文缩写、数字和时间，窗外的天色已经暗下来。";
    let mut used = 0;
    while used < remaining {
        for c in closing.chars() {
            if used == remaining {
                break;
            }
            text.push(c);
            used += 1;
        }
    }
    assert_eq!(text.chars().count(), LONG_CHARS);
    text
}

pub(crate) fn long_lines(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (index, c) in chars.iter().enumerate() {
        if *c == '\n' {
            spans.push((start, index + 1));
            start = index + 1;
        }
    }
    if start < chars.len() {
        spans.push((start, chars.len()));
    }
    spans
}

pub(crate) fn line_of(text: &str, position: usize) -> usize {
    text.chars().take(position).filter(|&c| c == '\n').count() + 1
}
