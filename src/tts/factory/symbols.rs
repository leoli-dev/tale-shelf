//! 语音工厂保留半角方括号作注音，并保留两种提示标记序列。只在导入时修改用户文本。
use std::borrow::Cow;

pub(super) fn control(c: char) -> bool {
    c < ' ' && !matches!(c, '\t' | '\r' | '\n')
}

pub(super) fn marker(first: char, second: char) -> bool {
    matches!((first, second), ('<', '|') | ('|', '>'))
}

pub(super) fn bracket(c: char) -> Option<char> {
    match c {
        '[' => Some('【'),
        ']' => Some('】'),
        _ => None,
    }
}

/// 每个受影响码点只替换一次，以保留文本位置。`<|>` 共用的竖线只替换一次，普通的 `<`、
/// `|` 和 `>` 保持原状。
pub(crate) fn for_import(text: &str) -> (Cow<'_, str>, usize) {
    let mut output = String::new();
    let mut copied = 0;
    let mut count = 0;
    let mut chars = text.char_indices().peekable();
    let mut previous = None;
    while let Some((at, c)) = chars.next() {
        let replacement = if control(c) {
            Some(' ')
        } else if c == '|'
            && (previous.is_some_and(|p| marker(p, c))
                || chars.peek().is_some_and(|(_, next)| marker(c, *next)))
        {
            Some('｜')
        } else {
            bracket(c)
        };
        previous = Some(c);
        if let Some(ch) = replacement {
            output.push_str(&text[copied..at]);
            output.push(ch);
            copied = at + c.len_utf8();
            count += 1;
        }
    }
    if count == 0 {
        return (Cow::Borrowed(text), 0);
    }
    output.push_str(&text[copied..]);
    (Cow::Owned(output), count)
}
