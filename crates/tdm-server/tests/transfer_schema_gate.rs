//! 가져오기 스키마 검사 (TS 대응 없음): 받은 .tdm 의 스키마가 그 user_version 의 정상 내보내기와 다르면 식을 평가하기 전에 400 이다.
//! 바탕은 Node 0.1.x 가 내보낸 `g4-single.tdm` 이다. 꾸민 식은 없는 함수 `tdm_probe()` 를 부른다 — 평가되면 그 이름이 든 오류가 먼저 나므로,
//! 정확히 STRUCTURE 문구면 평가 전에 거부한 것이다. 바이트를 망가뜨린 파일도 제한 시간 안에 400 으로 끝나야 한다
mod common;
#[path = "golden/replay.rs"]
mod replay;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use axum::http::StatusCode;
use rusqlite::Connection;
use tdm_server::db::connection::open_db;
use tdm_server::errors::AppError;
use tdm_server::services::transfer::bundle::open_bundle;
use tdm_server::services::transfer::crypto::decrypt_bundle;
use tdm_server::services::transfer::import::{ImportOptions, import_bundle};
use tempfile::TempDir;

const STRUCTURE: &str = "내보내기 파일의 표 구조가 이 앱과 다릅니다";
/// 망가진 파일도 이 안에 끝나야 한다. 고리를 돌거나 큰 길이를 믿으면 넘긴다 (다른 빌드와 함께 돌아도 넉넉하게)
const DEADLINE: Duration = Duration::from_secs(30);
const PAGE_SIZE: usize = 4096;

/// g4-single 을 한 번만 푼다 (scrypt 키 만들기는 프로세스에서 동시 2개까지다)
fn golden_plain() -> &'static [u8] {
    static PLAIN: OnceLock<Vec<u8>> = OnceLock::new();
    PLAIN.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        let dest = dir.path().join("g4-single.sqlite");
        decrypt_bundle(
            &replay::golden_path("g4-single.tdm"),
            &dest,
            replay::PASSPHRASE,
        )
        .unwrap();
        let plain = fs::read(&dest).unwrap();
        assert_eq!(
            usize::from(u16::from_be_bytes([plain[16], plain[17]])),
            PAGE_SIZE
        );
        plain
    })
}

struct Tmp {
    path: PathBuf,
    _dir: TempDir,
}

/// 골든 파일을 SQLite 로 고친다
fn edited(edit: impl FnOnce(&Connection)) -> Tmp {
    edited_from(golden_plain(), edit)
}

fn edited_from(bytes: &[u8], edit: impl FnOnce(&Connection)) -> Tmp {
    let dir = TempDir::with_prefix("tdm-gate-test-").unwrap();
    let path = dir.path().join("in.tdm");
    fs::write(&path, bytes).unwrap();
    let conn = Connection::open(&path).unwrap();
    edit(&conn);
    conn.close().unwrap();
    Tmp { path, _dir: dir }
}

/// 파일 바이트를 직접 고친다
fn patched(tmp: Tmp, patch: impl FnOnce(&mut Vec<u8>)) -> Tmp {
    let mut bytes = fs::read(&tmp.path).unwrap();
    patch(&mut bytes);
    fs::write(&tmp.path, bytes).unwrap();
    tmp
}

/// writable_schema 로 저장된 DDL 원문만 바꾼다 (행 데이터는 그대로)
fn rewrite_sql(conn: &Connection, name: &str, from: &str, to: &str) {
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name = ?",
            [name],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.contains(from), "{name}: {sql}");
    conn.execute_batch("PRAGMA writable_schema = ON").unwrap();
    conn.execute(
        "UPDATE sqlite_schema SET sql = ? WHERE name = ?",
        (sql.replacen(from, to, 1), name),
    )
    .unwrap();
    conn.execute_batch("PRAGMA writable_schema = OFF").unwrap();
}

