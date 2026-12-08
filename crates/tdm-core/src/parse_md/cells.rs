//! parse-md.ts 의 표 행 나누기(rowsAfter·markdownCells·cells)와 0.1.46+ 서식 문자 이스케이프 판별(detectMarkdownEscapes)
use crate::js::{js_trim, js_trim_end};

use super::MdFormat;

/// 표 머리줄(at) 다음 구분줄을 건너뛰고 행을 읽는다.
/// '|'로 시작하지 않는 비어 있지 않은 줄은 이전 행의 이어진 줄(여러 줄 코멘트)이다.
/// 빈 줄, '**' 또는 '- '로 시작하는 줄에서 표가 끝난다
pub(super) fn rows_after(body: &[&str], at: usize, n: usize, format: MdFormat) -> Vec<Vec<String>> {
    let mut raw: Vec<String> = Vec::new();
    for &line in body.iter().skip(at + 2) {
        if line.starts_with('|') {
            raw.push(line.to_owned());
        } else if let Some(last) = raw.last_mut()
            && !js_trim(line).is_empty()
            && !line.starts_with("**")
            && !line.starts_with("- ")
        {
            last.push('\n');
            last.push_str(line);
        } else {
            break;
        }
    }
    raw.iter()
        .map(|l| {
            if format.markdown_escapes {
                markdown_cells(l)
            } else {
                cells(l, n, format.cell_escapes)
            }
        })
        .collect()
}

/// 0.1.46+ 행: 백슬래시는 다음 글자 하나를 글자 그대로 만들고, 이스케이프되지 않은 '|' 만 칸 구분자다. '<br>' 은 줄바꿈.
/// 끝 칸은 JS trim 으로 비면 버린다
fn markdown_cells(line: &str) -> Vec<String> {
    let body = line.strip_prefix('|').unwrap_or(line);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = body.char_indices();
    while let Some((i, ch)) = chars.next() {
        if ch == '\\'
            && let Some((_, next)) = chars.next()
        {
            cur.push(next);
        } else if ch == '|' {
            out.push(std::mem::take(&mut cur));
        } else if body.get(i..).is_some_and(|rest| rest.starts_with("<br>")) {
            cur.push('\n');
            chars.nth(2); // 'br>' 를 건너뛴다
        } else {
            cur.push(ch);
        }
    }
    if !js_trim(&cur).is_empty() {
        out.push(cur);
    }
    out
}

/// 0.1.46+ 인덱스·FK 줄: 셀과 같은 규칙으로 이스케이프를 푼다 (`/\\([\s\S])/g` → '$1'. 줄 단위라 '|' 는 구분자가 아니다)
pub(super) fn unescape_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
        } else {
            out.push(ch);
        }
    }
    out
}

/// td-export 0.1.22+는 셀 안의 '|'를 '\|'로, 줄바꿈을 '<br>'로 이스케이프한다 (백슬래시는 이스케이프하지 않는다).
/// 그 이전은 '|'를 이스케이프하지 않으므로 넘친 셀은 마지막 열로 합친다 ('\'로 끝나는 셀도 그대로 둔다).
/// 줄 끝 '|'는 이스케이프 여부와 상관없이 표 구분자다 (마지막 셀 'C:\'는 'C:\|'로 끝난다)
fn cells(line: &str, n: usize, is_escaped: bool) -> Vec<String> {
    let body = line.strip_prefix('|').unwrap_or(line);
    // `/\|\s*$/`: 뒤에 JS 공백만 있는 '|' 는 마지막 '|' 뿐이다. 없으면 그대로 둔다 (끝 공백도 남는다)
    let body = js_trim_end(body).strip_suffix('|').unwrap_or(body);
    let parts: Vec<&str> = if is_escaped {
        split_unescaped_pipes(body)
    } else {
        body.split('|').collect()
    };
    let merged: Vec<String> = match parts.split_at_checked(n.saturating_sub(1)) {
        Some((head, tail)) if parts.len() > n => head
            .iter()
            .map(|p| (*p).to_owned())
            .chain([tail.join("|")])
            .collect(),
        _ => parts.iter().map(|p| (*p).to_owned()).collect(),
    };
    merged
        .into_iter()
        .map(|c| {
            let c = if is_escaped { c.replace("\\|", "|") } else { c };
            c.replace("<br>", "\n")
        })
        .collect()
}

