//! normalize.ts: diff 노이즈를 없애는 정규화 규칙은 이 파일에만 둔다
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::js::{NOT_SPACE_CLASS, js_trim, js_trim_end, regex};
use crate::lexer::{LexMode, TokenType, tokenize_with};

/// `/^(tinyint|smallint|mediumint|int|bigint)\((\d+)\)/i`
static INT_WIDTH: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(tinyint|smallint|mediumint|int|bigint)\((\d+)\)"));
static ZEROFILL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\bzerofill\b"));
/// 뷰 DEFINER `/^(CREATE (?:OR REPLACE )?(?:ALGORITHM=\w+ )?)DEFINER=\S+ /` (`m` 없음: 글 맨 앞만)
static VIEW_DEFINER: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^(CREATE (?:OR REPLACE )?(?:ALGORITHM=\w+ )?)DEFINER={NOT_SPACE_CLASS}+ "
    ))
});
/// 루틴 DEFINER `/^CREATE DEFINER=\S+ /`
static ROUTINE_DEFINER: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^CREATE DEFINER={NOT_SPACE_CLASS}+ ")));
/// COLUMN_INT_WIDTH 의 정수 타입 (대소문자를 가린다). 첫 글자가 모두 달라 한 자리에는 많아야 하나가 맞는다
const INT_TYPES: [&str; 5] = ["tinyint", "smallint", "mediumint", "int", "bigint"];
const TABLE_AUTO_INCREMENT: &str = " AUTO_INCREMENT=";
const COMMENT_COMMA: &str = " */ ,";

/// 정수 표시 폭 제거 (8.0.19+ 출력과 맞춤). tinyint(1)과 zerofill은 유지
pub fn normalize_type(raw: &str) -> String {
    let t = js_trim(raw);
    if ZEROFILL.is_match(t) {
        return t.to_owned();
    }
    let Some(c) = INT_WIDTH.captures(t) else {
        return t.to_owned();
    };
    let (Some(whole), Some(base), Some(width)) = (c.get(0), c.get(1), c.get(2)) else {
        return t.to_owned();
    };
    // 맞은 base 는 ASCII 다 (JS 의 u 없는 /i 는 ASCII 밖 글자를 ASCII 로 접지 않는다)
    if base.as_str().eq_ignore_ascii_case("tinyint") && width.as_str() == "1" {
        return t.to_owned();
    }
    format!(
        "{}{}",
        base.as_str(),
        t.get(whole.end()..).unwrap_or_default()
    )
}

/// 왕복 비교와 diff 노이즈 제거를 위한 DDL 원문 정규화
pub fn normalize_ddl(ddl: &str) -> String {
    let text = ddl
        .strip_prefix('\u{FEFF}')
        .unwrap_or(ddl)
        .replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').map(js_trim_end).collect();
    let joined = lines.join("\n");
    let trimmed = js_trim(&joined);
    let text = trimmed.strip_suffix(';').unwrap_or(trimmed);
    // FULLTEXT … WITH PARSER 뒤 공백
    let text = join_comment_comma(text);
    let text = drop_table_auto_increment(&text);
    let text = VIEW_DEFINER.replace(&text, "${1}");
    drop_column_int_width(&text)
}

/// JS 줄 끝 글자 (`m` 플래그의 `^`·`$` 와 `.` 이 보는 4자). U+0085 는 아니다
fn is_line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `m` 플래그의 `^` 자리 (바이트): 글 맨 앞과 줄 끝 글자 바로 뒤
fn line_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    let after_ends = text
        .char_indices()
        .filter(|&(_, c)| is_line_end(c))
        .map(|(at, c)| at + c.len_utf8());
    std::iter::once(0).chain(after_ends)
}

/// `/ \*\/ ,$/gm` → ' */,': 줄 끝(JS 줄 끝 글자 앞·글 끝)의 ' */ ,'. 표식은 자기와 겹치지 않아 모든 자리가 따로 맞는다
fn join_comment_comma(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in text.match_indices(COMMENT_COMMA) {
        let end = at + COMMENT_COMMA.len();
        let rest = text.get(end..).unwrap_or_default();
        if rest.chars().next().is_none_or(is_line_end) {
            out.push_str(text.get(copied..at).unwrap_or_default());
            out.push_str(" */,");
            copied = end;
        }
    }
    out.push_str(text.get(copied..).unwrap_or_default());
    out
}

