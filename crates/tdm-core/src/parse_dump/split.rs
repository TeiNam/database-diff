//! parse-dump.ts 의 문장 나누기 (splitStatements·splitDump·splitForApply·scanDump) 와 세션 SQL_MODE 추적
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

use regex_lite::Regex;

use crate::cursor::line_of;
use crate::delimiter_search::DelimiterSearch;
use crate::error::CoreError;
use crate::js::{
    Pos, SPACE_CHARS, SPACE_CLASS, is_js_space, js_trim, js_trim_start, regex, utf16_len,
};
use crate::lexer::{LexMode, LexTokens, LexWatch, Token, TokenType, lex_tokens};
use crate::normalize::routine_lex_mode;

/// `/^SET\s/i`: 세션 변수 설정 문장
pub(super) static SET_RE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?i)^SET{SPACE_CLASS}")));
/// SessionMode 저장: `/(@\w+)\s*=\s*@@(?:SESSION\.)?SQL_MODE\b/gi`
static SAVE_MODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(r"(?i)(@\w+){s}*={s}*@@(?:SESSION\.)?SQL_MODE\b"))
});
/// SessionMode 설정·복원: `/(?:^SET|[\s,])(?:SESSION\s+)?SQL_MODE\s*=\s*(?:'([^']*)'|(@\w+))/gi`
static SET_MODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    let s = SPACE_CLASS;
    regex(&format!(
        r"(?i)(?:^SET|[{SPACE_CHARS},])(?:SESSION{s}+)?SQL_MODE{s}*={s}*(?:'([^']*)'|(@\w+))"
    ))
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpStatement {
    pub ddl: String,
    pub line: usize,
    /// 이 문장을 읽을 때의 세션 SQL_MODE 에 NO_BACKSLASH_ESCAPES 가 있었는지
    pub no_backslash_escapes: bool,
    /// 구분자로 끝났는지 (false: 파일 끝에서 끊긴 마지막 문장)
    pub terminated: bool,
}

/// splitStatements 의 문장
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementText {
    pub ddl: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpScan<S = DumpStatement> {
    pub statements: Vec<S>,
    /// 파일이 문자열·주석 안에서 끝났다 (끊긴 파일). 그 앞까지의 문장만 statements 에 있고, 끊긴 문장은 terminated=false 로 남는다
    pub truncated: bool,
}

/// 실행 주석의 여는 표지 (ALTER 적용, 리뷰 11회차 R11-2): '/*!' 의 원문 자리와 뒤에 붙은 버전 숫자 ('' 은 번호 없는 '/*!').
/// digits 는 Rc 다: 중첩 주석마다 표지를 붙이므로 베끼면 O(주석 수 × 숫자 길이)다 (TS 는 같은 값을 가리킨다, fix1)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionMark {
    pub at: Pos,
    pub digits: Rc<str>,
}

/// 실행 주석 안에서 연 일반 블록 주석 (리뷰 14회차 F1): at 은 그 '/*' 의 자리, mark 는 렉서가 그때 열려 있다고 본 가장 안쪽 실행 주석의 표지
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NestedComment {
    pub at: Pos,
    pub mark: VersionMark,
}

/// 렉서가 주석으로 건너뛴 힌트 (리뷰 15회차 F4): at 은 그 '/*+' 의 자리, delimiter 는 그때의 구분자 (VersionMark.digits 처럼 나눠 쓴다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub at: Pos,
    pub delimiter: Rc<str>,
}

/// 원문의 한 구간에서 렉서가 알린 것 (TS LexNotes): marks 는 연 실행 주석 표지, spaces 는 공백으로 건너뛴 ASCII 밖 공백, closes 는 실행 주석을
/// 닫은 '*/', nested 는 실행 주석 안에서 연 일반 주석, hints 는 주석으로 건너뛴 힌트, comments 는 실행 주석 밖의 일반 블록 주석 '/*' 의 자리
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LexNotes {
    pub marks: Vec<VersionMark>,
    pub spaces: Vec<Pos>,
    pub closes: Vec<Pos>,
    pub nested: Vec<NestedComment>,
    pub hints: Vec<Hint>,
    pub comments: Vec<Pos>,
}