/// `split(/(?<!\\)\|/)`: 바로 앞 글자가 백슬래시가 아닌 '|' 에서 나눈다 (lookbehind 는 한 글자만 본다)
fn split_unescaped_pipes(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut prev) = (0, None);
    for (i, c) in s.char_indices() {
        if c == '|' && prev != Some('\\') {
            parts.push(s.get(start..i).unwrap_or_default());
            start = i + 1;
        }
        prev = Some(c);
    }
    parts.push(s.get(start..).unwrap_or_default());
    parts
}

/// `/^'[\s\S]*'$/`
pub(super) fn is_quoted_literal(s: &str) -> bool {
    s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'')
}

/// detectMarkdownEscapes 의 결과: 옛 형식 증거가 있으면 Old, 새 형식 증거만 있으면 New, 둘 다 없으면 Unknown
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Escapes {
    New,
    Old,
    Unknown,
}

/// 0.1.46+ 서식 문자 이스케이프 판별. 백슬래시 연속(k개) 뒤 글자로 증거를 센다
/// - 새 형식 증거: '`' '*' '<'(<br> 제외) 앞의 홀수 k. 새 형식은 이 글자들을 늘 이스케이프한다
/// - 옛 형식 증거: 그 글자들 앞의 짝수 k(0 포함, 새 형식이면 이스케이프됐을 맨몸 글자),
///   그 밖의 글자 앞 홀수 k (새 형식은 백슬래시를 늘 둘씩 낸다. '|' '(' 와 칸 끝은 두 형식 모두 나올 수 있어 뺀다),
///   따옴표 Default 의 k ≡ 2 mod 4 (SQL 처럼 '\\' 를 '\\\\' 로 써 둔 값은 새 형식이면 4의 배수. '\\n' 등 제어 문자 이스케이프 앞은 뺀다)
/// - 따옴표 Default 의 4의 배수 k('\\\\srv' 같은 UNC 경로)는 두 형식 모두 낼 수 있어 증거가 아니다
pub(super) fn detect_markdown_escapes<'a>(
    column_rows: &[Vec<String>],
    list_lines: impl Iterator<Item = &'a str>,
) -> Escapes {
    let mut seen = EscapeEvidence::default();
    for row in column_rows {
        for (i, c) in row.iter().enumerate() {
            seen.scan(c, i == 3 && c.starts_with('\''));
        }
    }
    for line in list_lines {
        seen.scan(line, false);
    }
    if seen.old > 0 {
        Escapes::Old
    } else if seen.fresh > 0 {
        Escapes::New
    } else {
        Escapes::Unknown
    }
}

#[derive(Default)]
struct EscapeEvidence {
    fresh: usize,
    old: usize,
}

impl EscapeEvidence {
    /// `matchAll(/(\\*)([\s\S]?)/g)`: 백슬래시 연속과 그 뒤 한 글자씩 본다 (글 끝의 빈 글자는 증거가 아니다)
    fn scan(&mut self, text: &str, is_quoted_literal: bool) {
        let mut rest = text;
        loop {
            let after = rest.trim_start_matches('\\');
            let k = rest.len() - after.len();
            let mut chars = after.chars();
            let Some(next) = chars.next() else { return };
            rest = chars.as_str();
            let is_format = next == '`' || next == '*' || (next == '<' && !rest.starts_with("br>"));
            if is_format && k % 2 == 1 {
                self.fresh += 1;
            } else if is_format || is_old_escape(next, k, is_quoted_literal) {
                self.old += 1;
            }
        }
    }
}

/// 서식 문자 밖의 옛 형식 증거: 홀수 k, 또는 따옴표 Default 의 k ≡ 2 mod 4 (제어 문자 이스케이프 '\\n' 등 앞은 뺀다).
/// '|' '(' 앞과 k = 0 은 두 형식 모두 나올 수 있어 증거가 아니다
fn is_old_escape(next: char, k: usize, is_quoted_literal: bool) -> bool {
    let quoted = is_quoted_literal && k % 4 == 2 && !matches!(next, 'n' | 'r' | '0' | 'Z');
    !matches!(next, '|' | '(') && (k % 2 == 1 || quoted)
}
