//! .tdm 파일의 sqlite_schema 를 SQLite 를 거치지 않고 파일 바이트에서 읽는다.
//! SQLite 는 연결이 스키마를 처음 읽을 때 sqlite_stat1·sqlite_stat4 를 질의한다. 그 표의 열이 생성 열이면 식이 평가되므로 SQLite 보다 먼저 여기서 본다.
//! 따른 형식: <https://www.sqlite.org/fileformat2.html> 1.3(머리글)·1.6(b-tree 페이지)·1.7(넘침 페이지)·2.1(레코드)·2.6(스키마 표).
//! 정상 내보내기 파일에 없는 모양은 SQLite 가 읽어 주더라도 [`ReadFail::Malformed`] 다. 받는 모양은 SQLite 와 같은 바이트를 같은 뜻으로 읽는다
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// 스키마 행 상한. 지금 정상 내보내기는 47행이다 (앱 42, 파일 전용 3, 통계 2)
const MAX_SCHEMA_ROWS: usize = 512;
/// 스키마 레코드 바이트 합의 상한. 지금 정상 내보내기의 SQL 은 모두 합쳐 약 7KB 다 (가장 긴 것 537B)
const MAX_SCHEMA_BYTES: usize = 256 * 1024;
/// 읽는 페이지(b-tree·넘침) 수 상한. 지금 정상 내보내기는 4KB 페이지로 스키마 4쪽, 통계 2쪽이다
const MAX_PAGES: usize = 2048;

const HEADER_LEN: usize = 100;
const MAGIC: &[u8] = b"SQLite format 3\0";
const INTERIOR_TABLE: u8 = 0x05;
const LEAF_TABLE: u8 = 0x0d;
/// sqlite_schema 의 열: type, name, tbl_name, rootpage, sql
const SCHEMA_COLUMNS: usize = 5;

/// sqlite_schema 한 행
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SchemaRow {
    pub(super) kind: Option<String>,
    pub(super) name: Option<String>,
    pub(super) table: Option<String>,
    pub(super) root: Option<i64>,
    pub(super) sql: Option<String>,
}

#[derive(Debug)]
pub(super) enum ReadFail {
    /// 파일을 읽지 못했다 (서버 쪽 입출력 오류)
    Io(io::Error),
    /// 정상 내보내기 파일의 모양이 아니다
    Malformed,
}

impl From<io::Error> for ReadFail {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

type ReadResult<T> = Result<T, ReadFail>;

/// 파일에서 읽은 스키마. 통계 표의 행 수를 세려고 파일을 연 채로 둔다
pub(super) struct SchemaFile {
    pub(super) rows: Vec<SchemaRow>,
    pages: Pages,
}

impl SchemaFile {
    pub(super) fn open(path: &Path) -> ReadResult<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_LEN as u64 {
            return Err(ReadFail::Malformed);
        }
        let mut header = [0; HEADER_LEN];
        file.read_exact(&mut header)?;
        let (size, count) = page_geometry(&header, file_len)?;
        let mut pages = Pages {
            file,
            size,
            count,
            seen: HashSet::new(),
        };
        let rows = read_rows(&mut pages)?;
        Ok(Self { rows, pages })
    }

    /// root 에서 시작하는 표의 행 수와 payload 바이트 합이 상한 안인지. 넘으면 거기서 멈추고 Malformed 다 (넘침 페이지는 읽지 않는다)
    pub(super) fn check_size(
        &mut self,
        root: i64,
        max_rows: usize,
        max_bytes: u64,
    ) -> ReadResult<()> {
        let root = u32::try_from(root).map_err(|_| ReadFail::Malformed)?;
        let (mut rows, mut bytes) = (0_usize, 0_u64);
        walk(&mut self.pages, root, &mut |_, page| {
            for &cell in &page.cells {
                rows += 1;
                bytes = bytes.saturating_add(varint(&page.data, cell)?.0);
                if rows > max_rows || bytes > max_bytes {
                    return Err(ReadFail::Malformed);
                }
            }
            Ok(())
        })
    }
}