impl LexNotes {
    /// 원문 자리(UTF-16) from 앞의 것과 그 뒤의 것으로 가른다 (TS splitAt)
    fn split_at(self, from: usize) -> (Self, Self) {
        let (lead_marks, marks) = self.marks.into_iter().partition(|m| m.at.utf16 < from);
        let (lead_spaces, spaces) = self.spaces.into_iter().partition(|at| at.utf16 < from);
        let (lead_closes, closes) = self.closes.into_iter().partition(|at| at.utf16 < from);
        let (lead_nested, nested) = self.nested.into_iter().partition(|n| n.at.utf16 < from);
        let (lead_hints, hints) = self.hints.into_iter().partition(|h| h.at.utf16 < from);
        let (lead_comments, comments) = self.comments.into_iter().partition(|at| at.utf16 < from);
        let lead = Self {
            marks: lead_marks,
            spaces: lead_spaces,
            closes: lead_closes,
            nested: lead_nested,
            hints: lead_hints,
            comments: lead_comments,
        };
        let own = Self {
            marks,
            spaces,
            closes,
            nested,
            hints,
            comments,
        };
        (lead, own)
    }
}

/// DELIMITER 줄 (리뷰 15회차 F1·F2): at 은 DELIMITER 단어의 자리, from 은 그 앞 덩어리가 시작한 자리, end 는 그 줄의 끝(줄바꿈 자리),
/// delimiter 는 문장 나누기가 읽은 구분자, previous 는 그 앞의 구분자
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandLine {
    pub from: Pos,
    pub at: Pos,
    pub end: Pos,
    pub delimiter: String,
    pub previous: String,
}

/// 문장 앞(앞 문장 뒤부터)의 것: ends 는 그 안의 문장 없이 끝난 덩어리를 끝낸 구분자의 자리 (리뷰 13회차), commands 는 그 안의 DELIMITER 줄
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeadingNotes {
    pub notes: LexNotes,
    pub ends: Vec<Pos>,
    pub commands: Vec<CommandLine>,
}

/// ALTER 적용이 쓰는 문장 (splitForApply). offset: ddl 의 원문 자리. notes: 이 문장의 덩어리(앞 구분자·DELIMITER 줄 뒤부터 이 문장의 끝까지)에서
/// 렉서가 알린 것. leading: 그 앞의 문장 없이 끝난 덩어리와 DELIMITER 줄에서 알린 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyStatement {
    pub statement: DumpStatement,
    pub offset: Pos,
    pub notes: LexNotes,
    pub leading: LeadingNotes,
}

/// splitForApply 의 결과. trailing: 마지막 문장 뒤(문장 없이 끝난 덩어리·DELIMITER 줄·파일 끝)에서 렉서가 알린 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplySplit {
    pub statements: Vec<ApplyStatement>,
    pub trailing: LexNotes,
}

/// 문장 끝: 기본은 ';', 'DELIMITER x' 줄 뒤로는 x ('DELIMITER ;' 로 복귀, x 는 delimiter_arg). 문자열·주석 안의 구분자는 토큰화에서 이미 빠진다.
/// DELIMITER 줄은 클라이언트 명령이라 문장으로 내보내지 않고, 인자 뒤는 mysql 클라이언트처럼 읽지 않는다 (Scan::command)
pub fn split_statements(text: &str) -> Result<Vec<StatementText>, CoreError> {
    let statements = split_dump(text)?;
    Ok(statements
        .into_iter()
        .map(|s| StatementText {
            ddl: s.ddl,
            line: s.line,
        })
        .collect())
}

/// split_statements + 세션 SQL_MODE 추적. mysql 클라이언트처럼 SET … SQL_MODE 가 바꾼 문자열 규칙(NO_BACKSLASH_ESCAPES)으로 뒤 문장을 읽는다.
/// 닫히지 않은 문자열·주석은 LexError 로 실패한다
pub fn split_dump(text: &str) -> Result<Vec<DumpStatement>, CoreError> {
    Ok(scan(text, false, |statement, _, _| statement, None)?.statements)
}

