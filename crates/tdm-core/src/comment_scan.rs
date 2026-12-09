//! comment-scan.ts: 토큰 사이(gap) 주석을 mysql 클라이언트(add_line 상태기계)와 서버가 같은 경계로 읽는지 본다 (스펙 4.6, 12회차).
//! 서버·lexer 는 블록 주석을 첫 '*/' 에서 닫지만, 클라이언트는 블록 주석 안의 '/*!' 에서 조건 주석 플래그를 켜고 첫 '*/' 로는 그
//! 플래그만 꺼 다음 '*/' 까지 입력을 버린다 (8.4 실측). optimizer hint('/*+ … */') 안은 주석으로 보지 않아 백슬래시 명령('\\!'
//! 셸 실행, '\\g' 문장 끊기)과 줄 맨 앞 delimiter 를 실행한다 (8.4 실측). 그래서 주석은 평평해야 한다:
//!  - 블록 주석·hint·건너뛰는 버전 주석 안에 '/*' 가 없다
//!  - 버전 주석 안에 다른 버전 주석·블록 주석이 없다
//!  - hint 안에 백슬래시·delimiter 가 없다

use crate::js::is_js_space;
use crate::lexer::{LexMode, Token, is_dash_comment};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapReport {
    /// 위 규칙을 지킨다
    pub safe: bool,
    /// 줄 주석('-- ', '#')이 있다
    pub line_comment: bool,
    /// 공백·주석이 아닌 글자가 있다 (lexer 가 토큰으로 내므로 정상 입력에는 없다)
    pub other: bool,
}

/// TS `HINT_UNSAFE` `/\\|delimiter/i` 의 단어
const DELIMITER: &[u8] = b"delimiter";

/// src 의 토큰 사이 글자를 lexer 와 같은 규칙으로 주석 단위로 읽는다. 버전 주석 표식은 여러 gap 에 걸친다.
/// 토큰 자리는 바이트 위치(`bs`·`be`)로 자른다. mode 는 discard_versioned 만 본다
pub fn scan_gaps(src: &str, toks: &[Token], mode: &LexMode) -> GapReport {
    let mut report = GapReport {
        safe: true,
        line_comment: false,
        other: false,
    };
    let mut versioned = 0;
    let mut pos = 0;
    let bounds = toks.iter().map(|t| (t.bs, t.be));
    for (start, end) in bounds.chain([(src.len(), src.len())]) {
        // 바이트 경계가 어긋났거나 뒤집힌 토큰 자리는 gap 을 읽을 수 없다: 안전하다고 보지 않는다 (fail-closed)
        let Some(gap) = src.get(pos..start) else {
            report.safe = false;
            pos = end;
            continue;
        };
        versioned = scan_gap(gap, mode.discard_versioned, versioned, &mut report);
        pos = end;
    }
    report
}

/// gap 하나를 읽고 열려 있는 버전 주석 수를 돌려준다
fn scan_gap(gap: &str, discard_versioned: bool, depth: usize, report: &mut GapReport) -> usize {
    let mut versioned = depth;
    let mut i = 0;
    while let Some(rest) = gap.get(i..).filter(|rest| !rest.is_empty()) {
        let c = rest.chars().next().unwrap_or_default();
        if is_js_space(c) {
            i += c.len_utf8();
        } else if let Some(after) = rest.strip_prefix("/*!") {
            if discard_versioned && after.starts_with(|d: char| d.is_ascii_digit()) {
                i = block(gap, i, i + 3, versioned, report);
                continue;
            }
            if versioned > 0 {
                report.safe = false;
            }
            i += 3 + after.bytes().take_while(u8::is_ascii_digit).count();
            versioned += 1;
        } else if versioned > 0 && rest.starts_with("*/") {
            versioned -= 1;
            i += 2;
        } else if rest.starts_with("/*") {
            i = block(gap, i, i + 2, versioned, report);
        } else if is_dash_comment(rest) || rest.starts_with('#') {
            report.line_comment = true;
            i = rest.find('\n').map_or(gap.len(), |end| i + end + 1);
        } else {
            report.other = true;
            i += c.len_utf8();
        }
    }
    versioned
}