/// sqlite_schema b-tree 의 페이지 번호 (dbstat, 트리 순서)
fn schema_pages(path: &Path, page_type: &str) -> Vec<usize> {
    let conn = Connection::open(path).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT pageno FROM dbstat WHERE name = 'sqlite_schema' AND pagetype = ? ORDER BY path",
        )
        .unwrap();
    stmt.query_map([page_type], |r| r.get::<_, i64>(0))
        .unwrap()
        .map(|page| usize::try_from(page.unwrap()).unwrap())
        .collect()
}

/// 잎 페이지(1쪽이 아님)에서 payload 길이 varint 가 2바이트인 첫 셀의 파일 위치
fn two_byte_length_cell(bytes: &[u8], page: usize) -> usize {
    let start = (page - 1) * PAGE_SIZE;
    let cells = usize::from(u16::from_be_bytes([bytes[start + 3], bytes[start + 4]]));
    (0..cells)
        .map(|i| {
            let at = start + 8 + 2 * i;
            start + usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]))
        })
        .find(|&cell| bytes[cell] >= 0x80 && bytes[cell + 1] < 0x80)
        .expect("SQL 이 127바이트를 넘는 행이 있다")
}

fn page_start(page: usize) -> usize {
    (page - 1) * PAGE_SIZE
}

/// 다른 스레드에서 열고 DEADLINE 안에 끝나는지 본다
fn rejected_in_time(path: &Path) -> AppError {
    let path = path.to_owned();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(open_bundle(&path).err());
    });
    receiver
        .recv_timeout(DEADLINE)
        .expect("제한 시간 안에 끝나야 한다")
        .expect("거부해야 한다")
}

fn assert_rejected(tmp: &Tmp, message: &str) {
    let err = rejected_in_time(&tmp.path);
    assert_eq!(
        (err.status, err.message.as_str()),
        (StatusCode::BAD_REQUEST, message)
    );
}

fn assert_structure(tmp: &Tmp) {
    assert_rejected(tmp, STRUCTURE);
}

/// Node 0.1.x 파일과, ANALYZE 로 통계 행을 채운 파일은 받는다
#[test]
fn accepts_the_node_fixture_and_real_stat_rows() {
    let plain = edited(|_| {});
    open_bundle(&plain.path).unwrap_or_else(|e| panic!("{}", e.message));
    let analyzed = edited(|f| {
        f.execute_batch("ANALYZE").unwrap();
        let samples: i64 = f
            .query_row("SELECT count(*) FROM sqlite_stat4", [], |r| r.get(0))
            .unwrap();
        assert!(samples > 0);
    });
    open_bundle(&analyzed.path).unwrap_or_else(|e| panic!("{}", e.message));
}

/// (a) 보통 열을 같은 이름·타입의 VIRTUAL 생성 열로 바꿨다
#[test]
fn rejects_a_column_turned_into_a_virtual_generated_column() {
    assert_structure(&edited(|f| {
        rewrite_sql(
            f,
            "databases",
            "description TEXT,",
            "description TEXT AS (tdm_probe()) VIRTUAL,",
        );
    }));
}

/// (b) 기준에 없는 CHECK
#[test]
fn rejects_an_extra_check() {
    assert_structure(&edited(|f| {
        rewrite_sql(
            f,
            "databases",
            "description TEXT,",
            "description TEXT CHECK (tdm_probe()),",
        );
    }));
}

/// (c) 인덱스에 부분 인덱스 WHERE 를 붙였다 (기준 스키마에는 부분 인덱스가 없다)
#[test]
fn rejects_a_changed_partial_index_where() {
    assert_structure(&edited(|f| {
        rewrite_sql(
            f,
            "ux_databases_uid",
            "ON databases (uid)",
            "ON databases (uid) WHERE tdm_probe()",
        );
    }));
}

/// (d) 식 인덱스를 더했다
#[test]
fn rejects_an_added_expression_index() {
    assert_structure(&edited(|f| {
        f.execute_batch("CREATE INDEX ix_probe ON databases (abs(id))")
            .unwrap();
        rewrite_sql(f, "ix_probe", "abs(id)", "tdm_probe(id)");
    }));
}

