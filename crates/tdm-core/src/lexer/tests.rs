use super::*;
use crate::js::{byte_to_utf16, utf16_slice};
use TokenType::{Ident, Number, Op, Word};

const STR: TokenType = TokenType::String;

fn assert_tokens(src: &str, expected: &[(TokenType, &str)]) {
    let toks = tokenize(src).unwrap();
    let got: Vec<(TokenType, &str)> = toks.iter().map(|t| (t.t, t.v.as_str())).collect();
    assert_eq!(got, expected, "{src:?}");
}

fn values(src: &str) -> Vec<String> {
    tokenize(src).unwrap().into_iter().map(|t| t.v).collect()
}

fn first(src: &str) -> String {
    tokenize(src).unwrap().into_iter().next().unwrap().v
}

fn lex_error(src: &str) -> CoreError {
    tokenize(src).unwrap_err()
}

fn tk(t: TokenType, v: &str, s: usize, e: usize) -> (TokenType, String, usize, usize) {
    (t, v.to_owned(), s, e)
}

/// 종류·값·UTF-16 위치. 바이트 위치로 자른 원문이 UTF-16 위치로 자른 원문과 같은지도 본다
fn positioned(src: &str, mode: LexMode) -> Vec<(TokenType, String, usize, usize)> {
    let toks = tokenize_with(src, mode).unwrap();
    for t in &toks {
        assert_eq!(
            &src[t.bs..t.be],
            utf16_slice(src, t.s, t.e),
            "{src:?} {t:?}"
        );
    }
    toks.into_iter().map(|t| (t.t, t.v, t.s, t.e)).collect()
}

/// 알림을 `이름 UTF-16자리` 로 적고, 함께 받은 바이트 자리도 모은다
#[derive(Default)]
struct Log(Vec<String>, Vec<Pos>);

impl Log {
    fn push(&mut self, event: String, at: Pos) {
        self.0.push(event);
        self.1.push(at);
    }

    /// 바이트 자리가 UTF-16 자리와 같은 글자를 가리킨다
    fn assert_bytes_match(&self, src: &str) {
        for at in &self.1 {
            assert_eq!(byte_to_utf16(src, at.byte), at.utf16, "{src:?} {at:?}");
        }
    }
}

impl LexWatch for Log {
    fn versioned(&mut self, at: Pos, digits: &str) {
        self.push(format!("versioned {} {digits}", at.utf16), at);
    }
    fn closed(&mut self, at: Pos) {
        self.push(format!("closed {}", at.utf16), at);
    }
    fn nested(&mut self, at: Pos) {
        self.push(format!("nested {}", at.utf16), at);
    }
    fn hinted(&mut self, at: Pos) {
        self.push(format!("hinted {}", at.utf16), at);
    }
    fn commented(&mut self, at: Pos) {
        self.push(format!("commented {}", at.utf16), at);
    }
    fn space(&mut self, at: Pos) {
        self.push(format!("space {}", at.utf16), at);
    }
}

/// TS: tokenize › 식별자·문자열·단어·숫자·기호를 구분한다
#[test]
fn tokenize_separates_ident_string_word_number_op() {
    assert_tokens(
        "`a``b` 'it''s' DEFAULT 10 (",
        &[
            (Ident, "a`b"),
            (STR, "it's"),
            (Word, "DEFAULT"),
            (Number, "10"),
            (Op, "("),
        ],
    );
}

/// TS: tokenize › 버전 주석 표식은 버리고 내용은 토큰으로 남긴다
#[test]
fn version_comment_marker_is_dropped_and_content_kept() {
    assert_eq!(
        values("KEY `k` (`c`) /*!80000 INVISIBLE */"),
        ["KEY", "k", "(", "c", ")", "INVISIBLE"]
    );
}

/// TS: tokenize › 일반 주석은 건너뛴다
#[test]
fn plain_comments_are_skipped() {
    assert_eq!(values("/* Table : x */ CREATE -- 끝\n"), ["CREATE"]);
}

