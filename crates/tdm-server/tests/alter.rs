//! alter.test.ts: ALTER 적용 미리보기·저장 (정찰 §5 alter.ts 규칙, §1.1 #17·18). describe 묶음이 커서 `alter/` 아래 파일로 나눴다.
//! TS 는 vi.mock 으로 printSqlDump 를 바꿔 HTTP 로 부른다(출력→재파싱 안전망). Rust 는 출력 함수를 인자로 받는 `apply_alter` 를 직접 부른다 (auth_race 와 같은 방식).
//! 끝의 경우는 TS 대응이 없다: 같은 기준 버전의 동시 저장 (Review Focus 5), 거부되는 세션 (ARCC 음성 시험, 판정 S11)
mod common;
#[path = "alter/fingerprint.rs"]
mod fingerprint;
#[path = "alter/historical.rs"]
mod historical;
#[path = "alter/objects.rs"]
mod objects;
#[path = "alter/safety_net.rs"]
mod safety_net;
#[path = "alter/sql_mode.rs"]
mod sql_mode;

use common::{
    LoggedIn, Res, SAMPLE_MD, denied_sessions, fixture, logged_in_app, matches, sample_text,
};
use serde_json::{Value, json};
use tdm_core::model::EvidenceLevel;
use tdm_server::repos::evidence::{load_evidence, load_stale_reason};
use tdm_server::repos::renames::list_renames;
use tdm_server::services::evidence_backfill::backfill_evidence;
use tdm_server::services::ingest::{IngestInput, IngestResult, ingest};

const TABLE: &str = "CREATE TABLE `member` (\n  `id` int unsigned NOT NULL AUTO_INCREMENT,\n  `name` varchar(50) DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;";

/// `dump(db, table = TABLE)`
fn dump_with(db: &str, table: &str) -> String {
    [
        &format!("/* Database : {db} */"),
        "SET NAMES utf8mb4;",
        "SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;",
        "SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';",
        "",
        table,
        "",
        "SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;",
        "SET SQL_MODE = @OLD_SQL_MODE;",
        "",
    ]
    .join("\n")
}

fn dump(db: &str) -> String {
    dump_with(db, TABLE)
}

/// `TABLE.replace(from, to)` (첫 자리만)
fn table_replacing(from: &str, to: &str) -> String {
    TABLE.replacen(from, to, 1)
}

/// 정수 필드
fn int(value: &Value, key: &str) -> i64 {
    value[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} 가 정수가 아닙니다: {value}"))
}

/// `res.json().error`
fn error_of(res: &Res) -> String {
    res.json()["error"].as_str().unwrap_or_default().to_owned()
}

/// 객체에 키를 더하거나 바꾼다 (`{ ...value, key: v }`). None 은 키를 뺀다 (`key: undefined`)
fn patched(value: &Value, key: &str, field: Option<Value>) -> Value {
    let mut out = value.clone();
    if let Some(object) = out.as_object_mut() {
        match field {
            Some(field) => object.insert(key.to_owned(), field),
            None => object.remove(key),
        };
    }
    out
}

/// `{ ...a, ...b }`
fn merged(a: Value, b: Value) -> Value {
    let mut out = a;
    if let (Some(out), Value::Object(b)) = (out.as_object_mut(), b) {
        out.extend(b);
    }
    out
}

/// `setup()`: 로그인한 앱과 기준 버전 (Database db-01, Schema shop 의 v1)
struct Ctx {
    s: LoggedIn,
    base_id: i64,
    schema_id: i64,
}

async fn setup() -> Ctx {
    let s = logged_in_app().await;
    let mut ctx = Ctx {
        s,
        base_id: 0,
        schema_id: 0,
    };
    ctx.base_id = ctx.ingest("shop", "shop.sql", &dump("shop")).version_id;
    ctx.schema_id = ctx.scalar(&format!(
        "SELECT schema_id FROM schema_versions WHERE id = {}",
        ctx.base_id
    ));
    ctx
}

impl Ctx {
    fn admin(&self) -> &str {
        &self.s.admin
    }

    /// `ingest(ctx.db, {databaseName: 'db-01', schemaName, filename, text, userId: 1})`
    fn ingest(&self, schema_name: &str, filename: &str, text: &str) -> IngestResult {
        let input = IngestInput {
            database_name: "db-01",
            schema_name,
            filename,
            text,
            user_id: 1,
            ..IngestInput::default()
        };
        ingest(&self.s.t.ctx.db.lock(), &input).expect("ingest")
    }