/// (e) transfer_refs 의 STRICT 를 뺐거나 열을 더했다
#[test]
fn rejects_file_tables_without_strict_or_with_another_column() {
    assert_structure(&edited(|f| {
        rewrite_sql(f, "transfer_refs", ") STRICT", ")");
    }));
    assert_structure(&edited(|f| {
        f.execute_batch("ALTER TABLE transfer_refs ADD COLUMN note TEXT")
            .unwrap();
    }));
}

/// SQLite 는 스키마를 읽을 때 sqlite_stat1 을 질의하므로 통계 표의 생성 열은 연결이 스키마를 읽기 전에 거른다
#[test]
fn rejects_a_stat_table_with_a_generated_column() {
    assert_structure(&edited(|f| {
        rewrite_sql(f, "sqlite_stat1", "stat)", "stat AS (tdm_probe()))");
    }));
}

/// SQLite 는 스키마를 읽을 때 통계 행을 모두 메모리에 올리므로 ANALYZE 가 남기는 것보다 훨씬 많으면 받지 않는다
#[test]
fn rejects_stat_tables_with_far_more_rows_than_analyze_writes() {
    assert_structure(&edited(|f| {
        f.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
             INSERT INTO sqlite_stat1 SELECT 'databases', NULL, '1' FROM n",
        )
        .unwrap();
    }));
}

/// 행 수가 적어도 sample 바이트가 ANALYZE 가 남기는 것보다 훨씬 크면 받지 않는다 (SQLite 는 sample 을 연결이 닫힐 때까지 메모리에 둔다)
#[test]
fn rejects_stat_tables_with_far_more_bytes_than_analyze_writes() {
    assert_structure(&edited(|f| {
        f.execute_batch(
            "ANALYZE;
             INSERT INTO sqlite_stat4 VALUES ('databases', 'ux_databases_uid', '1 1', '0 0', '0 0', zeroblob(17 * 1024 * 1024))",
        )
        .unwrap();
    }));
}

/// 잘린 파일과 페이지 크기가 틀린 머리글은 스키마 검사 앞의 `PRAGMA application_id` 에서 SQLite 가 먼저 거부한다 (스키마는 읽지 않는다)
#[test]
fn rejects_a_truncated_file_and_a_bad_page_size() {
    assert_rejected(
        &patched(edited(|_| {}), |b| b.truncate(b.len() / 2)),
        "내보내기 파일(.tdm)이 아닙니다 (database disk image is malformed)",
    );
    assert_rejected(
        &patched(edited(|_| {}), |b| b[16..18].copy_from_slice(&[0x03, 0x00])),
        "내보내기 파일(.tdm)이 아닙니다 (file is not a database)",
    );
}

/// SQLite 가 열어 주는 머리글이라도 내보내기와 다르면 받지 않는다: UTF-8 이 아닌 인코딩, 예약 바이트, 페이지 수가 파일 길이보다 작음
#[test]
fn rejects_headers_unlike_an_export() {
    let edits: [fn(&mut Vec<u8>); 3] = [
        |b| b[56..60].copy_from_slice(&2_u32.to_be_bytes()),
        |b| b[20] = 8,
        |b| {
            let count = u32::from_be_bytes([b[28], b[29], b[30], b[31]]);
            b[28..32].copy_from_slice(&(count - 1).to_be_bytes());
        },
    ];
    for edit in edits {
        assert_structure(&patched(edited(|_| {}), edit));
    }
}

/// 정상 내보내기에서 0 인 auto_vacuum(머리글 52)·incremental vacuum(64)은 받지 않는다. 커밋의 페이지 재배치가 스키마 잎을 바꿀 수 있다
#[test]
fn rejects_vacuum_mode_headers() {
    assert_structure(&edited(|f| {
        f.execute_batch("PRAGMA auto_vacuum = FULL; VACUUM;")
            .unwrap()
    }));
    assert_structure(&patched(edited(|_| {}), |b| {
        b[64..68].copy_from_slice(&1_u32.to_be_bytes())
    }));
}

/// 1쪽(안쪽 페이지)의 첫 셀 포인터가 페이지 밖을 가리킨다
#[test]
fn rejects_a_cell_pointer_outside_the_page() {
    let tmp = edited(|_| {});
    assert_eq!(schema_pages(&tmp.path, "internal"), [1]);
    assert_structure(&patched(tmp, |b| {
        b[112..114].copy_from_slice(&[0xff, 0xff])
    }));
}