/// TS: tokenize › -- 뒤에 공백·탭·개행·제어 문자가 오거나 입력이 끝나면 주석이다 (MySQL 서버 규칙, 11회차 3)
#[test]
fn dash_comment_needs_space_control_or_end() {
    assert_eq!(values("a --\tb\nc"), ["a", "c"]);
    assert_eq!(values("a --\nb"), ["a", "b"]);
    assert_eq!(values("a --\r\nb"), ["a", "b"]);
    assert_eq!(values("a --\u{1} b\nc"), ["a", "c"]);
    assert_eq!(values("a --"), ["a"]);
    assert_eq!(values("1--1"), ["1", "-", "-", "1"]);
    assert_eq!(values("a --b"), ["a", "-", "-", "b"]);
}

/// TS: tokenize › 백슬래시 이스케이프를 디코딩한다
#[test]
fn backslash_escapes_are_decoded() {
    assert_eq!(first("'a\\nb\\\\c'"), "a\nb\\c");
}

/// TS: tokenize › \% 와 \_ 는 백슬래시를 남기고, 모르는 이스케이프는 백슬래시를 버린다
#[test]
fn backslash_percent_and_underscore_keep_backslash() {
    assert_eq!(first("'rate 5\\% off'"), "rate 5\\% off");
    assert_eq!(first("'a\\_b'"), "a\\_b");
    assert_eq!(first("\"a\\%b\\_c\""), "a\\%b\\_c");
    assert_eq!(first("'a\\xb\\é'"), "axbé");
    assert_eq!(first("'\\\\%'"), "\\%");
}

/// TS: tokenize › NO_BACKSLASH_ESCAPES 에서는 \% 도 글자 그대로다
#[test]
fn no_backslash_escapes_keeps_backslash_percent() {
    let mode = LexMode {
        no_backslash_escapes: true,
        ..LexMode::default()
    };
    assert_eq!(tokenize_with("'a\\%b'", mode).unwrap()[0].v, "a\\%b");
}

/// TS: tokenize › 토큰 오프셋으로 원문을 복원할 수 있다
#[test]
fn token_offsets_restore_source() {
    let src = "COMMENT '한글, 쉼표'";
    let toks = tokenize(src).unwrap();
    let str = &toks[1];
    assert_eq!(utf16_slice(src, str.s, str.e), "'한글, 쉼표'");
    assert_eq!(&src[str.bs..str.be], "'한글, 쉼표'");
}

/// TS: tokenize › 닫히지 않은 문자열은 오류
#[test]
fn unclosed_string_is_error() {
    let e = lex_error("'abc");
    assert_eq!(e.kind, "LexError");
    assert!(e.message.contains("닫히지 않은 따옴표"), "{}", e.message);
}

/// TS: quote › MySQL SHOW CREATE 규칙으로 인용한다
#[test]
fn quotes_like_show_create() {
    assert_eq!(quote_ident("a`b"), "`a``b`");
    assert_eq!(quote_string("it's\n\\"), "'it''s\\n\\\\'");
    assert_eq!(quote_string("\0\u{1a}\r"), "'\\0\\Z\\r'");
}

/// TS: quote › 백슬래시를 남긴 \% 값은 \\% 로 인용해 다시 읽으면 같은 값이다
#[test]
fn backslash_percent_value_quotes_back_to_same_value() {
    assert_eq!(quote_string("rate 5\\% off"), "'rate 5\\\\% off'");
    assert_eq!(first(&quote_string("a\\_b\\%c")), "a\\_b\\%c");
}