/// `/^(\).*?) AUTO_INCREMENT=\d+/m` → '$1': ')' 로 시작하는 첫 줄 가운데 그 줄 안(`.` 은 JS 줄 끝을 넘지 않는다)에서 숫자가 붙은 첫
/// ' AUTO_INCREMENT=' 와 숫자를 지운다 (g 없음: 한 번)
fn drop_table_auto_increment(text: &str) -> String {
    for start in line_starts(text) {
        let line = text
            .get(start..)
            .and_then(|rest| rest.split(is_line_end).next())
            .unwrap_or_default();
        if !line.starts_with(')') {
            continue;
        }
        let digits_at = |at: usize| {
            let digits = line
                .get(at + TABLE_AUTO_INCREMENT.len()..)
                .unwrap_or_default();
            digits.bytes().take_while(u8::is_ascii_digit).count()
        };
        let found = line
            .match_indices(TABLE_AUTO_INCREMENT)
            .map(|(at, _)| (at, digits_at(at)))
            .find(|&(_, digits)| digits > 0);
        if let Some((at, digits)) = found {
            let cut = start + at;
            let end = cut + TABLE_AUTO_INCREMENT.len() + digits;
            let (head, tail) = (text.get(..cut), text.get(end..));
            return format!("{}{}", head.unwrap_or_default(), tail.unwrap_or_default());
        }
    }
    text.to_owned()
}

/// 컬럼 줄의 정수 표시 폭 `/^( {2}`(?:[^`]|``)+` )(tinyint|…|bigint)\((\d+)\)(?!(?: unsigned)? zerofill)/gm`.
/// 맞은 자리는 tinyint(1) 이 아니면 '(폭)' 을 지운다. 이름은 줄을 넘을 수 있고, 다음 맞춤은 앞 맞춤의 끝 뒤 줄 머리에서 찾는다 (g 의 lastIndex)
fn drop_column_int_width(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut next_from = 0;
    for start in line_starts(text) {
        if start < next_from {
            continue;
        }
        let Some(m) = column_int_width_at(text, start) else {
            continue;
        };
        if !m.keep {
            out.push_str(text.get(copied..m.type_end).unwrap_or_default());
            copied = m.end;
        }
        next_from = m.end;
    }
    out.push_str(text.get(copied..).unwrap_or_default());
    out
}

/// COLUMN_INT_WIDTH 한 번 맞춘 자리 (바이트)
struct IntWidth {
    /// 타입 이름의 끝 ('(' 앞)
    type_end: usize,
    /// ')' 뒤
    end: usize,
    /// tinyint(1): 그대로 둔다
    keep: bool,
}

/// line 머리 start 에서 COLUMN_INT_WIDTH 가 맞으면 그 자리. 이름·타입·폭이 한 가지로만 읽혀 되짚기(backtracking)할 곳이 없다
fn column_int_width_at(text: &str, start: usize) -> Option<IntWidth> {
    let name = text.get(start..)?.strip_prefix("  `")?;
    let name_len = quoted_name_len(name)?;
    let after_name = name.get(name_len..)?.strip_prefix("` ")?;
    let base = INT_TYPES.iter().find(|b| after_name.starts_with(**b))?;
    let digits = after_name.get(base.len()..)?.strip_prefix('(')?;
    let width = digits.get(..digits.bytes().take_while(u8::is_ascii_digit).count())?;
    if width.is_empty() {
        return None;
    }
    let rest = digits.get(width.len()..)?.strip_prefix(')')?;
    if rest.starts_with(" zerofill") || rest.starts_with(" unsigned zerofill") {
        return None;
    }
    let type_end = start + "  `".len() + name_len + "` ".len() + base.len();
    Some(IntWidth {
        type_end,
        end: type_end + width.len() + "()".len(),
        keep: *base == "tinyint" && width == "1",
    })
}

/// `(?:[^`]|``)+` 의 길이 (바이트): 짝 백틱은 이름 글자이고 홀 백틱에서 끝난다. 이름이 비었거나 홀 백틱이 없으면 None
fn quoted_name_len(name: &str) -> Option<usize> {
    let bytes = name.as_bytes();
    let mut i = 0;
    loop {
        match bytes.get(i)? {
            b'`' if bytes.get(i + 1) == Some(&b'`') => i += 2,
            b'`' => return (i > 0).then_some(i),
            _ => i += 1,
        }
    }
}