/// 셀의 payload 길이가 페이지보다 크다 (넘침 페이지 번호 자리에 SQL 글자가 읽힌다)
#[test]
fn rejects_a_cell_longer_than_its_page() {
    let tmp = edited(|_| {});
    let leaf = schema_pages(&tmp.path, "leaf")[0];
    assert_structure(&patched(tmp, |b| {
        let cell = two_byte_length_cell(b, leaf);
        b[cell..cell + 2].copy_from_slice(&[0xff, 0x7f]);
    }));
}

/// 9바이트 varint 는 SQLite 와 길이 읽기가 갈리므로 받지 않는다
#[test]
fn rejects_a_nine_byte_varint() {
    let tmp = edited(|_| {});
    let leaf = schema_pages(&tmp.path, "leaf")[0];
    assert_structure(&patched(tmp, |b| {
        let cell = two_byte_length_cell(b, leaf);
        b[cell..cell + 9].fill(0xff);
    }));
}

/// 넘침 페이지 사슬이 자기 자신으로 돌아온다
#[test]
fn rejects_an_overflow_chain_loop() {
    let tmp = edited(|f| {
        let long = "x".repeat(10_000);
        f.execute_batch(&format!(
            "CREATE TABLE zz_wide (a TEXT CHECK (a <> '{long}'))"
        ))
        .unwrap();
    });
    let overflow = schema_pages(&tmp.path, "overflow");
    assert!(overflow.len() >= 2, "{overflow:?}");
    assert_structure(&patched(tmp, |b| {
        let first = page_start(overflow[0]);
        b[first..first + 4].copy_from_slice(&u32::try_from(overflow[0]).unwrap().to_be_bytes());
    }));
}

/// 1쪽의 오른쪽 끝 자식이 1쪽 자신이다
#[test]
fn rejects_an_interior_page_pointing_to_itself() {
    let tmp = edited(|_| {});
    assert_eq!(schema_pages(&tmp.path, "internal"), [1]);
    assert_structure(&patched(tmp, |b| {
        b[108..112].copy_from_slice(&1_u32.to_be_bytes())
    }));
}

/// 스키마 SQL 이 상한(정상의 수십 배)을 넘으면 넘침 페이지를 읽기 전에 멈춘다 (참이 되는 긴 CHECK 라 고치기 전에는 받았다)
#[test]
fn rejects_schema_sql_beyond_the_limit() {
    assert_structure(&edited(|f| {
        let long = "x".repeat(300 * 1024);
        rewrite_sql(
            f,
            "databases",
            "description TEXT,",
            &format!("description TEXT CHECK (description <> '{long}'),"),
        );
    }));
}

/// 모양은 맞지만 행 추정값을 꾸민 sqlite_stat1: 표마다 1행, 인덱스마다 키가 하나로 다 갈린다고 적는다
const SKEWED_STATS: &str = "
    ANALYZE;
    DELETE FROM sqlite_stat1;
    DELETE FROM sqlite_stat4;
    INSERT INTO sqlite_stat1 SELECT name, NULL, '1' FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%';
    INSERT INTO sqlite_stat1 SELECT tbl_name, name, '1 1 1 1 1 1' FROM sqlite_schema WHERE type = 'index';";
/// SQLite 는 통계 표를 이름의 대소문자 없이 찾으므로 SQLITE_STAT1 로 적힌 표도 통계다
const UPPER_STAT1: &str = "
    PRAGMA writable_schema = ON;
    UPDATE sqlite_schema SET name = 'SQLITE_STAT1', tbl_name = 'SQLITE_STAT1', sql = 'CREATE TABLE SQLITE_STAT1(tbl,idx,stat)' WHERE name = 'sqlite_stat1';
    PRAGMA writable_schema = OFF;";