/// TS: tableReferences · quotedIdentifiers › FROM/JOIN 뒤 식별자만 테이블 참조로 본다 (괄호 조인·schema.table·서브쿼리)
#[test]
fn table_references_take_identifiers_after_from_join() {
    let body = "select `a`.`id` AS `b`,(select count(0) from `c`) AS `n` from ((`a` join `shop`.`d` `x` on((`x`.`id` = `a`.`id`))) left join `e` on(true)) where (`a`.`k` = 'from `f`')";
    assert_eq!(table_references(body, None).unwrap(), ["c", "a", "d", "e"]);
}

/// TS: tableReferences · quotedIdentifiers › 문자열 안 식별자는 빼고, 닫히지 않은 따옴표면 undefined
#[test]
fn identifiers_in_strings_are_skipped_and_unclosed_is_none() {
    assert_eq!(
        quoted_identifiers("concat(_utf8mb4'`x`', `y`)").unwrap(),
        ["y"]
    );
    assert_eq!(quoted_identifiers("'abc"), None);
    assert_eq!(table_references("from `a` where 'x", None), None);
}

fn refs(relations: &[&str], routines: &[&str]) -> References {
    let owned = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    References {
        relations: owned(relations),
        routines: owned(routines),
    }
}

/// TS: viewReferences › FROM/JOIN 테이블(relations)과 함수 호출(routines)을 나눠 내고 별칭·컬럼·문자열은 뺀다
#[test]
fn view_references_split_relations_and_routines() {
    let body = "select `shop`.`tax`(`o`.`amt`) AS `chat_log`,'`log`' AS `s` from (`o` join `shop`.`m`) where coalesce(`o`.`x`, 0)";
    assert_eq!(
        view_references(body, None),
        Some(refs(&["o", "m"], &["tax", "coalesce"]))
    );
    assert_eq!(view_references("from `a` where 'x", None), None);
}

/// TS: viewReferences › 현재 스키마 목록을 주면 다른 스키마로 한정된 테이블·함수는 로컬 참조가 아니다 (11회차 6)
#[test]
fn local_schemas_drop_other_schema_references() {
    let body = "select `ext`.`fn`(`t`.`a`) AS `x`,`shop`.`g`() AS `y`,`h`() AS `z` from ((`ext`.`t` join `shop`.`m`) join `u`)";
    let shop = HashSet::from(["shop".to_owned()]);
    assert_eq!(
        view_references(body, Some(&shop)),
        Some(refs(&["m", "u"], &["g", "h"]))
    );
    assert_eq!(
        view_references(body, Some(&HashSet::new())),
        Some(refs(&["u"], &["h"]))
    );
    let candidates = ["t", "fn"].map(String::from);
    assert_eq!(
        object_references(body, &candidates, Some(&shop)),
        refs(&["m", "u"], &["g", "h"])
    );
}

/// TS: viewReferences › 토큰으로 나눌 수 없으면 후보 중 `이름` 이 나오는 것을 양쪽 모두로 본다 (안전 쪽)
#[test]
fn unlexable_body_counts_quoted_candidates_both_ways() {
    let candidates = ["f", "t", "u"].map(String::from);
    assert_eq!(
        object_references("select `f`() from `t` where 'x", &candidates, None),
        refs(&["f", "t"], &["f", "t"])
    );
}

/// TS: 16진수·비트 리터럴 › 0x…, 0b…, x'…', b'…' 는 한 토큰이다
#[test]
fn hex_and_bit_literals_are_one_token() {
    assert_tokens(
        "DEFAULT 0x00FF DEFAULT 0b101 DEFAULT X'0A0B' DEFAULT b'101' 0xZZ",
        &[
            (Word, "DEFAULT"),
            (Number, "0x00FF"),
            (Word, "DEFAULT"),
            (Number, "0b101"),
            (Word, "DEFAULT"),
            (Number, "X'0A0B'"),
            (Word, "DEFAULT"),
            (Number, "b'101'"),
            (Number, "0"),
            (Word, "xZZ"),
        ],
    );
}