    fn scalar(&self, sql: &str) -> i64 {
        self.s.t.count(sql)
    }

    /// `run(ctx.db, sql, ...params)`
    fn run(&self, sql: &str, params: impl rusqlite::Params) {
        self.s.t.ctx.db.lock().execute(sql, params).unwrap();
    }

    fn version_count(&self) -> i64 {
        self.scalar("SELECT count(*) FROM schema_versions")
    }

    fn derivation_count(&self) -> i64 {
        self.scalar("SELECT count(*) FROM schema_version_derivations")
    }

    /// `ctx.alter(id, payload, headers = ctx.admin)`
    async fn alter(&self, id: i64, payload: Value) -> Res {
        self.alter_as(id, payload, self.admin()).await
    }

    async fn alter_as(&self, id: i64, payload: Value, cookie: &str) -> Res {
        self.s
            .t
            .inject("POST", &format!("/api/versions/{id}/alter"))
            .logged_in(cookie)
            .json(payload)
            .send()
            .await
    }

    /// `ctx.save(id, payload)`: 지문이 주제가 아닌 시험은 지금 미리보기했다면 받았을 expectedBase 를 붙여 보낸다 (payload 가 이긴다)
    async fn save(&self, id: i64, payload: Value) -> Res {
        self.save_as(id, payload, self.admin()).await
    }

    async fn save_as(&self, id: i64, payload: Value, cookie: &str) -> Res {
        let body = merged(json!({"expectedBase": self.fingerprint(id)}), payload);
        self.alter_as(id, body, cookie).await
    }

    /// `fingerprintOf`: 서버의 계산을 거치지 않고 저장된 값에서 직접 읽는다 (서버가 돌려주는 지문과 대조하는 시험이 순환하지 않게)
    fn fingerprint_of(&self, id: i64) -> Value {
        let sql = "SELECT v.schema_id, v.version_no, v.model_hash, v.uploaded_at, d.name AS database_name, s.name AS schema_name
                     FROM schema_versions v JOIN schemas s ON s.id = v.schema_id JOIN databases d ON d.id = s.database_id WHERE v.id = ?";
        let conn = self.s.t.ctx.db.lock();
        conn.query_row(sql, [id], |row| {
            Ok(json!({
                "schemaId": row.get::<_, i64>(0)?,
                "versionNo": row.get::<_, i64>(1)?,
                "modelHash": row.get::<_, String>(2)?,
                "uploadedAt": row.get::<_, String>(3)?,
                "databaseName": row.get::<_, String>(4)?,
                "schemaName": row.get::<_, String>(5)?,
            }))
        })
        .unwrap()
    }

    /// `previewBaseOf` (`ctx.fingerprint`): 지문과, 그때 그 스키마의 최신 SQL 버전 번호 (SQL 버전이 없으면 — MD 기준 — 그 버전 자신)
    fn fingerprint(&self, id: i64) -> Value {
        let fingerprint = self.fingerprint_of(id);
        let latest: Option<i64> = self
            .s
            .t
            .ctx
            .db
            .lock()
            .query_row(
                "SELECT max(version_no) AS n FROM schema_versions WHERE schema_id = ? AND source_format = 'sql'",
                [int(&fingerprint, "schemaId")],
                |row| row.get(0),
            )
            .unwrap();
        let latest = latest.unwrap_or_else(|| int(&fingerprint, "versionNo"));
        patched(&fingerprint, "latestVersionNo", Some(latest.into()))
    }

    /// viewer 의 GET
    async fn get(&self, url: &str) -> Res {
        self.s
            .t
            .inject("GET", url)
            .logged_in(&self.s.viewer)
            .send()
            .await
    }

    async fn get_json(&self, url: &str) -> Value {
        let res = self.get(url).await;
        assert_eq!(res.status, 200, "{url}: {}", res.text());
        res.json()
    }

    async fn delete_version(&self, id: i64) -> Res {
        self.s
            .t
            .inject("DELETE", &format!("/api/versions/{id}"))
            .logged_in(self.admin())
            .send()
            .await
    }