/// verify_hashes(bundle.rs)의 원문 LEFT JOIN 과 merge.rs 의 BUNDLE_VERSIONS 를 그대로 옮겼다
const SOURCE_JOIN: &str = "SELECT s.source_text, v.source_sha256 FROM schema_versions v LEFT JOIN schema_version_sources s ON s.version_id = v.id";
const BUNDLE_VERSIONS: &str = "
  SELECT v.id, v.version_no, v.source_format, v.source_filename, v.source_sha256, v.model_hash, v.note, v.uploaded_at, u.username
    FROM schema_versions v JOIN users u ON u.id = v.uploaded_by
   WHERE v.schema_id = ? AND v.version_no IN (SELECT value FROM json_each(?)) ORDER BY v.version_no";

/// EXPLAIN QUERY PLAN 의 detail 들
fn plans(conn: &Connection) -> [String; 2] {
    let plan = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = stmt.query_map(params, |r| r.get::<_, String>(3)).unwrap();
        rows.map(Result::unwrap).collect::<Vec<_>>().join("; ")
    };
    [plan(SOURCE_JOIN, &[]), plan(BUNDLE_VERSIONS, &[&1, &"[1]"])]
}

/// 꾸민 통계는 검증·병합 질의를 PK SEARCH 에서 SCAN 으로 바꿔 행 수의 제곱만큼 일하게 한다 (앱 DB 잠금 아래에서).
/// 받은 연결은 통계를 비운 파일을 다시 연 것이라 기본 계획이고, 가져오기도 된다
#[test]
fn bundle_connections_plan_without_the_files_stats() {
    for upper in ["", UPPER_STAT1] {
        let skewed = edited(|f| f.execute_batch(&format!("{SKEWED_STATS}{upper}")).unwrap());
        let [join, versions] = plans(&Connection::open(&skewed.path).unwrap());
        assert!(join.contains("SCAN s"), "{upper}: {join}");
        assert!(versions.contains("SCAN u"), "{upper}: {versions}");
        let bundle = open_bundle(&skewed.path).unwrap_or_else(|e| panic!("{}", e.message));
        let [join, versions] = plans(&bundle.conn);
        let search = "USING INTEGER PRIMARY KEY";
        assert!(
            join.contains(&format!("SEARCH s {search}")),
            "{upper}: {join}"
        );
        assert!(
            versions.contains(&format!("SEARCH u {search}")),
            "{upper}: {versions}"
        );
    }

    let db = open_db(":memory:").unwrap();
    let conn = db.lock();
    common::insert_user(&conn, "root", "h", "admin");
    let opts = ImportOptions {
        choices: HashMap::new(),
        importer_id: 1,
        dry_run: false,
    };
    let fresh = edited(|f| f.execute_batch(SKEWED_STATS).unwrap());
    let report =
        import_bundle(&conn, &fresh.path, &opts, &mut |_| {}).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(report.applied);
}

/// 머리글 48(기본 캐시 크기)은 스키마를 읽을 때 연결의 캐시 한도가 된다. 받은 연결은 SQLite 기본값을 쓴다
#[test]
fn bundle_connections_use_the_default_cache_size() {
    let tmp = patched(edited(|_| {}), |b| {
        b[48..52].copy_from_slice(&1_000_000_u32.to_be_bytes())
    });
    let bundle = open_bundle(&tmp.path).unwrap_or_else(|e| panic!("{}", e.message));
    let default: i64 = Connection::open_in_memory()
        .unwrap()
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .unwrap();
    let cache: i64 = bundle
        .conn
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cache, default);
}

const CORRUPT: &str = "내보내기 파일이 손상되었습니다";
const PTRMAP_FREEPAGE: u8 = 2;
const PTRMAP_BTREE: u8 = 5;