/// 조사 H7: WORD_START·WORD_CHAR 의 `[\u0080-￿]` 는 대리 쌍 두 단위에 모두 맞는다 → U+0080 이상 모든 글자. 위치는 UTF-16 이다
#[test]
fn non_ascii_chars_are_word_chars_and_positions_are_utf16() {
    assert_eq!(
        positioned("😀a é1 1😀 a\u{85}b", LexMode::default()),
        [
            tk(Word, "😀a", 0, 3),
            tk(Word, "é1", 4, 6),
            tk(Number, "1", 7, 8),
            tk(Word, "😀", 8, 10),
            tk(Word, "a\u{85}b", 11, 14),
        ]
    );
}

/// 조사 §5.2: `/\s/` 는 토큰 앞에서만 JS 공백으로 건너뛰고, ASCII 밖 공백은 watch.space 로 알린다. 단어 안에서는 단어 글자다
#[test]
fn js_space_before_token_is_skipped_and_watched() {
    let src = "\u{A0}a,\u{3000}b,\u{FEFF}'c' \u{2028}d";
    let mut log = Log::default();
    let mode = LexMode {
        watch: Some(&mut log),
        ..LexMode::default()
    };
    assert_eq!(
        positioned(src, mode),
        [
            tk(Word, "a", 1, 2),
            tk(Op, ",", 2, 3),
            tk(Word, "b", 4, 5),
            tk(Op, ",", 5, 6),
            tk(STR, "c", 7, 10),
            tk(Word, "d", 12, 13),
        ]
    );
    assert_eq!(log.0, ["space 0", "space 3", "space 6", "space 11"]);
    log.assert_bytes_match(src);
    // U+0085 는 JS 공백이 아니라 단어 글자다
    assert_eq!(values("a\u{A0}b \u{85}c"), ["a\u{A0}b", "\u{85}c"]);
}

/// 실행 주석 표지·닫힘·안쪽 주석·힌트·일반 주석을 UTF-16 자리로 알린다. discardVersioned 는 번호 붙은 실행 주석을 주석으로 건너뛴다
#[test]
fn watch_reports_marks_comments_and_hints() {
    let mut log = Log::default();
    let mode = LexMode {
        watch: Some(&mut log),
        ..LexMode::default()
    };
    let src = "é /*!80000 a /* x */ */ /*+ h */ /* c */ b";
    let toks = tokenize_with(src, mode).unwrap();
    assert_eq!(
        toks.iter().map(|t| t.v.as_str()).collect::<Vec<_>>(),
        ["é", "a", "b"]
    );
    assert_eq!(
        log.0,
        [
            "versioned 2 80000",
            "nested 13",
            "closed 21",
            "hinted 24",
            "commented 33"
        ]
    );
    log.assert_bytes_match(src);
    let mut log = Log::default();
    let mode = LexMode {
        discard_versioned: true,
        watch: Some(&mut log),
        ..LexMode::default()
    };
    let toks = tokenize_with("/*!80000 x */ y /*! z */", mode).unwrap();
    assert_eq!(
        toks.iter().map(|t| t.v.as_str()).collect::<Vec<_>>(),
        ["y", "z"]
    );
    assert_eq!(log.0, ["versioned 16 ", "closed 22"]);
}

/// 조사 §5.2: sticky `HEX_BIT` 는 그 자리에서만 맞는다. 0x…·0b… 뒤에 단어 글자(ASCII 밖 글자 포함)가 오면 리터럴이 아니다
#[test]
fn hex_bit_literal_matches_only_at_token_start() {
    assert_eq!(
        positioned("1 0x1F ax'0A' 0x1G 0b2 x'0G'", LexMode::default()),
        [
            tk(Number, "1", 0, 1),
            tk(Number, "0x1F", 2, 6),
            tk(Word, "ax", 7, 9),
            tk(STR, "0A", 9, 13),
            tk(Number, "0", 14, 15),
            tk(Word, "x1G", 15, 18),
            tk(Number, "0", 19, 20),
            tk(Word, "b2", 20, 22),
            tk(Word, "x", 23, 24),
            tk(STR, "0G", 24, 28),
        ]
    );
    assert_eq!(
        positioned("0x1F😀", LexMode::default()),
        [tk(Number, "0", 0, 1), tk(Word, "x1F😀", 1, 6)]
    );
    assert_eq!(
        positioned("0x1F\u{A0}", LexMode::default()),
        [tk(Number, "0", 0, 1), tk(Word, "x1F\u{A0}", 1, 5)]
    );
    assert_eq!(
        positioned("X'0a'b", LexMode::default()),
        [tk(Number, "X'0a'", 0, 5), tk(Word, "b", 5, 6)]
    );
}