/// 루틴 본문 비교·저장용: 문자열·백틱 밖의 줄바꿈(CRLF)과 줄 끝 공백 차이만 없앤다 (문자열 안의 공백은 값이므로 보존)
pub fn normalize_body(body: &str, mode: LexMode) -> String {
    // 토큰화할 수 없으면(닫히지 않은 따옴표 등) 원문을 그대로 둔다
    let Ok(toks) = tokenize_with(body, mode) else {
        return js_trim(body).to_owned();
    };
    let mut out = String::with_capacity(body.len());
    let mut pos = 0;
    for t in toks
        .iter()
        .filter(|t| matches!(t.t, TokenType::String | TokenType::Ident))
    {
        out.push_str(&trim_line_ends(body.get(pos..t.bs).unwrap_or_default()));
        out.push_str(body.get(t.bs..t.be).unwrap_or_default());
        pos = t.be;
    }
    out.push_str(&trim_line_ends(body.get(pos..).unwrap_or_default()));
    js_trim(&out).to_owned()
}

/// `/\r\n?/g` → '\n' 뒤 `/[ \t]+\n/g` → '\n': 줄바꿈 앞 공백·탭만 지운다 (마지막 조각 뒤에는 줄바꿈이 없다)
fn trim_line_ends(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let pieces: Vec<&str> = unified.split('\n').collect();
    let last = pieces.len().saturating_sub(1);
    let trimmed: Vec<&str> = pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            if i < last {
                piece.trim_end_matches([' ', '\t'])
            } else {
                piece
            }
        })
        .collect();
    trimmed.join("\n")
}

/// 루틴 DDL 원문의 왕복 비교 기준: DEFINER 와 끝 ';' 를 빼고 normalizeBody 규칙을 적용한다
pub fn normalize_routine_ddl(ddl: &str, mode: LexMode) -> String {
    let body = normalize_body(ddl.strip_prefix('\u{FEFF}').unwrap_or(ddl), mode);
    let body = body.strip_suffix(';').unwrap_or(&body);
    ROUTINE_DEFINER.replace(body, "CREATE ").into_owned()
}