/// ALTER 적용용 split_dump: 문장마다 원문 자리와 그 덩어리에서 렉서가 알린 것을 더하고, 마지막 문장 뒤의 것은 따로 넘긴다. 덤프 파서는 쓰지 않는다
pub fn split_for_apply(text: &str) -> Result<ApplySplit, CoreError> {
    let log = RefCell::new(ChunkLog::default());
    let make = |statement, offset, from| {
        let (notes, leading) = log.borrow_mut().take(from);
        ApplyStatement {
            statement,
            offset,
            notes,
            leading,
        }
    };
    let statements = scan(text, false, make, Some(&log))?.statements;
    Ok(ApplySplit {
        statements,
        trailing: log.into_inner().notes,
    })
}

/// 덤프 파일 읽기용: 닫히지 않은 문자열·주석에서 실패하지 않고 끊긴 파일로 표시한다 (그 문장은 terminated=false)
pub fn scan_dump(text: &str) -> Result<DumpScan, CoreError> {
    scan(text, true, |statement, _, _| statement, None)
}

/// 렉서가 알린 것을 모았다가 문장마다 그 덩어리의 것을 넘긴다. 그 앞의 문장이 없는 덩어리·DELIMITER 줄의 것은 덩어리의 것과 가르고(leading),
/// 마지막 문장 뒤의 것은 notes 에 남는다. 실행 주석 안의 일반 주석에는 렉서가 그때 열려 있다고 본 가장 안쪽 표지를 붙인다 (리뷰 14회차 F1)
struct ChunkLog {
    notes: LexNotes,
    ends: Vec<Pos>,
    commands: Vec<CommandLine>,
    /// 지금 구분자 (힌트에 붙인다)
    delimiter: Rc<str>,
    /// 렉서가 열려 있다고 보는 표지 (가장 안쪽이 끝). DELIMITER 줄 뒤에서 렉서를 새로 읽혀도 그 앞의 것은 남지만, 렉서는 새로 연 것만 닫고
    /// 그 안에서만 nested 를 알리므로 끝의 것은 늘 렉서의 가장 안쪽 것이다
    open: Vec<VersionMark>,
}

impl Default for ChunkLog {
    fn default() -> Self {
        Self {
            notes: LexNotes::default(),
            ends: Vec::new(),
            commands: Vec::new(),
            delimiter: ";".into(),
            open: Vec::new(),
        }
    }
}

impl ChunkLog {
    fn commanded(&mut self, from: Pos, at: Pos, end: Pos, delimiter: &str) {
        // DELIMITER 줄마다 그 줄의 인자와 앞 인자를 한 번씩만 베낀다 (합은 원문 길이다)
        let previous = std::mem::replace(&mut self.delimiter, delimiter.into());
        self.commands.push(CommandLine {
            from,
            at,
            end,
            delimiter: delimiter.to_owned(),
            previous: previous.to_string(),
        });
    }

    /// 문장 하나의 것: from(덩어리 시작) 뒤의 것은 그 문장의 것, 앞의 것과 구분자·DELIMITER 줄은 leading 이다
    fn take(&mut self, from: Pos) -> (LexNotes, LeadingNotes) {
        let (lead, own) = std::mem::take(&mut self.notes).split_at(from.utf16);
        let leading = LeadingNotes {
            notes: lead,
            ends: std::mem::take(&mut self.ends),
            commands: std::mem::take(&mut self.commands),
        };
        (own, leading)
    }
}

/// 렉서에 넘기는 ChunkLog 손잡이. scan 도 같은 기록에 구분자·DELIMITER 줄을 적어 RefCell 로 나눠 쓴다
/// (빌림은 겹치지 않는다: 렉서는 next() 안에서만, scan 은 그 밖에서만 적는다)
struct Watch<'l>(&'l RefCell<ChunkLog>);