/// 머리글(1.3절)에서 페이지 크기와 수. 정상 내보내기 모양만 받는다: 예약 바이트 0(쓸 수 있는 크기 = 페이지 크기),
/// 머리글의 페이지 수가 유효하고 파일 길이와 맞음, 스키마 형식 4, UTF-8, auto/incremental vacuum 꺼짐
fn page_geometry(header: &[u8], file_len: u64) -> ReadResult<(usize, u32)> {
    let size = match u16_at(header, 16)? {
        1 => 65536,
        raw => raw,
    };
    let count = u32_at(header, 28)?;
    let is_valid = header.starts_with(MAGIC)
        && size.is_power_of_two()
        && size >= 512
        && matches!(byte(header, 18)?, 1 | 2)
        && matches!(byte(header, 19)?, 1 | 2)
        && byte(header, 20)? == 0
        && slice(header, 21, 3)? == [64, 32, 32]
        && u32_at(header, 24)? == u32_at(header, 92)?
        && count > 0
        && u64::from(count).checked_mul(size as u64) == Some(file_len)
        && u32_at(header, 44)? == 4
        // 커밋의 auto_vacuum 재배치는 빈 페이지 목록·ptrmap 을 따라 페이지를 옮기므로 스키마 잎을 바꿀 수 있다
        && u32_at(header, 52)? == 0
        && u32_at(header, 64)? == 0
        && u32_at(header, 56)? == 1;
    if is_valid {
        Ok((size, count))
    } else {
        Err(ReadFail::Malformed)
    }
}

struct Pages {
    file: File,
    size: usize,
    count: u32,
    /// 읽은 페이지. 다시 닿으면 고리이거나 두 트리가 겹친 것이라 받지 않는다
    seen: HashSet<u32>,
}

impl Pages {
    fn read(&mut self, number: u32) -> ReadResult<Vec<u8>> {
        if number == 0
            || number > self.count
            || self.seen.len() >= MAX_PAGES
            || !self.seen.insert(number)
        {
            return Err(ReadFail::Malformed);
        }
        let mut page = vec![0; self.size];
        self.file
            .seek(SeekFrom::Start(u64::from(number - 1) * self.size as u64))?;
        self.file.read_exact(&mut page)?;
        Ok(page)
    }
}

/// 표 b-tree 페이지 (1.6절). 1쪽의 b-tree 머리글은 파일 머리글 뒤에 있다
struct Page {
    data: Vec<u8>,
    /// 안쪽 페이지의 오른쪽 끝 자식. 잎이면 None
    right: Option<u32>,
    /// 셀 시작 위치 (셀 포인터 배열 순서)
    cells: Vec<usize>,
}

fn table_page(data: Vec<u8>, number: u32) -> ReadResult<Page> {
    let header = if number == 1 { HEADER_LEN } else { 0 };
    let (right, pointers) = match byte(&data, header)? {
        LEAF_TABLE => (None, header + 8),
        INTERIOR_TABLE => (Some(u32_at(&data, header + 8)?), header + 12),
        _ => return Err(ReadFail::Malformed),
    };
    let count = u16_at(&data, header + 3)?;
    let content = pointers + 2 * count;
    // 셀은 포인터 배열 뒤에서, 페이지 안에서 시작해야 한다
    let cells = (0..count)
        .map(|i| {
            let cell = u16_at(&data, pointers + 2 * i)?;
            if (content..data.len()).contains(&cell) {
                Ok(cell)
            } else {
                Err(ReadFail::Malformed)
            }
        })
        .collect::<ReadResult<Vec<_>>>()?;
    Ok(Page { data, right, cells })
}