    /// `columnsOf`: 첫 테이블의 컬럼 이름
    async fn columns_of(&self, version_id: i64) -> Vec<String> {
        let detail = self.get_json(&format!("/api/versions/{version_id}")).await;
        names(&detail["model"]["tables"][0]["columns"])
    }

    fn evidence(&self, id: i64) -> Option<tdm_core::model::SchemaEvidence> {
        load_evidence(&self.s.t.ctx.db.lock(), id).unwrap()
    }

    fn stale_reason(&self, id: i64) -> Option<String> {
        load_stale_reason(&self.s.t.ctx.db.lock(), id).unwrap()
    }

    /// `backfillEvidence(ctx.db)`: 다시 판정한 버전 수
    fn backfill(&self) -> usize {
        backfill_evidence(&self.s.t.ctx.db.lock(), &mut |_| {}).unwrap()
    }

    /// `listRenames(ctx.db, base, target)` 의 JSON
    fn renames(&self, base: i64, target: i64) -> Value {
        let renames = list_renames(&self.s.t.ctx.db.lock(), base, target).unwrap();
        serde_json::to_value(renames).unwrap()
    }
}

/// 배열 항목의 `name`
fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_owned())
        .collect()
}

// describe('POST /versions/:id/alter')

/// 미리보기는 저장하지 않고 변경 목록과 rename 을, 기준 버전 지문과 함께 돌려준다
#[tokio::test]
async fn preview_returns_changes_and_renames_with_the_base_fingerprint_without_saving() {
    let ctx = setup().await;
    let script = "ALTER TABLE member ADD COLUMN age INT;\nALTER TABLE member RENAME COLUMN name TO full_name;";
    let res = ctx
        .alter(ctx.base_id, json!({"script": script, "dryRun": true}))
        .await;
    assert_eq!(res.status, 200, "{}", res.text());
    assert_eq!(
        res.json(),
        json!({
            "status": "preview",
            "applied": 2,
            "changes": [{"kind": "table", "name": "member", "op": "modify"}],
            "renames": [{"kind": "column", "table": "member", "from": "name", "to": "full_name"}],
            "base": ctx.fingerprint(ctx.base_id),
        })
    );
    assert_eq!(ctx.version_count(), 1);
}

/// 저장하면 새 버전(원문은 td-export 형식)·파생 정보·rename 매핑·기준 판정 상속
#[tokio::test]
async fn save_creates_a_version_derivation_renames_and_inherits_the_base_evidence() {
    let ctx = setup().await;
    let script = "ALTER TABLE member RENAME COLUMN name TO full_name;";
    let res = ctx
        .save(
            ctx.base_id,
            json!({"script": script, "note": "이름 변경", "filename": "rename.sql"}),
        )
        .await;
    assert!(
        matches(
            &res.json(),
            &json!({"status": "ok", "versionNo": 2, "applied": 1})
        ),
        "{}",
        res.text()
    );
    let id = int(&res.json(), "versionId");
    let derivation = ctx
        .get_json(&format!("/api/versions/{id}/derivation"))
        .await;
    let defaults = json!({"charset": "utf8mb4", "collation": "utf8mb4_0900_ai_ci"});
    assert_eq!(
        derivation,
        json!({"baseVersionId": ctx.base_id, "baseVersionNo": 1, "script": script, "statementCount": 1, "defaults": defaults})
    );
    assert_eq!(
        ctx.renames(ctx.base_id, id),
        json!([{"kind": "column", "table": "member", "from": "name", "to": "full_name"}])
    );
    let list = ctx
        .get_json(&format!("/api/schemas/{}/versions", ctx.schema_id))
        .await;
    let derived_from = json!({"baseVersionNo": 1, "statementCount": 1, "defaults": defaults});
    assert!(matches(
        &list[0],
        &json!({"versionNo": 2, "sourceFilename": "rename.sql", "note": "이름 변경", "derivedFrom": derived_from})
    ));
    assert!(list[1].get("derivedFrom").is_none());
    let source = ctx.get(&format!("/api/versions/{id}/source")).await;
    assert!(
        source
            .text()
            .starts_with("/* Database : shop */\nSET NAMES utf8mb4;")
    );
    assert_eq!(ctx.evidence(id), ctx.evidence(ctx.base_id));
    let base_derivation = ctx
        .get(&format!("/api/versions/{}/derivation", ctx.base_id))
        .await;
    assert_eq!(base_derivation.status, 404);
}

