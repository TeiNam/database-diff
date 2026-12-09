//! delimiter-search.ts: 원문에서 구분자가 나오는 자리를 앞에서부터 차례로 찾는다 (KMP, 리뷰 15회차 R15-2). 문장 나누기는 토큰마다 그 자리에
//! 구분자가 있는지 보는데, 그때마다 원문과 구분자를 견주면 원문 길이 × 구분자 길이가 든다. 원문의 코드 단위를 한 번씩만 견주고, 찾은 자리를
//! 두었다가 묻는 자리가 지나가면 그다음 것을 찾는다. 자리는 TS 와 같은 UTF-16 단위다
use std::str::EncodeUtf16;

use crate::js::{Pos, utf16_len};

pub struct DelimiterSearch<'a> {
    delimiter: String,
    /// 구분자의 UTF-16 코드 단위
    units: Vec<u16>,
    /// fallback[k]: 구분자 앞 k+1 단위의 앞부분이면서 뒷부분인 가장 긴 글의 길이 (자신은 빼고 — KMP 실패 함수)
    fallback: Vec<usize>,
    /// 아직 훑지 않은 원문
    text: EncodeUtf16<'a>,
    /// 원문을 이 자리 앞까지 훑었다
    scanned: usize,
    /// scanned 바로 앞에서 끝나는 글 가운데 구분자의 앞부분과 같은 가장 긴 것의 길이
    matched: usize,
    /// 찾고 아직 지나가지 않은 첫 구분자 자리
    next: Option<usize>,
}

impl<'a> DelimiterSearch<'a> {
    /// from: 원문을 훑기 시작할 자리 — 그 앞에서 시작하는 구분자는 찾지 않는다
    pub fn new(text: &'a str, delimiter: &str, from: Pos) -> Self {
        debug_assert!(
            text.is_char_boundary(from.byte),
            "글자 경계가 아닌 시작 자리"
        );
        let units: Vec<u16> = delimiter.encode_utf16().collect();
        Self {
            delimiter: delimiter.to_owned(),
            fallback: fallback_of(&units),
            units,
            text: text.get(from.byte..).unwrap_or_default().encode_utf16(),
            scanned: from.utf16,
            matched: 0,
            next: None,
        }
    }

    pub fn delimiter(&self) -> &str {
        &self.delimiter
    }

    /// 구분자의 UTF-16 길이 (TS `delimiter.length`)
    pub fn delimiter_len(&self) -> usize {
        self.units.len()
    }

    /// pos 에서 시작해 limit 까지 끝나는 첫 구분자 자리 (없으면 None). pos 는 부를 때마다 앞으로만 간다 — 지나간 자리는 다시 보지 않는다
    pub fn within(&mut self, pos: usize, limit: usize) -> Option<usize> {
        if self.next.is_some_and(|at| at < pos) {
            self.next = None;
        }
        // TS 의 min(limit, text.length): 원문 끝은 코드 단위가 떨어지면 안다
        while self.next.is_none() && self.scanned < limit {
            if !self.step(pos) {
                break;
            }
        }
        self.next.filter(|&at| at + self.units.len() <= limit)
    }

    /// 원문 한 단위를 더 견준다. 구분자가 끝났고 그 자리가 pos 뒤면 next 로 둔다 (pos 앞의 것은 이미 지나갔다). 원문이 끝났으면 false
    fn step(&mut self, pos: usize) -> bool {
        let Some(c) = self.text.next() else {
            return false;
        };
        self.scanned += 1;
        while self.matched > 0 && self.units.get(self.matched) != Some(&c) {
            self.matched = self.fallback[self.matched - 1];
        }
        if self.units.get(self.matched) == Some(&c) {
            self.matched += 1;
        }
        if self.matched < self.units.len() {
            return true;
        }
        let at = self.scanned - self.units.len();
        // 빈 구분자는 fallback 이 없다 (TS 는 undefined 를 거쳐 0 처럼 움직인다)
        self.matched = self.matched.checked_sub(1).map_or(0, |k| self.fallback[k]);
        if at >= pos {
            self.next = Some(at);
        }
        true
    }
}

/// [from, to) 안에 pattern 이 있는가 — 두 길이의 합에 비례한다 (긴 pattern 에서도 길이의 곱이 들지 않는다). to 는 UTF-16 자리다
pub fn contains_within(text: &str, pattern: &str, from: Pos, to: usize) -> bool {
    to.checked_sub(from.utf16)
        .is_some_and(|span| span >= utf16_len(pattern))
        && DelimiterSearch::new(text, pattern, from)
            .within(from.utf16, to)
            .is_some()
}