/// 조사 §5.2: `[0-9.]` 는 한 토큰이다 (`1.2.3`)
#[test]
fn digits_and_dots_are_one_number_token() {
    assert_eq!(
        positioned("1.2.3 .5 1..2", LexMode::default()),
        [
            tk(Number, "1.2.3", 0, 5),
            tk(Op, ".", 6, 7),
            tk(Number, "5", 7, 8),
            tk(Number, "1..2", 9, 13),
        ]
    );
}

/// 조사 §5.2: `ESCAPES[n] ?? n` — 모르는 이스케이프는 다음 글자(대리 쌍이면 글자 전체)를 그대로 둔다
#[test]
fn unknown_escape_keeps_the_next_char() {
    assert_eq!(first("'\\é\\😀\\q\\''"), "é😀q'");
    assert_eq!(first("'\\0\\Z\\b\\t\\r'"), "\0\u{1a}\u{8}\t\r");
    assert_eq!(first("`a\\nb`"), "a\\nb");
    assert_eq!(lex_error("'ab\\").message, "닫히지 않은 따옴표 (위치 0)");
}

/// 조사 §5.2: 오류 위치 `(위치 N)` 은 UTF-16 단위다
#[test]
fn error_positions_count_utf16_units() {
    assert_eq!(
        lex_error("😀 'abc"),
        CoreError::lex_error("닫히지 않은 따옴표 (위치 3)")
    );
    assert_eq!(
        lex_error("é😀 /* x"),
        CoreError::lex_error("닫히지 않은 주석 (위치 4)")
    );
}

/// mode 는 문자열마다 읽는다 (호출자가 도중에 바꾼다). 오류 뒤에는 토큰이 없다
#[test]
fn lex_tokens_reads_mode_per_string_and_stops_after_error() {
    let mut tokens = lex_tokens("'a\\nb' 'a\\nb'", LexMode::default(), Pos::default());
    assert_eq!(tokens.next().unwrap().unwrap().v, "a\nb");
    tokens.mode.no_backslash_escapes = true;
    assert_eq!(tokens.next().unwrap().unwrap().v, "a\\nb");
    assert!(tokens.next().is_none());
    let mut tokens = lex_tokens("a 'b", LexMode::default(), Pos::default());
    assert_eq!(tokens.next().unwrap().unwrap().v, "a");
    assert_eq!(
        tokens.next().unwrap().unwrap_err().message,
        "닫히지 않은 따옴표 (위치 2)"
    );
    assert!(tokens.next().is_none());
}

/// start 자리부터 읽는다. 그 앞에서 연 주석은 없는 것으로 본다 ('*/' 는 기호 둘)
#[test]
fn lex_tokens_starts_at_the_given_position() {
    let toks: Vec<Token> = lex_tokens("/* é */ b", LexMode::default(), Pos { utf16: 5, byte: 6 })
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        toks.iter()
            .map(|t| (t.t, t.v.as_str(), t.s, t.e, t.bs, t.be))
            .collect::<Vec<_>>(),
        [
            (Op, "*", 5, 6, 6, 7),
            (Op, "/", 6, 7, 7, 8),
            (Word, "b", 8, 9, 9, 10)
        ]
    );
}