/// 권한·잘못된 스크립트·변경 없음·없는 버전
#[tokio::test]
async fn roles_bad_scripts_no_changes_and_missing_versions() {
    let ctx = setup().await;
    let add_x = json!({"script": "ALTER TABLE member ADD x INT;"});
    let viewer = ctx
        .alter_as(ctx.base_id, add_x.clone(), &ctx.s.viewer)
        .await;
    assert_eq!(viewer.status, 403);
    let anonymous = ctx
        .s
        .t
        .inject("POST", &format!("/api/versions/{}/alter", ctx.base_id))
        .csrf()
        .json(json!({"script": "x"}))
        .send()
        .await;
    assert_eq!(anonymous.status, 401);
    let dba = ctx.save_as(ctx.base_id, add_x, &ctx.s.dba).await;
    assert_eq!(dba.status, 200, "{}", dba.text());
    let bad = ctx
        .alter(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ADD COLUMN id INT;", "dryRun": true}),
        )
        .await;
    assert_eq!(bad.status, 400);
    assert!(
        error_of(&bad).contains("1번째 문장 (줄 1)"),
        "{}",
        bad.text()
    );
    assert!(matches(
        &bad.json()["details"]["error"],
        &json!({"index": 1, "line": 1})
    ));
    let unchanged = ctx
        .alter(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ENGINE=InnoDB;", "dryRun": true}),
        )
        .await;
    assert!(error_of(&unchanged).contains("변경 없음"));
    let preview_missing = ctx
        .alter(
            9999,
            json!({"script": "ALTER TABLE member ADD x INT;", "dryRun": true}),
        )
        .await;
    assert_eq!(preview_missing.status, 404);
    let save_missing = ctx
        .alter(
            9999,
            json!({"script": "ALTER TABLE member ADD x INT;", "expectedBase": ctx.fingerprint(ctx.base_id)}),
        )
        .await;
    assert_eq!(save_missing.status, 404);
    // DB 를 보지 않는 입력 검사가 먼저다: 지문 없는 저장은 없는 버전이어도 400 이다
    let save_missing_base = ctx
        .alter(9999, json!({"script": "ALTER TABLE member ADD x INT;"}))
        .await;
    assert_eq!(
        (save_missing_base.status, save_missing_base.json()),
        (
            400,
            json!({"error": "저장하려면 미리보기가 돌려준 기준 버전 지문(expectedBase)이 필요합니다 — 먼저 미리보기를 실행하세요"})
        )
    );
    let defaults_missing = ctx.get("/api/versions/9999/alter-defaults").await;
    assert_eq!(
        (defaults_missing.status, defaults_missing.json()),
        (404, json!({"error": "버전을 찾을 수 없습니다"}))
    );
    assert_eq!(
        ctx.alter(ctx.base_id, json!({"script": ""})).await.status,
        400
    );
}

/// 리뷰 13회차 F3: 마지막 문장 뒤의 거부는 문장 번호가 없어(index 0) 서버가 줄을 붙이지 않는다 — core 의 안내 글이 그 줄을 밝혀 웹에도 그대로 보인다
#[tokio::test]
async fn refusal_after_the_last_statement_names_its_line() {
    let ctx = setup().await;
    let script = "ALTER TABLE member ADD a INT;\n\n/*!99999 -- x */ ALTER TABLE member ADD c INT;";
    let res = ctx
        .alter(ctx.base_id, json!({"script": script, "dryRun": true}))
        .await;
    assert_eq!(res.status, 400);
    assert!(
        error_of(&res)
            .starts_with("마지막 문장 뒤(줄 3)의 건너뛰는 실행 주석 /*!99999 안의 줄 주석"),
        "{}",
        res.text()
    );
    assert!(matches(
        &res.json()["details"]["error"],
        &json!({"index": 0, "line": 3})
    ));
}