impl LexWatch for Watch<'_> {
    fn versioned(&mut self, at: Pos, digits: &str) {
        let mut log = self.0.borrow_mut();
        let mark = VersionMark {
            at,
            digits: digits.into(),
        };
        log.notes.marks.push(mark.clone());
        log.open.push(mark);
    }

    fn closed(&mut self, at: Pos) {
        let mut log = self.0.borrow_mut();
        log.notes.closes.push(at);
        log.open.pop();
    }

    fn nested(&mut self, at: Pos) {
        let mut log = self.0.borrow_mut();
        if let Some(mark) = log.open.last().cloned() {
            log.notes.nested.push(NestedComment { at, mark });
        }
    }

    fn hinted(&mut self, at: Pos) {
        let mut log = self.0.borrow_mut();
        let delimiter = Rc::clone(&log.delimiter);
        log.notes.hints.push(Hint { at, delimiter });
    }

    fn commented(&mut self, at: Pos) {
        self.0.borrow_mut().notes.comments.push(at);
    }

    fn space(&mut self, at: Pos) {
        self.0.borrow_mut().notes.spaces.push(at);
    }
}

/// make(문장, offset, from): offset 은 ddl 의 원문 자리, from 은 그 덩어리가 시작한 자리 (앞 구분자·DELIMITER 줄 바로 뒤)
fn scan<S>(
    text: &str,
    lenient: bool,
    make: impl FnMut(DumpStatement, Pos, Pos) -> S,
    log: Option<&RefCell<ChunkLog>>,
) -> Result<DumpScan<S>, CoreError> {
    let mut watch = log.map(Watch);
    let mode = LexMode {
        watch: watch.as_mut().map(|w| w as &mut dyn LexWatch),
        ..LexMode::default()
    };
    let mut tokens = lex_tokens(text, mode, Pos::default());
    let mut s = Scan {
        text,
        log,
        make,
        out: Vec::new(),
        session: SessionMode::default(),
        lines: LineCounter {
            text,
            at: 0,
            line: 1,
        },
        start: None,
        from: Pos::default(),
        skip_until: Pos::default(),
        find: DelimiterSearch::new(text, ";", Pos::default()),
    };
    while let Some(next) = tokens.next() {
        match next {
            Ok(t) => s.token(&t, &mut tokens),
            Err(e) if lenient && e.kind == "LexError" => {
                s.finish(&mut tokens);
                return Ok(DumpScan {
                    statements: s.out,
                    truncated: true,
                });
            }
            Err(e) => return Err(e),
        }
    }
    s.finish(&mut tokens);
    Ok(DumpScan {
        statements: s.out,
        truncated: false,
    })
}

struct Scan<'a, 'l, S, M> {
    text: &'a str,
    log: Option<&'l RefCell<ChunkLog>>,
    make: M,
    out: Vec<S>,
    session: SessionMode,
    lines: LineCounter<'a>,
    /// 지금 문장의 첫 토큰 자리
    start: Option<Pos>,
    /// 지금 덩어리가 시작한 자리 (앞 구분자·DELIMITER 줄 바로 뒤)
    from: Pos,
    /// DELIMITER 줄·구분자를 건너뛸 끝 자리
    skip_until: Pos,
    /// 지금 구분자 찾기 (DELIMITER 줄이 바꾼다)
    find: DelimiterSearch<'a>,
}