/// 루틴을 만든 SQL_MODE 의 문자열 규칙: `/(^|,)NO_BACKSLASH_ESCAPES(,|$)/i` — 쉼표로 나눈 이름 하나가 ASCII 대소문자 무시로 같다
pub fn routine_lex_mode(sql_mode: Option<&str>) -> LexMode<'static> {
    let names = sql_mode.unwrap_or_default().split(',');
    LexMode {
        no_backslash_escapes: names
            .into_iter()
            .any(|name| name.eq_ignore_ascii_case("NO_BACKSLASH_ESCAPES")),
        ..LexMode::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ddl_cases(cases: &[(&str, &str)]) {
        for (input, expected) in cases {
            assert_eq!(normalize_ddl(input), *expected, "{input:?}");
        }
    }

    /// TS: normalizeDdl › 'AUTO_INCREMENT=N, 정수 표시 폭, 줄 끝 공백, 끝 세미콜론을 제거한다'
    #[test]
    fn removes_auto_increment_int_width_trailing_spaces_and_semicolon() {
        let ddl = "CREATE TABLE `t` (\n  `a` int(11) NOT NULL,\n  `b` tinyint(1) NOT NULL,\n  `c` int(10) unsigned zerofill \n) ENGINE=InnoDB AUTO_INCREMENT=7 DEFAULT CHARSET=utf8mb4;";
        assert_eq!(
            normalize_ddl(ddl),
            "CREATE TABLE `t` (\n  `a` int NOT NULL,\n  `b` tinyint(1) NOT NULL,\n  `c` int(10) unsigned zerofill\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"
        );
    }

    /// TS: normalizeDdl › '뷰 DEFINER를 제거한다'
    #[test]
    fn removes_view_definer() {
        assert_eq!(
            normalize_ddl(
                "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1"
            ),
            "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1"
        );
    }

    /// 조사 §5.2 lookahead :16 — `(?!(?: unsigned)? zerofill)`: 바로 뒤가 zerofill 이면 폭을 둔다.
    /// 타입 이름은 소문자만, 이름 안의 줄바꿈·`` 도 이름이다 (값은 TS 탐침)
    #[test]
    fn column_int_width_lookahead_keeps_zerofill() {
        ddl_cases(&[
            (
                "CREATE TABLE `t` (\n  `a` int(11) zerofill\n)",
                "CREATE TABLE `t` (\n  `a` int(11) zerofill\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` int(11) unsigned zerofill\n)",
                "CREATE TABLE `t` (\n  `a` int(11) unsigned zerofill\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` int(11) unsigned\n)",
                "CREATE TABLE `t` (\n  `a` int unsigned\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` int(11)zerofill\n)",
                "CREATE TABLE `t` (\n  `a` intzerofill\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` int(11)  zerofill\n)",
                "CREATE TABLE `t` (\n  `a` int  zerofill\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` tinyint(1) NOT NULL\n)",
                "CREATE TABLE `t` (\n  `a` tinyint(1) NOT NULL\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` tinyint(4)\n)",
                "CREATE TABLE `t` (\n  `a` tinyint\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` INT(11)\n)",
                "CREATE TABLE `t` (\n  `a` INT(11)\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a``b` bigint(20)\n)",
                "CREATE TABLE `t` (\n  `a``b` bigint\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a\nb` int(11)\n)",
                "CREATE TABLE `t` (\n  `a\nb` int\n)",
            ),
            (
                "CREATE TABLE `t` (\n   `a` int(11)\n)",
                "CREATE TABLE `t` (\n   `a` int(11)\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `é😀` mediumint(9) unsigned NOT NULL\n)",
                "CREATE TABLE `t` (\n  `é😀` mediumint unsigned NOT NULL\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `` int(11)\n)",
                "CREATE TABLE `t` (\n  `` int(11)\n)",
            ),
            (
                "CREATE TABLE `t` (\n  `a` int()\n)",
                "CREATE TABLE `t` (\n  `a` int()\n)",
            ),
        ]);
    }

    /// 조사 §5.2 `m` :16·:28·:29 — `^`·`$` 는 JS 줄 끝(\n·\r·U+2028·U+2029)에서 맞는다. U+0085 는 줄 끝이 아니다
    #[test]
    fn multiline_anchors_use_js_line_ends() {
        ddl_cases(&[
            ("x\u{2028}  `a` int(11)", "x\u{2028}  `a` int"),
            ("x\u{2029}  `a` int(11)", "x\u{2029}  `a` int"),
            ("x\r  `a` int(11)", "x\r  `a` int"),
            ("x\u{85}  `a` int(11)", "x\u{85}  `a` int(11)"),
            (
                ") ENGINE=InnoDB\u{2028}) AUTO_INCREMENT=5 X",
                ") ENGINE=InnoDB\u{2028}) X",
            ),
            (
                "a\u{2029}) ENGINE=InnoDB AUTO_INCREMENT=5 DEFAULT",
                "a\u{2029}) ENGINE=InnoDB DEFAULT",
            ),
            (
                "a\u{85}) ENGINE=InnoDB AUTO_INCREMENT=5 DEFAULT",
                "a\u{85}) ENGINE=InnoDB AUTO_INCREMENT=5 DEFAULT",
            ),
            ("k */ ,\u{2028}x", "k */,\u{2028}x"),
            ("k */ ,\rx", "k */,\rx"),
            ("k */ ,\u{85}x", "k */ ,\u{85}x"),
            ("k */ , x */ ,", "k */ , x */,"),
            (
                "k */ ,\u{2029} */ ,\nz */ , */ ,",
                "k */,\u{2029} */,\nz */ , */,",
            ),
            ("q\r) AUTO_INCREMENT=9 é", "q\r) é"),
            ("x\n  `a\u{2028}  `b` int(11)", "x\n  `a\u{2028}  `b` int"),
            (
                "x\n  `a` int(11),\r  `b` bigint(20),\u{2028}   `c` tinyint(1)",
                "x\n  `a` int,\r  `b` bigint,\u{2028}   `c` tinyint(1)",
            ),
        ]);
    }

    /// 조사 §5.2 `.` :29 — `.*?` 는 JS 줄 끝을 넘지 않고(U+0085 는 넘는다), 숫자가 붙은 첫 AUTO_INCREMENT 하나만 지운다
    #[test]
    fn lazy_dot_stops_at_js_line_ends() {
        ddl_cases(&[
            (
                ") x\u{2028} AUTO_INCREMENT=5",
                ") x\u{2028} AUTO_INCREMENT=5",
            ),
            (") x\r AUTO_INCREMENT=5", ") x\r AUTO_INCREMENT=5"),
            (") x\u{85} AUTO_INCREMENT=5", ") x\u{85}"),
            (
                ") AUTO_INCREMENT=x AUTO_INCREMENT=7 AUTO_INCREMENT=8",
                ") AUTO_INCREMENT=x AUTO_INCREMENT=8",
            ),
            (
                ") AUTO_INCREMENT=5\n) AUTO_INCREMENT=6",
                ")\n) AUTO_INCREMENT=6",
            ),
        ]);
    }

    /// 조사 §5.2 `$1` :29·:30 — 묶음 1 의 글자는 그대로 넣는다(그 안의 '$1' 도). DEFINER 는 `\S+`(JS) 뒤에 공백 한 칸이어야 지운다
    #[test]
    fn replacement_keeps_group_one_literally() {
        ddl_cases(&[
            (") COMMENT='$1 é' AUTO_INCREMENT=3", ") COMMENT='$1 é'"),
            (
                "CREATE ALGORITHM=UNDEFINED DEFINER=`a$1`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1",
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1",
            ),
            (
                "CREATE OR REPLACE DEFINER=`r`@`%` VIEW v",
                "CREATE OR REPLACE VIEW v",
            ),
            (
                "CREATE OR REPLACE ALGORITHM=MERGE DEFINER=`é`@`%` VIEW v",
                "CREATE OR REPLACE ALGORITHM=MERGE VIEW v",
            ),
            (
                "CREATE DEFINER=`r`@`%`\tVIEW v",
                "CREATE DEFINER=`r`@`%`\tVIEW v",
            ),
            (
                "CREATE DEFINER=`r`@`%`\u{3000}x VIEW v",
                "CREATE DEFINER=`r`@`%`\u{3000}x VIEW v",
            ),
            ("create DEFINER=`r` VIEW v", "create DEFINER=`r` VIEW v"),
            (
                "CREATE ALGORITHM=é DEFINER=`r` VIEW v",
                "CREATE ALGORITHM=é DEFINER=`r` VIEW v",
            ),
            ("CREATE DEFINER= VIEW v", "CREATE DEFINER= VIEW v"),
        ]);
    }

    /// 조사 §5.2 trim·trimEnd — JS 공백(U+FEFF·U+3000·U+00A0)은 떼고 U+0085 는 둔다. BOM 은 하나만 먼저 떼고 둘째는 trim 이 뗀다
    #[test]
    fn trims_js_whitespace() {
        ddl_cases(&[
            (
                "\u{FEFF}\u{FEFF}CREATE TABLE t (\u{3000}\n  `a` int(11)\u{85}\n);",
                "CREATE TABLE t (\n  `a` int\u{85}\n)",
            ),
            (" a ;\n", "a "),
            ("a;;", "a;"),
            ("\r\n a \r\n", "a"),
            ("a\u{A0}\r\n\u{2028}b;", "a\n\u{2028}b"),
        ]);
    }

    /// normalizeType: 앞뒤 JS 공백을 떼고, tinyint(1)·zerofill(`\b`, ASCII 대소문자 무시)만 폭을 둔다
    #[test]
    fn normalize_type_keeps_tinyint1_and_zerofill() {
        let cases = [
            (" INT(11)\u{3000}", "INT"),
            ("tinyint(1)", "tinyint(1)"),
            ("TINYINT(1)", "TINYINT(1)"),
            ("int(10) unsigned zerofill", "int(10) unsigned zerofill"),
            ("int(11) ZEROFILL", "int(11) ZEROFILL"),
            ("bigint(20) unsigned", "bigint unsigned"),
            ("int(11)zerofill", "int(11)zerofill"),
            ("xint(11)", "xint(11)"),
            ("smallint(6)\u{85}", "smallint\u{85}"),
            ("int(11) zerofillx", "int zerofillx"),
            ("mediumint(8)", "mediumint"),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize_type(input), expected, "{input:?}");
        }
    }

    /// 조사 §5.2 `/\r\n?/g` :54 — 문자열·식별자 밖의 CR·CRLF 는 LF 로 바꾸고 줄 끝 공백·탭을 지운다. 안은 그대로다.
    /// 문자열 규칙(mode)에 따라 문자열이 끝나는 자리가 다르다
    #[test]
    fn normalize_body_trims_line_ends_outside_strings() {
        let cases = [
            ("a \r\nb\t\rc", "a\nb\nc"),
            (
                "select 'a  \n b' \t\nfrom `x \n` \r\n",
                "select 'a  \n b'\nfrom `x \n`",
            ),
            ("x \t\r\r\n y", "x\n\n y"),
            ("\"q  \n\" \n", "\"q  \n\""),
            (" a\u{85} ", "a\u{85}"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                normalize_body(input, LexMode::default()),
                expected,
                "{input:?}"
            );
        }
        let no_backslash = || LexMode {
            no_backslash_escapes: true,
            ..LexMode::default()
        };
        assert_eq!(
            normalize_body("'a\\' \n 'b' \n", no_backslash()),
            "'a\\'\n 'b'"
        );
        assert_eq!(
            normalize_body("'a\\' \n 'b' \n", LexMode::default()),
            "'a\\' \n 'b'"
        );
        assert_eq!(
            normalize_body("select 'a\\' \t\r\n'b'", no_backslash()),
            "select 'a\\'\n'b'"
        );
    }

    /// 조사 §5.2 catch :41 — 토큰화할 수 없으면(닫히지 않은 따옴표·주석) 원문을 JS trim 만 한다
    #[test]
    fn normalize_body_keeps_source_when_lexing_fails() {
        assert_eq!(
            normalize_body("  select 'x  ", LexMode::default()),
            "select 'x"
        );
        assert_eq!(
            normalize_body("\u{3000}select /* x", LexMode::default()),
            "select /* x"
        );
    }

    /// normalizeRoutineDdl: BOM·끝 ';' 하나를 떼고 맨 앞 `CREATE DEFINER=\S+ ` 를 'CREATE ' 로 바꾼다
    #[test]
    fn normalize_routine_ddl_drops_bom_definer_and_semicolon() {
        let cases = [
            (
                "\u{FEFF}CREATE DEFINER=`root`@`%` PROCEDURE `p`()\r\nBEGIN  \r\nEND;",
                "CREATE PROCEDURE `p`()\nBEGIN\nEND",
            ),
            (
                "CREATE DEFINER=`r`@`%`\tPROCEDURE p() SELECT 1",
                "CREATE DEFINER=`r`@`%`\tPROCEDURE p() SELECT 1",
            ),
            (
                "CREATE  DEFINER=x PROCEDURE p() SELECT 1;;",
                "CREATE  DEFINER=x PROCEDURE p() SELECT 1;",
            ),
            (
                "CREATE DEFINER=x PROCEDURE p() SELECT 'a  \r\n';",
                "CREATE PROCEDURE p() SELECT 'a  \r\n'",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(
                normalize_routine_ddl(input, LexMode::default()),
                expected,
                "{input:?}"
            );
        }
    }

    /// routineLexMode `/(^|,)NO_BACKSLASH_ESCAPES(,|$)/i`: 쉼표로 나눈 이름 하나가 ASCII 대소문자 무시로 같다 (ſ·켈빈 기호는 접지 않는다)
    #[test]
    fn routine_lex_mode_reads_one_comma_separated_name() {
        let cases = [
            (Some("STRICT_TRANS_TABLES,no_backslash_escapes"), true),
            (Some("NO_BACKSLASH_ESCAPESX"), false),
            (Some("X,NO_BACKSLASH_ESCAPES,Y"), true),
            (Some(" NO_BACKSLASH_ESCAPES"), false),
            (Some("NO_BACKſLASH_ESCAPES"), false),
            (Some("NO_BAC\u{212A}SLASH_ESCAPES"), false),
            (Some(""), false),
            (None, false),
        ];
        for (mode, expected) in cases {
            assert_eq!(
                routine_lex_mode(mode).no_backslash_escapes,
                expected,
                "{mode:?}"
            );
        }
    }
}