/// 리뷰 14회차 F2: 문장 앞 덩어리의 거부는 뒤 문장의 번호와 줄로 안내된다 — core 의 안내 글이 표지가 있는 줄을 밝힌다 (mysql 클라이언트는 'ERROR 1064 … at line 2')
#[tokio::test]
async fn refusal_of_a_chunk_before_a_statement_names_the_marker_line() {
    let ctx = setup().await;
    let script = "ALTER TABLE member ADD a INT;\n/*!40101 ;\n\n\nALTER TABLE member ADD b INT;";
    let res = ctx
        .alter(ctx.base_id, json!({"script": script, "dryRun": true}))
        .await;
    assert_eq!(res.status, 400);
    assert_eq!(
        error_of(&res),
        "2번째 문장 (줄 5): 앞 문장 뒤(줄 2)의 실행 주석 /*!40101 가 구분자까지 닫히지 않았습니다 (MySQL 1064)"
    );
    assert!(matches(
        &res.json()["details"]["error"],
        &json!({"index": 2, "line": 5})
    ));
}

/// MD 기준·stale 기준은 거부하고, 같은 결과를 다시 저장하면 duplicate
#[tokio::test]
async fn md_and_stale_bases_are_rejected_and_the_same_result_again_is_duplicate() {
    let ctx = setup().await;
    let md = ctx.ingest("app", SAMPLE_MD, &sample_text(SAMPLE_MD));
    let on_md = ctx
        .save(md.version_id, json!({"script": "ALTER TABLE x ADD y INT;"}))
        .await;
    assert!(error_of(&on_md).contains("MD"), "{}", on_md.text());
    let add_age = json!({"script": "ALTER TABLE member ADD age INT;"});
    let first = ctx.save(ctx.base_id, add_age.clone()).await;
    let again = ctx.save(ctx.base_id, add_age).await;
    assert!(matches(
        &again.json(),
        &json!({"status": "duplicate", "versionId": int(&first.json(), "versionId")})
    ));
    ctx.run(
        "UPDATE schema_version_evidence SET stale_reason = '예전 파서로 저장된 모델' WHERE version_id = ?",
        [ctx.base_id],
    );
    let stale = ctx
        .save(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ADD y INT;"}),
        )
        .await;
    assert!(error_of(&stale).contains("예전 파서"), "{}", stale.text());
}

/// 기준 버전의 원문을 바꿔(varchar(60)) 모델이 원문과 어긋나게 하고 다시 판정하게 한다
fn make_base_stale(ctx: &Ctx) {
    let text = dump_with("shop", &table_replacing("varchar(50)", "varchar(60)"));
    ctx.run(
        "UPDATE schema_version_sources SET source_text = ? WHERE version_id = ?",
        (text, ctx.base_id),
    );
    ctx.run("UPDATE schema_version_evidence SET judge_rev = 0", []);
}

/// 기동 재판정: 파생 버전은 기준 판정(unknown 포함)을 물려받고, 기준이 stale 이면 파생 버전도 stale
#[tokio::test]
async fn backfill_keeps_inherited_evidence_and_propagates_a_stale_base() {
    let ctx = setup().await;
    let legacy = ctx.ingest(
        "legacy",
        "legacy.sql",
        &format!("/* Database : legacy */\n{TABLE}\n"),
    );
    let add_age = json!({"script": "ALTER TABLE member ADD age INT;"});
    let from_legacy = int(
        &ctx.save(legacy.version_id, add_age.clone()).await.json(),
        "versionId",
    );
    assert_eq!(
        ctx.evidence(from_legacy).map(|e| e.level),
        Some(EvidenceLevel::Unknown)
    );
    let derived = int(&ctx.save(ctx.base_id, add_age).await.json(), "versionId");
    make_base_stale(&ctx);
    assert_eq!(ctx.backfill(), 4);
    assert!(ctx.stale_reason(ctx.base_id).is_some());
    assert!(
        ctx.stale_reason(derived)
            .is_some_and(|r| r.contains("기준 버전 v1"))
    );
    assert_eq!(
        ctx.evidence(derived).map(|e| e.level),
        Some(EvidenceLevel::Complete)
    );
    assert_eq!(
        ctx.evidence(from_legacy).map(|e| e.level),
        Some(EvidenceLevel::Unknown)
    );
    assert_eq!(ctx.stale_reason(from_legacy), None);
}

// describe('POST /versions/:id/alter — 입력 검증·경계')