/// 표 b-tree 를 재귀 없이 스택으로 돌며 잎 페이지마다 rowid 순으로 on_leaf 를 부른다. 기다리는 페이지도 상한에 넣어 센다
fn walk(
    pages: &mut Pages,
    root: u32,
    on_leaf: &mut dyn FnMut(&mut Pages, &Page) -> ReadResult<()>,
) -> ReadResult<()> {
    let mut stack = vec![root];
    while let Some(number) = stack.pop() {
        let page = table_page(pages.read(number)?, number)?;
        let Some(right) = page.right else {
            on_leaf(pages, &page)?;
            continue;
        };
        stack.push(right);
        for &cell in page.cells.iter().rev() {
            // 안쪽 셀: 왼쪽 자식 4바이트, rowid varint
            varint(&page.data, cell + 4)?;
            stack.push(u32_at(&page.data, cell)?);
        }
        if stack.len() + pages.seen.len() > MAX_PAGES {
            return Err(ReadFail::Malformed);
        }
    }
    Ok(())
}

fn read_rows(pages: &mut Pages) -> ReadResult<Vec<SchemaRow>> {
    let mut rows = Vec::new();
    let mut budget = MAX_SCHEMA_BYTES;
    walk(pages, 1, &mut |pages, page| {
        for &cell in &page.cells {
            if rows.len() >= MAX_SCHEMA_ROWS {
                return Err(ReadFail::Malformed);
            }
            rows.push(schema_row(&payload(pages, page, cell, &mut budget)?)?);
        }
        Ok(())
    })?;
    Ok(rows)
}

/// 잎 셀의 payload (1.6절 셀 모양, 1.7절 넘침 페이지). budget 은 남은 스키마 바이트이고, 넘치면 넘침 페이지를 읽기 전에 멈춘다
fn payload(pages: &mut Pages, page: &Page, cell: usize, budget: &mut usize) -> ReadResult<Vec<u8>> {
    let (len, len_size) = varint(&page.data, cell)?;
    let (_, rowid_size) = varint(&page.data, cell + len_size)?;
    let len = usize::try_from(len)
        .ok()
        .filter(|len| *len <= *budget)
        .ok_or(ReadFail::Malformed)?;
    *budget -= len;
    let start = cell + len_size + rowid_size;
    let local = local_len(len, pages.size);
    let mut payload = slice(&page.data, start, local)?.to_vec();
    let mut next = if local < len {
        u32_at(&page.data, start + local)?
    } else {
        0
    };
    while payload.len() < len {
        // 넘침 페이지: 다음 페이지 번호 4바이트, 나머지는 내용
        let overflow = pages.read(next)?;
        next = u32_at(&overflow, 0)?;
        let take = (len - payload.len()).min(pages.size - 4);
        payload.extend_from_slice(slice(&overflow, 4, take)?);
    }
    Ok(payload)
}

/// 표 잎 셀이 페이지에 두는 payload 길이 (1.6절: X = U-35, M = (U-12)*32/255-23, K = M+(P-M)%(U-4)). U 는 512 이상이다
fn local_len(len: usize, usable: usize) -> usize {
    let max = usable - 35;
    if len <= max {
        return len;
    }
    let min = (usable - 12) * 32 / 255 - 23;
    let surplus = min + (len - min) % (usable - 4);
    if surplus <= max { surplus } else { min }
}

/// 스키마 표 레코드 (2.1절): 머리글 길이, 열마다 serial type, 그 뒤 값. 정상 파일처럼 열은 꼭 5개이고 값이 payload 를 꼭 채운다
fn schema_row(payload: &[u8]) -> ReadResult<SchemaRow> {
    let (header_len, mut at) = varint(payload, 0)?;
    let header_len = usize::try_from(header_len).map_err(|_| ReadFail::Malformed)?;
    let mut serials = Vec::with_capacity(SCHEMA_COLUMNS);
    while at < header_len && serials.len() <= SCHEMA_COLUMNS {
        let (serial, size) = varint(payload, at)?;
        serials.push(serial);
        at += size;
    }
    if at != header_len || serials.len() != SCHEMA_COLUMNS {
        return Err(ReadFail::Malformed);
    }
    let mut body = header_len;
    let mut values = Vec::with_capacity(SCHEMA_COLUMNS);
    for serial in serials {
        let len = serial_len(serial)?;
        values.push((serial, slice(payload, body, len)?));
        body += len;
    }
    if body != payload.len() {
        return Err(ReadFail::Malformed);
    }
    let [kind, name, table, root, sql] = values.try_into().map_err(|_| ReadFail::Malformed)?;
    Ok(SchemaRow {
        kind: text(kind)?,
        name: text(name)?,
        table: text(table)?,
        root: integer(root)?,
        sql: text(sql)?,
    })
}