impl<'a, S, M: FnMut(DumpStatement, Pos, Pos) -> S> Scan<'a, '_, S, M> {
    fn token(&mut self, t: &Token, tokens: &mut LexTokens<'a, '_>) {
        if t.be <= self.skip_until.byte {
            return;
        }
        if self.start.is_none() {
            self.from = self.skip_until;
            if is_delimiter_command(self.text, t) {
                self.command(t, tokens);
                return;
            }
        }
        // 구분자가 단어에 붙어 있어도(END$$) 문장 끝이다. 문자열·백틱 토큰 안은 보지 않는다
        let Some(at) = delimiter_at(&mut self.find, self.text, t) else {
            self.start.get_or_insert(pos_of(t));
            return;
        };
        match self.start.take().or((at.utf16 > t.s).then(|| pos_of(t))) {
            Some(start) => self.emit(start, at, true, tokens),
            None => {
                if let Some(log) = self.log {
                    log.borrow_mut().ends.push(at);
                }
            }
        }
        self.skip_until = Pos {
            utf16: at.utf16 + self.find.delimiter_len(),
            byte: at.byte + self.find.delimiter().len(),
        };
    }

    /// DELIMITER 줄 (리뷰 14회차 F3, mysql 클라이언트 실측): 클라이언트는 그 줄의 인자 뒤를 버리므로 렉서는 줄 끝에서 새로 읽는다.
    /// DELIMITER 단어 뒤에서 렉서가 알렸을 ASCII 밖 공백은 따옴표·주석 안의 것까지 알린다 — unicode-space 가 그 줄의 것도 거부한다 (보수적)
    fn command(&mut self, t: &Token, tokens: &mut LexTokens<'a, '_>) {
        let end = line_end(self.text, t);
        let arg = delimiter_arg(self.text.get(t.be..end.byte).unwrap_or_default());
        self.find = DelimiterSearch::new(self.text, arg, end);
        if let Some(log) = self.log {
            log.borrow_mut().commanded(self.from, pos_of(t), end, arg);
        }
        let mut mode = std::mem::take(&mut tokens.mode);
        if let Some(watch) = mode.watch.as_mut() {
            report_spaces(self.text, t, end, &mut **watch);
        }
        *tokens = lex_tokens(self.text, mode, end);
        self.skip_until = end;
    }

    fn emit(&mut self, start: Pos, end: Pos, terminated: bool, tokens: &mut LexTokens) {
        let ddl = js_trim(self.text.get(start.byte..end.byte).unwrap_or_default()).to_owned();
        let line = self.lines.at(start);
        self.session.apply(&ddl);
        let statement = DumpStatement {
            ddl,
            line,
            no_backslash_escapes: tokens.mode.no_backslash_escapes,
            terminated,
        };
        self.out.push((self.make)(statement, start, self.from));
        tokens.mode.no_backslash_escapes = self.session.no_backslash_escapes();
    }

    /// 파일 끝: 구분자 없이 끝난 문장을 끊긴 문장으로 내보낸다
    fn finish(&mut self, tokens: &mut LexTokens) {
        if let Some(start) = self.start.take() {
            let end = Pos {
                utf16: utf16_len(self.text),
                byte: self.text.len(),
            };
            self.emit(start, end, false, tokens);
        }
    }
}

fn pos_of(t: &Token) -> Pos {
    Pos {
        utf16: t.s,
        byte: t.bs,
    }
}

/// 위치 → 줄 번호. 문장 시작 위치는 앞으로만 가므로 지난 위치부터 줄바꿈만 더 센다 (line_of 는 매번 처음부터 센다)
struct LineCounter<'t> {
    text: &'t str,
    /// 여기(바이트)까지 셌다
    at: usize,
    line: usize,
}

impl LineCounter<'_> {
    fn at(&mut self, pos: Pos) -> usize {
        if pos.byte < self.at {
            return line_of(self.text, pos.utf16);
        }
        let gap = self
            .text
            .as_bytes()
            .get(self.at..pos.byte)
            .unwrap_or_default();
        self.line += gap.iter().filter(|&&b| b == b'\n').count();
        self.at = pos.byte;
        self.line
    }
}

/// 토큰 시작(';;' 처럼 여러 토큰에 걸칠 수 있음) 또는 단어·숫자 토큰 안의 구분자 자리. find 는 원문의 구분자를 차례로 찾는다 (리뷰 15회차 R15-2)
fn delimiter_at(find: &mut DelimiterSearch, text: &str, t: &Token) -> Option<Pos> {
    if matches!(t.t, TokenType::String | TokenType::Ident) {
        return None;
    }
    let reach = t.s + find.delimiter_len(); // t.s 에서 시작하는 구분자가 끝나는 자리
    let limit = if t.t == TokenType::Op {
        reach
    } else {
        t.e.max(reach)
    };
    let at = find.within(t.s, limit)?;
    Some(advance(text, pos_of(t), at))
}

/// from 에서 UTF-16 자리 to 까지 글자를 세어 나간 자리 (구분자 자리는 글자 경계다)
fn advance(text: &str, from: Pos, to: usize) -> Pos {
    let mut at = from;
    for c in text.get(from.byte..).unwrap_or_default().chars() {
        if at.utf16 >= to {
            break;
        }
        at.utf16 += c.len_utf16();
        at.byte += c.len_utf8();
    }
    at
}

