//! 为对齐和后台任务测试合成朗读样本。无需外部文本、识别服务、录音、解码器或时钟。
use super::align::RecToken;

pub(crate) struct Chunk {
    pub start_char: i64,
    pub end_char: i64,
    pub start_ms: f64,
    pub end_ms: f64,
}

#[derive(Default)]
pub(crate) struct Fixture {
    pub text: String,
    pub chunks: Vec<Chunk>,
    pub tokens: Vec<RecToken>,
    pub duration: f64,
}

impl Fixture {
    // Generate 36-unit lines. A changing first character identifies each
    // otherwise repeated line. Adjacent windows use different alphabets so
    // the recognition overlap never contributes a neighbor's last token.
    fn window(&mut self, units: usize, spoken: usize, recognized: usize, repeated: bool) {
        assert!(recognized <= spoken && spoken <= units);
        let base = 0x4e00 + 0x400 * (self.chunks.len() as u32 % 2);
        let start_char = self.text.chars().count() as i64;
        let letters: Vec<_> = (0..units)
            .map(|i| {
                let index = if !repeated {
                    i
                } else if i % 36 == 0 {
                    i / 36
                } else {
                    32 + i % 36
                };
                char::from_u32(base + index as u32).unwrap()
            })
            .collect();
        for line in letters.chunks(36) {
            self.text.extend(line);
            self.text.push_str("。\n\n");
        }

        // Dropped recognition tokens leave real time for interpolation.
        // A truncated ending has no time left after the last spoken unit.
        let candidates: Vec<_> = (1..spoken - 1).filter(|i| i % 36 != 0).collect();
        let dropped = spoken - recognized;
        assert!(dropped <= candidates.len());
        let mut audible = vec![true; spoken];
        for j in 0..dropped {
            audible[candidates[j * candidates.len() / dropped]] = false;
        }
        let end = self.duration + 110.0;
        let time = |i: usize| self.duration + 1.0 + 109.0 * i as f64 / spoken as f64;
        for (i, keep) in audible.into_iter().enumerate() {
            if keep {
                self.tokens.push(RecToken {
                    text: letters[i].to_string(),
                    start: time(i),
                    end: time(i + 1),
                });
            }
        }
        self.chunks.push(Chunk {
            start_char,
            end_char: self.text.chars().count() as i64,
            start_ms: self.duration * 1000.0,
            end_ms: end * 1000.0,
        });
        self.duration = end;
    }
}

pub(crate) fn repeated_tail_missing() -> Fixture {
    let mut f = Fixture::default();
    f.window(504, 397, 286, true);
    f
}

pub(crate) fn repeated_complete() -> Fixture {
    let mut f = Fixture::default();
    f.window(504, 504, 504, true);
    f
}

pub(crate) fn distinct_tail_missing() -> Fixture {
    let mut f = Fixture::default();
    f.window(468, 411, 411, false);
    f
}

pub(crate) fn long_narration() -> Fixture {
    let mut f = Fixture::default();
    f.window(504, 339, 230, false);
    for _ in 0..60 {
        f.window(504, 440, 315, true);
    }
    f.window(288, 288, 288, true);
    f
}