/// 리뷰 탐침(av_mode)의 꾸민 auto_vacuum 파일: 빈 페이지 목록의 줄기 T 가 게이트가 본 sqlite_schema 잎 L 을 잎으로 적고,
/// ptrmap 은 끝 페이지 Q(databases 에 tdm_probe() CHECK 를 넣은 잎)를 안쪽 페이지 P 의 자식으로 적는다. 커밋이 Q 를 L 자리로 옮긴다
fn relocating_free_list() -> Tmp {
    let base = edited(|f| {
        f.execute_batch("PRAGMA auto_vacuum = FULL; ANALYZE; VACUUM;")
            .unwrap()
    });
    let bytes = fs::read(&base.path).unwrap();
    let leaves = schema_pages(&base.path, "leaf");
    let evil = edited_from(&bytes, |f| {
        let check = "description TEXT CHECK (tdm_probe()),";
        rewrite_sql(f, "databases", "description TEXT,", check)
    });
    // 트리 모양은 같아야 한다. 빈 자리에 옛 바이트가 남을 수 있어 잎은 꾸민 식이 든 쪽으로 고른다
    assert_eq!(schema_pages(&evil.path, "leaf"), leaves);
    let evil_bytes = fs::read(&evil.path).unwrap();
    let page = |no: usize| &evil_bytes[page_start(no)..page_start(no + 1)];
    let leaf = *leaves
        .iter()
        .find(|&&no| page(no).windows(11).any(|w| w == b"tdm_probe()"))
        .unwrap();
    let n = bytes.len() / PAGE_SIZE;
    let (p_no, t_no, q_no) = (n + 1, n + 2, n + 3);
    assert!(q_no - 3 < PAGE_SIZE / 5, "ptrmap 2쪽 밖");
    let be = |v: usize| u32::try_from(v).unwrap().to_be_bytes();
    let mut p_page = vec![0; PAGE_SIZE];
    p_page[0] = 0x05;
    p_page[5..7].copy_from_slice(&u16::try_from(PAGE_SIZE).unwrap().to_be_bytes());
    p_page[8..12].copy_from_slice(&be(q_no));
    let mut t_page = vec![0; PAGE_SIZE];
    t_page[4..8].copy_from_slice(&be(1));
    t_page[8..12].copy_from_slice(&be(leaf));
    patched(base, |b| {
        b.extend([p_page, t_page, page(leaf).to_vec()].concat());
        b[28..32].copy_from_slice(&be(q_no));
        b[32..36].copy_from_slice(&be(t_no));
        b[36..40].copy_from_slice(&be(1));
        let entries = [
            (q_no, PTRMAP_BTREE, p_no),
            (t_no, PTRMAP_FREEPAGE, 0),
            (p_no, PTRMAP_FREEPAGE, 0),
        ];
        for (no, kind, parent) in entries {
            let at = PAGE_SIZE + 5 * (no - 3);
            b[at] = kind;
            b[at + 1..at + 5].copy_from_slice(&be(parent));
        }
    })
}

/// 꾸민 빈 페이지 목록은 파일에 쓰기 전에 거부한다: 그대로면 머리글 52 에서, 52 를 0 으로 두면 쓰기 전 integrity_check 에서다.
/// 고치기 전에는 통계 DELETE 의 커밋이 꾸민 잎을 스키마로 옮겨 다시 연 연결이 tdm_probe() 를 평가했고, 52=0 이면 파일에 쓴 뒤 거부했다
#[test]
fn rejects_a_crafted_free_list_before_writing() {
    let crafted = relocating_free_list();
    let bytes = fs::read(&crafted.path).unwrap();
    assert_structure(&crafted);
    assert_eq!(fs::read(&crafted.path).unwrap(), bytes);
    let vacuum_off = patched(crafted, |b| b[52..56].copy_from_slice(&0_u32.to_be_bytes()));
    let bytes = fs::read(&vacuum_off.path).unwrap();
    assert_rejected(&vacuum_off, CORRUPT);
    assert_eq!(fs::read(&vacuum_off.path).unwrap(), bytes);
}

/// SQLite 는 type 을 늘 소문자로 쓰고, 스키마를 읽을 때는 대소문자 없이 맞춰 본다. 'TABLE' 로 적힌 통계 표는 게이트가 거부한다
#[test]
fn rejects_a_stat_table_typed_in_capitals() {
    assert_structure(&edited(|f| {
        f.execute_batch(&format!(
            "{SKEWED_STATS}
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET type = 'TABLE' WHERE name = 'sqlite_stat1';
             PRAGMA writable_schema = OFF;"
        ))
        .unwrap()
    }));
}