/// 파일 이름은 미리보기에서도 .sql 이어야 하고, 문자셋만 주면 core 가 기본 콜레이션을 채운다
#[tokio::test]
async fn filename_must_end_in_sql_and_charset_alone_gets_its_default_collation() {
    let ctx = setup().await;
    let script = "ALTER TABLE member ADD x INT;";
    let preview = ctx
        .alter(
            ctx.base_id,
            json!({"script": script, "filename": "a.txt", "dryRun": true}),
        )
        .await;
    assert_eq!(preview.status, 400);
    assert!(error_of(&preview).contains(".sql"));
    let injected = ctx
        .save(
            ctx.base_id,
            json!({"script": script, "defaults": {"charset": "utf8; DROP"}}),
        )
        .await;
    assert_eq!(injected.status, 400);
    let saved = ctx
        .save(
            ctx.base_id,
            json!({"script": script, "defaults": {"charset": "latin1"}}),
        )
        .await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let derivation = ctx
        .get_json(&format!(
            "/api/versions/{}/derivation",
            int(&saved.json(), "versionId")
        ))
        .await;
    assert_eq!(
        derivation["defaults"],
        json!({"charset": "latin1", "collation": "latin1_swedish_ci"})
    );
}

/// 덤프로 출력할 수 없는 스키마 이름은 400 으로 알린다
#[tokio::test]
async fn schema_names_that_cannot_be_printed_are_400() {
    let ctx = setup().await;
    let odd = ctx.ingest("a*/b", "odd.sql", &dump("odd"));
    let res = ctx
        .save(
            odd.version_id,
            json!({"script": "ALTER TABLE member ADD x INT;"}),
        )
        .await;
    assert_eq!(res.status, 400);
    assert!(error_of(&res).contains("스키마 이름"), "{}", res.text());
}

/// 기준 버전을 지워도 파생 버전은 기준 vN 을 남기고, 재판정은 저장된 판정을 그대로 둔다
#[tokio::test]
async fn derived_versions_keep_the_base_number_after_the_base_is_deleted() {
    let ctx = setup().await;
    let saved = ctx
        .save(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ADD age INT;"}),
        )
        .await;
    let derived = int(&saved.json(), "versionId");
    let detail = ctx.get_json(&format!("/api/versions/{derived}")).await;
    let numbers = json!({"baseVersionNo": 1, "statementCount": 1});
    assert!(matches(&detail["version"]["derivedFrom"], &numbers));
    assert_eq!(ctx.get("/api/versions/9999/derivation").await.status, 404);
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    let derivation = ctx
        .get_json(&format!("/api/versions/{derived}/derivation"))
        .await;
    assert!(matches(
        &derivation,
        &json!({"baseVersionId": null, "baseVersionNo": 1, "statementCount": 1})
    ));
    let list = ctx
        .get_json(&format!("/api/schemas/{}/versions", ctx.schema_id))
        .await;
    assert!(matches(&list[0]["derivedFrom"], &numbers));
    ctx.run("UPDATE schema_version_evidence SET judge_rev = 0", []);
    assert_eq!(ctx.backfill(), 1);
    assert_eq!(
        ctx.evidence(derived).map(|e| e.level),
        Some(EvidenceLevel::Complete)
    );
    assert_eq!(ctx.stale_reason(derived), None);
}

// describe('기동 재판정 — 기준 버전의 stale')

/// 기준 버전을 지워도 파생 버전의 stale 표시는 재판정이 몇 번 돌아도 이어진다
#[tokio::test]
async fn derived_stale_mark_survives_base_deletion_across_backfills() {
    let ctx = setup().await;
    let saved = ctx
        .save(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ADD age INT;"}),
        )
        .await;
    let derived = int(&saved.json(), "versionId");
    make_base_stale(&ctx);
    assert_eq!(ctx.backfill(), 2);
    let carries_base = |ctx: &Ctx| {
        ctx.stale_reason(derived)
            .is_some_and(|r| r.contains("기준 버전 v1"))
    };
    assert!(carries_base(&ctx));
    assert_eq!(ctx.delete_version(ctx.base_id).await.status, 200);
    for pass in [1, 2] {
        ctx.run("UPDATE schema_version_evidence SET judge_rev = 0", []);
        assert_eq!(ctx.backfill(), 1, "재판정 {pass}회");
        assert!(carries_base(&ctx), "재판정 {pass}회");
    }
    let detail = ctx.get_json(&format!("/api/versions/{derived}")).await;
    assert!(
        detail["staleReason"]
            .as_str()
            .is_some_and(|r| r.contains("기준 버전 v1"))
    );
}