/// serial type 의 값 길이 (2.1절). 10·11 은 SQLite 내부용이라 파일에 나오지 않는다
fn serial_len(serial: u64) -> ReadResult<usize> {
    let len = match serial {
        0 | 8 | 9 => 0,
        1..=4 => serial,
        5 => 6,
        6 | 7 => 8,
        10 | 11 => return Err(ReadFail::Malformed),
        _ => (serial - 12) / 2,
    };
    usize::try_from(len).map_err(|_| ReadFail::Malformed)
}

/// NULL 이나 UTF-8 TEXT 만 받는다. NUL 은 SQLite 가 그 앞까지만 SQL 로 읽으므로 받지 않는다
fn text((serial, bytes): (u64, &[u8])) -> ReadResult<Option<String>> {
    match serial {
        0 => Ok(None),
        _ if serial >= 13 && serial % 2 == 1 && !bytes.contains(&0) => std::str::from_utf8(bytes)
            .map(|text| Some(text.to_owned()))
            .map_err(|_| ReadFail::Malformed),
        _ => Err(ReadFail::Malformed),
    }
}

/// NULL 이나 정수만 받는다 (큰 끝 2의 보수)
fn integer((serial, bytes): (u64, &[u8])) -> ReadResult<Option<i64>> {
    match serial {
        0 => Ok(None),
        8 => Ok(Some(0)),
        9 => Ok(Some(1)),
        1..=6 => {
            let sign = if bytes.first().is_some_and(|b| b & 0x80 != 0) {
                -1
            } else {
                0
            };
            Ok(Some(
                bytes.iter().fold(sign, |acc, &b| (acc << 8) | i64::from(b)),
            ))
        }
        _ => Err(ReadFail::Malformed),
    }
}

/// varint (1.6절). 9바이트짜리는 정상 스키마에 나오지 않고, SQLite 의 셀 길이 읽기와 뜻이 갈리므로 받지 않는다
fn varint(data: &[u8], at: usize) -> ReadResult<(u64, usize)> {
    let mut value = 0;
    for size in 1..=8 {
        let b = byte(data, at + size - 1)?;
        value = (value << 7) | u64::from(b & 0x7f);
        if b < 0x80 {
            return Ok((value, size));
        }
    }
    Err(ReadFail::Malformed)
}

fn slice(data: &[u8], at: usize, len: usize) -> ReadResult<&[u8]> {
    at.checked_add(len)
        .and_then(|end| data.get(at..end))
        .ok_or(ReadFail::Malformed)
}

fn byte(data: &[u8], at: usize) -> ReadResult<u8> {
    data.get(at).copied().ok_or(ReadFail::Malformed)
}

fn u16_at(data: &[u8], at: usize) -> ReadResult<usize> {
    let bytes = slice(data, at, 2)?
        .try_into()
        .map_err(|_| ReadFail::Malformed)?;
    Ok(usize::from(u16::from_be_bytes(bytes)))
}