fn fallback_of(pattern: &[u16]) -> Vec<usize> {
    let mut out = vec![0; pattern.len()];
    let mut k = 0;
    for (i, &unit) in pattern.iter().enumerate().skip(1) {
        while k > 0 && unit != pattern[k] {
            k = out[k - 1];
        }
        if unit == pattern[k] {
            k += 1;
        }
        out[i] = k;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 결정적 난수 — TS 테스트와 같은 수열 (JS 수는 f64 라 곱이 2^53 을 넘으면 반올림된다)
    fn random(seed: f64) -> impl FnMut(usize) -> usize {
        let mut state = seed;
        move |n| {
            state = (state * 1103515245.0 + 12345.0) % 2147483648.0;
            (state / 2147483648.0 * n as f64).floor() as usize
        }
    }

    const ALPHABET: &[u8] = b"ab;";

    fn word(pick: &mut impl FnMut(usize) -> usize, max: usize) -> String {
        let len = 1 + pick(max);
        (0..len)
            .map(|_| char::from(ALPHABET[pick(ALPHABET.len())]))
            .collect()
    }

    /// ASCII 원문의 자리 (UTF-16 = 바이트)
    fn ascii(at: usize) -> Pos {
        Pos {
            utf16: at,
            byte: at,
        }
    }

    /// TS: DelimiterSearch › 앞으로만 가는 토큰 자리마다 원문을 바로 견준 것과 같은 자리를 찾는다 (구분자가 겹쳐 나와도)
    #[test]
    fn finds_same_positions_as_direct_comparison() {
        let mut pick = random(15.0);
        for _ in 0..2000 {
            let text = word(&mut pick, 60);
            let delimiter = word(&mut pick, 4);
            let mut find = DelimiterSearch::new(&text, &delimiter, Pos::default());
            let mut s = pick(3);
            while s < text.len() {
                let e = text.len().min(s + 1 + pick(6));
                // 연산자 토큰은 그 자리에서 시작하는 것만, 단어 토큰은 안에 든 것도 본다
                let op = pick(2) == 0;
                let reach = s + delimiter.len();
                let inside = text[s..e].find(&delimiter);
                let expected = if text[s..].starts_with(&delimiter) {
                    Some(s)
                } else if op {
                    None
                } else {
                    inside.map(|k| s + k)
                };
                let limit = if op { reach } else { e.max(reach) };
                assert_eq!(
                    find.within(s, limit),
                    expected,
                    "{text:?} {delimiter:?} {s} {e} {op}"
                );
                s = e + pick(3);
            }
        }
    }

    /// TS: DelimiterSearch › 훑기 시작한 자리 앞에서 시작하는 구분자는 찾지 않는다 (DELIMITER 줄 뒤에서 새로 찾는다)
    #[test]
    fn skips_delimiters_starting_before_from() {
        let mut find = DelimiterSearch::new(";; x ;;", ";;", ascii(1));
        assert_eq!(find.within(1, 3), None);
        assert_eq!(find.within(5, 7), Some(5));
        assert_eq!(find.delimiter(), ";;");
    }

    /// TS: DelimiterSearch › containsWithin 은 구간 안에 든 것만 본다
    #[test]
    fn contains_within_sees_only_the_range() {
        let mut pick = random(77.0);
        for _ in 0..2000 {
            let text = word(&mut pick, 40);
            let pattern = word(&mut pick, 3);
            let from = pick(text.len() + 1);
            let to = from + pick(text.len() - from + 1);
            assert_eq!(
                contains_within(&text, &pattern, ascii(from), to),
                text[from..to].contains(&pattern),
                "{text:?} {pattern:?} {from} {to}"
            );
        }
    }

    /// 조사 §5.2: 코드 단위로 훑는다. 자리는 UTF-16 이고 대리 쌍 구분자도 코드 단위로 견준다. 시작 자리는 바이트 자리와 함께 받는다
    #[test]
    fn scans_utf16_code_units() {
        let mut find = DelimiterSearch::new("😀;é;;", ";", Pos::default());
        assert_eq!(
            [(0, 10), (3, 10), (5, 10), (6, 10)].map(|(pos, limit)| find.within(pos, limit)),
            [Some(2), Some(4), Some(5), None]
        );
        let mut find = DelimiterSearch::new("a😀b😀", "😀", Pos::default());
        assert_eq!([find.within(0, 9), find.within(2, 9)], [Some(1), Some(4)]);
        let mut find = DelimiterSearch::new("é;é;", ";", Pos { utf16: 2, byte: 3 });
        assert_eq!(find.within(2, 10), Some(3));
        let after_e = Pos { utf16: 1, byte: 2 };
        assert!(contains_within("é😀;x", ";", after_e, 4));
        assert!(!contains_within("é😀;x", ";", after_e, 3));
    }

    /// 빈 구분자(입력 범위 밖 — DELIMITER 인자는 비면 ';')도 panic 없이 TS 와 같은 자리를 낸다
    #[test]
    fn empty_delimiter_matches_ts() {
        let mut find = DelimiterSearch::new("ab", "", Pos::default());
        assert_eq!(
            [0, 1, 2, 3].map(|pos| find.within(pos, 5)),
            [Some(1), Some(1), Some(2), None]
        );
        assert_eq!(
            [(0, 0), (0, 1), (2, 2), (1, 0)].map(|(from, to)| contains_within(
                "ab",
                "",
                ascii(from),
                to
            )),
            [false, true, false, false]
        );
    }
}