/// SET 문이 바꾸는 세션 SQL_MODE: '@v = @@SQL_MODE' 는 저장, 'SQL_MODE = '…'' 는 설정, 'SQL_MODE = @v' 는 복원
#[derive(Default)]
struct SessionMode {
    current: String,
    saved: HashMap<String, String>,
}

impl SessionMode {
    fn no_backslash_escapes(&self) -> bool {
        routine_lex_mode(Some(&self.current)).no_backslash_escapes
    }

    fn apply(&mut self, ddl: &str) {
        if !SET_RE.is_match(ddl) {
            return;
        }
        // 같은 문장에서 저장을 모두 본 뒤 설정을 본다 (TS 와 같은 순서)
        for m in SAVE_MODE_RE.captures_iter(ddl) {
            if let Some(var) = m.get(1) {
                self.saved
                    .insert(var.as_str().to_lowercase(), self.current.clone());
            }
        }
        for m in SET_MODE_RE.captures_iter(ddl) {
            let restored = m
                .get(2)
                .and_then(|var| self.saved.get(&var.as_str().to_lowercase()));
            self.current = match m.get(1) {
                Some(value) => value.as_str().to_owned(),
                None => restored.cloned().unwrap_or_default(),
            };
        }
    }
}

/// t 가 있는 줄의 끝 (줄바꿈 자리, 없으면 원문 끝)
fn line_end(text: &str, t: &Token) -> Pos {
    let rest = text.get(t.bs..).unwrap_or_default();
    let len = rest.find('\n').unwrap_or(rest.len());
    Pos {
        utf16: t.s + utf16_len(&rest[..len]),
        byte: t.bs + len,
    }
}

/// DELIMITER 단어 뒤 줄 끝까지의 ASCII 밖 JS 공백 (TS afterCommand 의 `charCodeAt > 0x7f && /\s/`)
fn report_spaces(text: &str, t: &Token, end: Pos, watch: &mut dyn LexWatch) {
    let mut at = Pos {
        utf16: t.e,
        byte: t.be,
    };
    for c in text.get(t.be..end.byte).unwrap_or_default().chars() {
        if !c.is_ascii() && is_js_space(c) {
            watch.space(at);
        }
        at.utf16 += c.len_utf16();
        at.byte += c.len_utf8();
    }
}

/// DELIMITER 의 인자 (mysql 클라이언트 com_delimiter·get_arg, 8.4.11 실측): 앞 공백을 건너뛰고, 따옴표(' " `)로 시작하면 짝 따옴표 앞까지
/// (짝이 없으면 줄 끝까지), 아니면 첫 공백(' ') 앞까지다 — 탭은 인자를 끝내지 않는다. CRLF 의 '\r' 은 줄 끝으로 본다. 인자가 없으면 ';'
fn delimiter_arg(line: &str) -> &str {
    let rest = js_trim_start(line.strip_suffix('\r').unwrap_or(line));
    let arg = match rest.chars().next() {
        Some(quote @ ('\'' | '"' | '`')) => rest[1..].split(quote).next(),
        _ => rest.split(' ').next(),
    };
    arg.filter(|a| !a.is_empty()).unwrap_or(";")
}