/// 기준 버전이 살아 있고 stale 이 풀리면(원문과 모델이 다시 일치) 파생 버전의 stale 도 풀린다
#[tokio::test]
async fn derived_stale_mark_clears_when_the_live_base_recovers() {
    let ctx = setup().await;
    let saved = ctx
        .save(
            ctx.base_id,
            json!({"script": "ALTER TABLE member ADD age INT;"}),
        )
        .await;
    let derived = int(&saved.json(), "versionId");
    make_base_stale(&ctx);
    ctx.backfill();
    assert!(
        ctx.stale_reason(derived)
            .is_some_and(|r| r.contains("기준 버전 v1"))
    );
    ctx.run(
        "UPDATE schema_version_sources SET source_text = ? WHERE version_id = ?",
        (dump("shop"), ctx.base_id),
    );
    ctx.run("UPDATE schema_version_evidence SET judge_rev = 0", []);
    assert_eq!(ctx.backfill(), 2);
    assert_eq!(ctx.stale_reason(ctx.base_id), None);
    assert_eq!(ctx.stale_reason(derived), None);
}

// TS 대응 없음

/// 같은 기준 버전·같은 지문으로 다른 ALTER 저장 두 개를 동시에 보내면 하나는 저장되고, 다른 하나는 더 새 버전이 생겨 409 다
/// (Review Focus 5, 판정 S9: 지문 대조 → 409 판정 → 저장 동안 연결을 놓지 않는다). 두 요청은 따로 spawn 해 다른 작업 스레드에서 함께 돈다
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_saves_on_the_same_base_save_one_and_reject_the_other() {
    let ctx = setup().await;
    let base = ctx.fingerprint(ctx.base_id);
    let spawn_save = |column: &str, cookie: &str| {
        let body = json!({"script": format!("ALTER TABLE member ADD {column} INT;"), "expectedBase": base});
        let request = ctx
            .s
            .t
            .inject("POST", &format!("/api/versions/{}/alter", ctx.base_id))
            .logged_in(cookie)
            .json(body);
        tokio::spawn(request.send())
    };
    let (a, b) = (spawn_save("a", ctx.admin()), spawn_save("b", &ctx.s.dba));
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409], "{} / {}", a.text(), b.text());
    let rejected = if a.status == 409 { &a } else { &b };
    assert!(error_of(rejected).contains("기준 버전(v1)보다 더 새 버전(v2)이 있습니다"));
    assert_eq!(ctx.version_count(), 2);
    assert_eq!(ctx.derivation_count(), 1);
}

/// 세션 없음·viewer·만료된 세션·비활성 사용자는 올바른 본문이어도 ALTER 미리보기·저장을 할 수 없고(버전·파생 정보가 생기지 않는다), dba 는 저장한다.
/// 기본값 제안 읽기는 viewer 가 할 수 있고 세션 없음·만료·비활성은 401 이다 (ARCC 음성 시험, 판정 S11)
#[tokio::test]
async fn denied_sessions_cannot_apply_alter_scripts() {
    let ctx = setup().await;
    let script = "ALTER TABLE member ADD x INT;";
    let preview = json!({"script": script, "dryRun": true});
    let save = json!({"script": script, "expectedBase": ctx.fingerprint(ctx.base_id)});
    let defaults_url = format!("/api/versions/{}/alter-defaults", ctx.base_id);
    for (label, cookie, status) in denied_sessions(&ctx.s) {
        for body in [&preview, &save] {
            let res = ctx.alter_as(ctx.base_id, body.clone(), &cookie).await;
            assert_eq!(res.status, status, "{label} {body}");
        }
        let read = ctx
            .s
            .t
            .inject("GET", &defaults_url)
            .logged_in(&cookie)
            .send()
            .await;
        let read_status = if label == "viewer" { 200 } else { 401 };
        assert_eq!(read.status, read_status, "{label} GET");
    }
    assert_eq!(ctx.version_count(), 1);
    assert_eq!(ctx.derivation_count(), 0);
    let saved = ctx.alter_as(ctx.base_id, save, &ctx.s.dba).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert_eq!(ctx.version_count(), 2);
    assert_eq!(ctx.derivation_count(), 1);
}