fn u32_at(data: &[u8], at: usize) -> ReadResult<u32> {
    let bytes = slice(data, at, 4)?
        .try_into()
        .map_err(|_| ReadFail::Malformed)?;
    Ok(u32::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::TempDir;

    fn sqlite_file(page_size: u32, sql: &str) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("t.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!("PRAGMA page_size = {page_size}; {sql}"))
            .unwrap();
        conn.close().unwrap();
        (dir, path)
    }

    fn malformed(path: &Path) -> bool {
        matches!(SchemaFile::open(path), Err(ReadFail::Malformed))
    }

    /// 안쪽 페이지가 0셀로 오른쪽 자식만 가리키며 이어진 사슬 (b-tree 페이지 머리글만 쓴다)
    fn interior_chain(pages: u32) -> Vec<u8> {
        let size = 512_usize;
        let mut file = vec![0; size * pages as usize];
        file[..16].copy_from_slice(MAGIC);
        file[16..18].copy_from_slice(&512_u16.to_be_bytes());
        file[18..24].copy_from_slice(&[1, 1, 0, 64, 32, 32]);
        file[24..28].copy_from_slice(&1_u32.to_be_bytes());
        file[28..32].copy_from_slice(&pages.to_be_bytes());
        file[44..48].copy_from_slice(&4_u32.to_be_bytes());
        file[56..60].copy_from_slice(&1_u32.to_be_bytes());
        file[92..96].copy_from_slice(&1_u32.to_be_bytes());
        for number in 1..=pages {
            let at = (number as usize - 1) * size + if number == 1 { HEADER_LEN } else { 0 };
            let is_last = number == pages;
            file[at] = if is_last { LEAF_TABLE } else { INTERIOR_TABLE };
            if !is_last {
                file[at + 8..at + 12].copy_from_slice(&(number + 1).to_be_bytes());
            }
        }
        file
    }

    /// 표 count 개(표마다 자동·이름 있는 인덱스)와 넘침 페이지로 이어지는 긴 CHECK 표 하나
    fn tables_with_long_check(count: usize, check_len: usize) -> String {
        let tables: String = (0..count)
            .map(|i| format!("CREATE TABLE t{i} (id INTEGER PRIMARY KEY, name TEXT UNIQUE); CREATE INDEX ix{i} ON t{i} (name);"))
            .collect();
        let long = "x".repeat(check_len);
        format!("{tables}CREATE TABLE wide (a TEXT CHECK (a <> '{long}'));")
    }

    /// SQLite 가 만든 파일을 SQLite 가 읽은 것과 같은 행으로 읽는다 (안쪽 페이지·넘침 페이지 포함, 페이지 크기 512·65536)
    #[test]
    fn reads_the_rows_sqlite_reads() {
        for page_size in [512, 65536] {
            let (_dir, path) = sqlite_file(page_size, &tables_with_long_check(40, 3000));
            let conn = Connection::open(&path).unwrap();
            let mut stmt = conn
                .prepare("SELECT type, name, tbl_name, rootpage, sql FROM sqlite_schema")
                .unwrap();
            let expected: Vec<SchemaRow> = stmt
                .query_map([], |r| {
                    Ok(SchemaRow {
                        kind: r.get(0)?,
                        name: r.get(1)?,
                        table: r.get(2)?,
                        root: r.get(3)?,
                        sql: r.get(4)?,
                    })
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let file = SchemaFile::open(&path).unwrap_or_else(|e| panic!("{page_size}: {e:?}"));
            assert_eq!(file.rows, expected, "page size {page_size}");
        }
    }

    /// 파일의 어느 바이트를 바꿔도 패닉 없이 끝난다 (Ok 이거나 Malformed). 1쪽이 안쪽 페이지이고 넘침 페이지가 있는 파일이다
    #[test]
    fn any_changed_byte_ends_without_panic() {
        use std::io::Write;
        let (_dir, path) = sqlite_file(512, &tables_with_long_check(3, 1200));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes[HEADER_LEN], INTERIOR_TABLE);
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let mut put = |at: usize, value: u8| {
            file.seek(SeekFrom::Start(at as u64)).unwrap();
            file.write_all(&[value]).unwrap();
        };
        for (at, &original) in bytes.iter().enumerate() {
            for value in [0x00, 0xff] {
                put(at, value);
                let _ = SchemaFile::open(&path);
            }
            put(at, original);
        }
    }

    /// 행 수·SQL 바이트 상한을 넘으면 거기서 멈춘다
    #[test]
    fn stops_at_the_row_and_byte_limits() {
        let tables: String = (0..=MAX_SCHEMA_ROWS)
            .map(|i| format!("CREATE TABLE t{i} (a);"))
            .collect();
        let (_rows_dir, rows) = sqlite_file(4096, &tables);
        assert!(malformed(&rows));
        let big = format!(
            "CREATE TABLE big (a TEXT CHECK (a <> '{}'));",
            "x".repeat(MAX_SCHEMA_BYTES)
        );
        let (_bytes_dir, bytes) = sqlite_file(4096, &big);
        assert!(malformed(&bytes));
    }

    /// 0셀 안쪽 페이지 사슬은 읽는 페이지 상한에서 멈춘다 (SQLite 도 깊이 20 을 넘으면 손상으로 본다)
    #[test]
    fn stops_at_the_page_limit() {
        let dir = TempDir::new().unwrap();
        let short = dir.path().join("short.db");
        std::fs::write(&short, interior_chain(10)).unwrap();
        assert!(SchemaFile::open(&short).unwrap().rows.is_empty());
        let long = dir.path().join("long.db");
        std::fs::write(&long, interior_chain(MAX_PAGES as u32 + 1)).unwrap();
        assert!(malformed(&long));
    }

    /// 머리글은 정상 내보내기 모양만 받는다 (SQLite 가 먼저 거부하는 모양도 여기서 다시 본다). 페이지 크기 칸의 1 은 65536 이다
    #[test]
    fn page_geometry_takes_only_export_headers() {
        let file = interior_chain(1);
        let len = file.len() as u64;
        assert_eq!(page_geometry(&file, len).ok(), Some((512, 1)));
        let mut big = file.clone();
        big[16..18].copy_from_slice(&1_u16.to_be_bytes());
        assert_eq!(page_geometry(&big, 65536).ok(), Some((65536, 1)));
        let edits: [fn(&mut Vec<u8>); 13] = [
            |h| h[0] = b's',
            |h| h[16..18].copy_from_slice(&768_u16.to_be_bytes()),
            |h| h[16..18].copy_from_slice(&256_u16.to_be_bytes()),
            |h| h[18] = 3,
            |h| h[20] = 8,
            |h| h[21] = 65,
            |h| h[92] = 9,
            |h| h[28..32].copy_from_slice(&0_u32.to_be_bytes()),
            |h| h[28..32].copy_from_slice(&2_u32.to_be_bytes()),
            |h| h[44..48].copy_from_slice(&3_u32.to_be_bytes()),
            |h| h[56..60].copy_from_slice(&2_u32.to_be_bytes()),
            |h| h[52..56].copy_from_slice(&1_u32.to_be_bytes()),
            |h| h[64..68].copy_from_slice(&1_u32.to_be_bytes()),
        ];
        for (i, edit) in edits.iter().enumerate() {
            let mut header = file.clone();
            edit(&mut header);
            assert!(
                matches!(page_geometry(&header, len), Err(ReadFail::Malformed)),
                "edit {i}"
            );
        }
    }

    #[test]
    fn varint_and_local_payload_follow_the_file_format() {
        assert_eq!(varint(&[0x81, 0x00], 0).ok().map(|v| v.0), Some(128));
        assert!(matches!(varint(&[0xff; 9], 0), Err(ReadFail::Malformed)));
        assert!(matches!(varint(&[0x81], 0), Err(ReadFail::Malformed)));
        // U=4096: X=4061, M=489, K=M+(P-M)%(U-4)
        assert_eq!(local_len(4061, 4096), 4061);
        assert_eq!(local_len(10030, 4096), 489 + (10030 - 489) % 4092);
        assert_eq!(local_len(16383, 4096), 489);
    }
}