/// 줄 맨 앞(JS 공백 제외)의 DELIMITER 단어 (Unicode 대문자로 견준다). 앞의 공백만 거슬러 보고 공백이 아닌 글자에서 곧 멈춘다 (리뷰 15회차 R15-1)
fn is_delimiter_command(text: &str, t: &Token) -> bool {
    t.t == TokenType::Word
        && t.v
            .chars()
            .flat_map(char::to_uppercase)
            .eq("DELIMITER".chars())
        && text
            .get(..t.bs)
            .unwrap_or_default()
            .chars()
            .rev()
            .take_while(|&c| c != '\n')
            .all(is_js_space)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// split-performance.test.ts 의 계약: 서버 한도 1,000,000자 스크립트를 3초 안에 나눈다 (판정 12)
    const MAX: usize = 1_000_000;
    const BOUND: Duration = Duration::from_secs(3);
    /// 구분자·버전 숫자 길이 (제한이 없다)
    const LONG: usize = 100_000;

    fn timed_split(text: &str) -> ApplySplit {
        assert_eq!(text.len(), MAX);
        let started = Instant::now();
        let split = split_for_apply(text).unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed < BOUND, "{elapsed:?}");
        split
    }

    /// TS split-performance.test.ts 'ALTER 적용 splitForApply — %s' 4개 (Task 14 에서 옮김): 리뷰 15회차 R15-1·R15-2·Claude F5.
    /// 고치기 전에는 한 줄에 되풀이한 DELIMITER 단어마다 줄 처음까지 되짚고, 긴 구분자의 같은 앞부분을 토큰마다 다시 견줘 제곱 시간이었다
    #[test]
    fn million_char_delimiter_scripts_split_in_time() {
        // 구분자로 바꾼 DELIMITER 단어를 한 줄에 되풀이한다 — 단어마다 문장 없는 덩어리가 끝난다 (Codex R15-1)
        let head = "ALTER TABLE member COMMENT 'x';\nDELIMITER DELIMITER\n/*a*/ ";
        let unit = "DELIMITER ";
        let count = (MAX - head.len()) / unit.len();
        let pad = " ".repeat(MAX - head.len() - count * unit.len());
        let repeated_word = format!("{head}{}{pad}", unit.repeat(count));
        // 10,001자 구분자의 앞 10,000자('!')를 연산자 토큰으로 되풀이한다 (Codex R15-2)
        let head = format!("DELIMITER {}x\nSELECT ", "!".repeat(10_000));
        let long_prefix = format!("{head}{};", "!".repeat(MAX - head.len() - 1));
        // ';DELIMITER' 를 한 줄에 되풀이한다 (Claude F5)
        let chunks = format!(
            "ALTER TABLE member ADD a INT;\n{}",
            ";DELIMITER".repeat(99_997)
        );
        // 긴 구분자의 앞뒤 부분('a')으로 된 단어 하나 — 단어 안의 구분자 찾기
        let half = "a".repeat(20_000);
        let head = format!("DELIMITER {half}b{half}\nSELECT ");
        let in_word = format!("{head}{};", "a".repeat(MAX - head.len() - 1));
        for (text, statements) in [
            (repeated_word, 1),
            (long_prefix, 1),
            (chunks, 99_998),
            (in_word, 1),
        ] {
            assert_eq!(timed_split(&text).statements.len(), statements);
        }
    }

    /// 리뷰 fix1 Important 1: 힌트마다 구분자를, 중첩 주석마다 표지를 베끼면 O(개수 × 길이)다 (1,000,000자에서 수 GB).
    /// TS 처럼 한 값을 나눠 쓰므로 모두 같은 Rc 를 가리킨다
    #[test]
    fn hints_and_nested_comments_share_long_values() {
        let head = format!("DELIMITER {}\n", "x".repeat(LONG));
        let count = (MAX - head.len()) / "/*+*/".len();
        let pad = " ".repeat(MAX - head.len() - count * "/*+*/".len());
        let split = timed_split(&format!("{head}{}{pad}", "/*+*/".repeat(count)));
        let hints = &split.trailing.hints;
        assert_eq!((split.statements.len(), hints.len()), (0, count));
        assert_eq!(hints[0].delimiter.len(), LONG);
        assert!(
            hints
                .iter()
                .all(|h| Rc::ptr_eq(&h.delimiter, &hints[0].delimiter))
        );

        let head = format!("/*!{} ", "9".repeat(LONG));
        let count = (MAX - head.len() - "*/".len()) / "/**/".len();
        let pad = " ".repeat(MAX - head.len() - "*/".len() - count * "/**/".len());
        let split = timed_split(&format!("{head}{}{pad}*/", "/**/".repeat(count)));
        let nested = &split.trailing.nested;
        assert_eq!((split.statements.len(), nested.len()), (0, count));
        let first = &split.trailing.marks[0];
        assert_eq!(first.digits.len(), LONG);
        assert!(
            nested
                .iter()
                .all(|n| Rc::ptr_eq(&n.mark.digits, &first.digits))
        );
    }
}