/// start 에서 연 주석을 content_start 뒤 첫 '*/' 까지 건너뛴 자리. 닫히지 않았거나, 안에 '/*' 가 있거나, 버전 주석 안이거나,
/// 힌트('/*+') 안에 백슬래시·delimiter(ASCII 대소문자 무시)가 있으면 안전하지 않다
fn block(
    gap: &str,
    start: usize,
    content_start: usize,
    versioned: usize,
    report: &mut GapReport,
) -> usize {
    let body = gap.get(content_start..).unwrap_or_default();
    let Some(end) = body.find("*/") else {
        report.safe = false;
        return gap.len();
    };
    let content = &body[..end];
    if content.contains("/*") || versioned > 0 {
        report.safe = false;
    }
    let is_hint = gap.get(start..).is_some_and(|rest| rest.starts_with("/*+"));
    let hint_unsafe = content.contains('\\')
        || content
            .as_bytes()
            .windows(DELIMITER.len())
            .any(|w| w.eq_ignore_ascii_case(DELIMITER));
    if is_hint && hint_unsafe {
        report.safe = false;
    }
    content_start + end + 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{TokenType, tokenize_with};

    const SAFE: GapReport = GapReport {
        safe: true,
        line_comment: false,
        other: false,
    };
    const UNSAFE: GapReport = GapReport {
        safe: false,
        line_comment: false,
        other: false,
    };

    fn gaps(src: &str, discard_versioned: bool) -> GapReport {
        let mode = || LexMode {
            discard_versioned,
            ..LexMode::default()
        };
        scan_gaps(src, &tokenize_with(src, mode()).unwrap(), &mode())
    }

    /// 조사 §5.2: 공백은 JS `\s` 다 (U+FEFF 포함, U+0085 는 공백이 아닌 글자)
    #[test]
    fn js_space_is_gap_space() {
        assert_eq!(
            scan_gaps("\u{A0}\u{3000}\u{FEFF}", &[], &LexMode::default()),
            SAFE
        );
        assert_eq!(
            scan_gaps("\u{85}", &[], &LexMode::default()),
            GapReport {
                other: true,
                ..SAFE
            }
        );
    }

    /// hint 안의 delimiter 는 ASCII 대소문자만 접어 찾는다 (ı 는 i 가 아니다). 백슬래시도 거부한다. 일반 주석은 상관없다
    #[test]
    fn hint_rejects_backslash_and_delimiter() {
        assert_eq!(gaps("select /*+ DeLiMiTeR */ 1", false), UNSAFE);
        assert_eq!(gaps("select /*+ delımiter */ 1", false), SAFE);
        assert_eq!(gaps("select /*+ a\\b */ 1", false), UNSAFE);
        assert_eq!(gaps("select /* delimiter */ 1", false), SAFE);
    }

    /// 토큰 자리는 바이트로 자른다 (ASCII 밖 글자 앞뒤). 줄 주석이 있으면 알린다
    #[test]
    fn line_comment_between_non_ascii_tokens() {
        assert_eq!(
            gaps("é /* x */ 😀 -- c\n b", false),
            GapReport {
                line_comment: true,
                ..SAFE
            }
        );
    }

    /// 블록 주석 안 '/*', 버전 주석 안 블록 주석·버전 주석은 평평하지 않다. 버전 주석은 여러 gap 에 걸친다
    #[test]
    fn nested_comments_are_unsafe() {
        assert_eq!(gaps("a /* /* */ b", false), UNSAFE);
        assert_eq!(gaps("a /*!50000 b */ c", false), SAFE);
        assert_eq!(gaps("a /*!50000 /* x */ b */", false), UNSAFE);
        assert_eq!(gaps("a /*!1 /*!2 b */ */", false), UNSAFE);
        // discardVersioned: 번호 붙은 버전 주석은 블록 주석으로 건너뛴다
        assert_eq!(gaps("a /*!50000 b */ c", true), SAFE);
    }

    /// 닫히지 않은 블록 주석은 안전하지 않다 (lexer 를 거치지 않은 토큰)
    #[test]
    fn unclosed_block_comment_is_unsafe() {
        let a = Token {
            t: TokenType::Word,
            v: "a".into(),
            s: 0,
            e: 1,
            bs: 0,
            be: 1,
        };
        assert_eq!(scan_gaps("a /* x", &[a], &LexMode::default()), UNSAFE);
    }

    /// 바이트 경계가 어긋난 토큰(lexer 를 거치지 않은 토큰)은 그 앞 gap 을 읽을 수 없다: 안전하다고 보지 않는다 (fail-closed)
    #[test]
    fn misaligned_token_gap_is_unsafe() {
        let inside_e = Token {
            t: TokenType::Word,
            v: "a".into(),
            s: 1,
            e: 2,
            bs: 1,
            be: 3,
        };
        assert!(!scan_gaps("éa", &[inside_e], &LexMode::default()).safe);
    }
}
