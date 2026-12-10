//! ALTER 스크립트를 기준 버전 모델에 적용해 새 버전을 만든다 (services/alter.ts, 정찰 §5): core apply_script → print_sql_dump(원문) → ingest
//! (같은 트랜잭션에서 파생 정보·rename 매핑을 쓰고, 완전성 판정은 기준 버전에서 물려받는다).
//! 부르는 쪽이 DB 연결을 잡은 채 부른다: 지문 대조 → 409 판정 → 저장 사이에 다른 요청이 끼지 않는다 (판정 S9). 캐시는 비우지 않는다 (키가 달라진다)
use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use tdm_core::apply::apply_script;
use tdm_core::apply::print_dump::print_sql_dump;
use tdm_core::apply::types::{
    ApplyDefaults, ApplyError, ApplyOptions, ApplyResult, PartialApplyDefaults, is_apply_failure,
};
use tdm_core::dialect::Dialect;
use tdm_core::diff::{Op, RenameMapping, SchemaDiff, diff_schemas};
use tdm_core::error::CoreError;
use tdm_core::model::{EvidenceLevel, SchemaEvidence, SchemaModel, literal};
use tdm_core::parse_dump::{ParsedDump, parse_sql_dump};

use crate::app::ApiError;
use crate::errors::AppError;
use crate::repos::derivations::{Derivation, save_derivation};
use crate::repos::evidence::load_evidence;
use crate::repos::renames::write_renames;
use crate::repos::versions::{
    VersionDetail, VersionFingerprint, VersionMeta, VersionRef, get_version_fingerprint,
    get_version_meta, latest_sql_version, load_version,
};
use crate::services::alter_defaults::suggest_sql_mode;
use crate::services::alter_round_trip::{RoundTripInput, round_trip_mismatches};
use crate::services::ingest::{IngestInput, IngestResult, IngestStatus, has_extension, ingest};

/// 결과 모델을 덤프로 출력한다 (core print_sql_dump). 시험은 어긋난 출력을 내는 함수를 넘긴다 (TS 의 vi.mock 자리)
pub type Printer = dyn Fn(&SchemaModel) -> Result<String, CoreError>;
/// 안전망이 막을 때 서버 로그에 남긴다 (`log.warn(details, message)`)
pub type Warn<'a> = &'a dyn Fn(Value, &str);

const NO_EVIDENCE_REASON: &str = "기준 버전의 완전성 판정이 없습니다";
const MAX_LISTED_OBJECTS: usize = 5;
const DEFAULT_FILENAME: &str = "alter.sql";
const MISSING_EXPECTED_BASE: &str = "저장하려면 미리보기가 돌려준 기준 버전 지문(expectedBase)이 필요합니다 — 먼저 미리보기를 실행하세요";
const STALE_BASE: &str = "기준 버전이 바뀌었습니다 — 미리보기 뒤에 다른 곳에서 지우고 다시 올렸을 수 있습니다. 미리보기를 다시 실행하세요";
const MD_BASE: &str =
    "MD 로 올린 버전에는 ALTER 를 적용할 수 없습니다 — SQL 덤프 버전을 기준으로 고르세요";
const MYSQL_ONLY: &str = "ALTER 적용은 MySQL 버전에서만 할 수 있습니다";
const BAD_FILENAME: &str = "ALTER 스크립트 파일 이름은 .sql 로 끝나야 합니다";
const NO_CHANGES: &str = "변경 없음 — 스크립트를 적용해도 기준 버전과 같습니다";
const ROUND_TRIP_LOG: &str = "ALTER 안전망: 출력한 덤프를 다시 읽은 결과가 적용 결과와 다릅니다";
/// `Number.MAX_SAFE_INTEGER`
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `AlterInput`
#[derive(Default)]
pub struct AlterInput<'a> {
    pub base_id: i64,
    pub script: &'a str,
    pub filename: Option<&'a str>,
    pub note: Option<&'a str>,
    pub defaults: Option<PartialApplyDefaults>,
    pub dry_run: bool,
    /// 미리보기가 돌려준 base. 저장(dry_run 아님)에는 꼭 있어야 하고, 있으면 미리보기에서도 대조한다
    pub expected_base: Option<PreviewBase>,
    /// 기준 버전이 스키마의 최신 SQL 버전이 아니어도 저장한다 — 사용자가 옛 버전을 기준으로 직접 고른 저장만 보낸다 (리뷰 6회차). 지문 대조는 그대로 한다
    pub allow_historical_base: bool,
    pub user_id: i64,
    /// 안전망이 막을 때 메시지와 서버 로그에 남긴다
    pub request_id: Option<&'a str>,
    pub warn: Option<Warn<'a>>,
}

/// `PreviewBase`: 미리보기가 돌려주고 저장이 expectedBase 로 되돌려 보내는 기준 버전 — 지문과, 미리보기 때 그 스키마의 최신 SQL 버전 번호.
/// 최신 버전 번호는 화면이 미리보기 때 이미 더 새 버전이 있었는지 알리는 데 쓴다. 저장은 이 값으로 짐작하지 않고 저장할 때의 최신 SQL 버전을 본다 (리뷰 6회차)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewBase {
    pub fingerprint: VersionFingerprint,
    pub latest_version_no: i64,
}

impl PreviewBase {
    /// `{...fingerprint, latestVersionNo}`
    pub fn to_json(&self) -> Value {
        let f = &self.fingerprint;
        json!({
            "schemaId": f.schema_id,
            "versionNo": f.version_no,
            "modelHash": f.model_hash,
            "uploadedAt": f.uploaded_at,
            "databaseName": f.database_name,
            "schemaName": f.schema_name,
            "latestVersionNo": self.latest_version_no,
        })
    }

    /// 검증을 통과한 expectedBase (라우트의 zod 출력). 모양이 다르면 None
    pub fn from_json(value: &Value) -> Option<Self> {
        let int = |key: &str| value.get(key)?.as_i64();
        let text = |key: &str| Some(value.get(key)?.as_str()?.to_owned());
        let fingerprint = VersionFingerprint {
            schema_id: int("schemaId")?,
            version_no: int("versionNo")?,
            model_hash: text("modelHash")?,
            uploaded_at: text("uploadedAt")?,
            database_name: text("databaseName")?,
            schema_name: text("schemaName")?,
        };
        let latest_version_no = int("latestVersionNo")?;
        Some(Self {
            fingerprint,
            latest_version_no,
        })
    }
}

/// `AlterChange`: kind 는 table·view·function·procedure, op 는 add·drop·modify·rename
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlterChange {
    pub kind: String,
    pub name: String,
    pub op: String,
}

/// `AlterResult`
#[derive(Debug, Clone, PartialEq)]
pub enum AlterResult {
    Preview {
        applied: i64,
        changes: Vec<AlterChange>,
        renames: Vec<RenameMapping>,
        base: PreviewBase,
    },
    Saved {
        status: IngestStatus,
        version_id: i64,
        version_no: i64,
        applied: i64,
        changes: Vec<AlterChange>,
    },
}

impl AlterResult {
    pub fn to_json(&self) -> Result<Value, ApiError> {
        let changes_json = |changes: &[AlterChange]| -> Vec<Value> {
            let change = |c: &AlterChange| json!({"kind": c.kind, "name": c.name, "op": c.op});
            changes.iter().map(change).collect()
        };
        Ok(match self {
            Self::Preview {
                applied,
                changes,
                renames,
                base,
            } => json!({
                "status": "preview",
                "applied": applied,
                "changes": changes_json(changes),
                "renames": serde_json::to_value(renames)?,
                "base": base.to_json(),
            }),
            Self::Saved {
                status,
                version_id,
                version_no,
                applied,
                changes,
            } => json!({
                "status": status.as_str(),
                "versionId": version_id,
                "versionNo": version_no,
                "applied": applied,
                "changes": changes_json(changes),
            }),
        })
    }
}

/// apply_script 가 받은 결과 (문장 수는 정수로)
struct Applied {
    model: SchemaModel,
    count: i64,
    renames: Vec<RenameMapping>,
    defaults: ApplyDefaults,
}

fn bad_request(message: impl Into<String>) -> ApiError {
    AppError::new(StatusCode::BAD_REQUEST, message).into()
}

/// core 가 f64 로 주는 수(문장 수·번호·줄)를 정수로 바꾼다. 정수가 아니거나 2^53 을 넘으면 core 의 잘못이라 500 이다
fn count_of(n: f64) -> Result<i64, ApiError> {
    if n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER {
        // 위에서 범위 안의 정수임을 확인했다
        Ok(n as i64)
    } else {
        Err(ApiError::Unhandled(
            format!("core 가 정수가 아닌 수를 주었습니다: {n}").into(),
        ))
    }
}

/// `applyAlter`
pub fn apply_alter(conn: &Connection, input: &AlterInput<'_>) -> Result<AlterResult, ApiError> {
    apply_alter_with(conn, input, &print_sql_dump)
}

/// [`apply_alter`] 를 출력 함수 print 로
pub fn apply_alter_with(
    conn: &Connection,
    input: &AlterInput<'_>,
    print: &Printer,
) -> Result<AlterResult, ApiError> {
    // DB 를 보지 않는 입력 검사가 먼저다 (없는 버전이어도 400)
    if !input.dry_run && input.expected_base.is_none() {
        return Err(bad_request(MISSING_EXPECTED_BASE));
    }
    // PG 버전은 지문·모델(PG 모양)을 보기 전에 가린다 (없는 버전은 404)
    check_mysql_base(&get_version_meta(conn, input.base_id)?)?;
    let (current, latest) = check_expected_base(conn, input)?;
    let base = load_version(conn, input.base_id)?;
    check_base(&base)?;
    // 저장 때 쓸 파일 이름. 미리보기도 같은 검사를 거쳐야 미리보기가 통과한 요청이 저장에서 거부되지 않는다
    let filename = input.filename.unwrap_or(DEFAULT_FILENAME);
    if !has_extension(filename, ".sql") {
        return Err(bad_request(BAD_FILENAME));
    }
    let schema_name = base.version.schema_name.as_str();
    let model = base.schema_model()?;
    let applied = apply(input, &model, schema_name)?;
    let (text, reparsed) = reprint(input, print, &model, &applied.model, schema_name)?;
    let changes = changes_of(&diff_schemas(&model, &reparsed.model, &applied.renames));
    if changes.is_empty() {
        return Err(bad_request(NO_CHANGES));
    }
    if input.dry_run {
        return Ok(AlterResult::Preview {
            applied: applied.count,
            changes,
            renames: applied.renames,
            base: current,
        });
    }
    let draft = Draft {
        filename,
        text: &text,
        applied: &applied,
    };
    let saved = save(conn, input, &base.version, latest, &draft)?;
    Ok(AlterResult::Saved {
        status: saved.status,
        version_id: saved.version_id,
        version_no: saved.version_no,
        applied: applied.count,
        changes,
    })
}

/// 적용 결과를 출력해 다시 읽는다. 안전망(왕복 대조)을 통과한 덤프 원문과 그 파싱 결과를 돌려준다
fn reprint(
    input: &AlterInput<'_>,
    print: &Printer,
    model: &SchemaModel,
    applied: &SchemaModel,
    schema_name: &str,
) -> Result<(String, ParsedDump), ApiError> {
    let text = print_dump(print, applied, schema_name)?;
    let reparsed = parse_sql_dump(&text)?;
    let base_again = || -> Result<ParsedDump, ApiError> {
        Ok(parse_sql_dump(&print_dump(print, model, schema_name)?)?)
    };
    let check = RoundTripInput {
        base: model,
        base_again: &base_again,
        applied,
        reparsed: &reparsed,
    };
    assert_round_trip(input, &check)?;
    Ok((text, reparsed))
}

/// 기준 버전은 행 ID 로 가리키는데, 가장 큰 ID 의 버전을 지우면 다른 업로드가 그 ID 를 다시 쓴다. 지문이 없으면 미리보기 뒤에 바뀐 버전에
/// 그대로 적용되므로 저장은 지문을 요구한다 (R4-01 — 지문이 없는 저장은 apply_alter_with 가 맨 앞에서 거부한다). 모델을 읽기 전에 가린다.
/// 지금의 base 와 그 스키마의 최신 SQL 버전을 돌려준다 (없는 버전은 404)
fn check_expected_base(
    conn: &Connection,
    input: &AlterInput<'_>,
) -> Result<(PreviewBase, VersionRef), ApiError> {
    let (current, latest) = current_base(conn, input.base_id)?;
    // 미리보기 뒤에 기준 버전이 바뀌었다 (R4-01·R5-01)
    let expected = input.expected_base.as_ref();
    if expected.is_some_and(|e| e.fingerprint != current.fingerprint) {
        return Err(AppError::new(StatusCode::CONFLICT, STALE_BASE).into());
    }
    Ok((current, latest))
}

/// 기준 버전의 지금 base(지문과 스키마의 최신 SQL 버전 번호 — 미리보기가 돌려준다)와 그 최신 SQL 버전
fn current_base(conn: &Connection, base_id: i64) -> Result<(PreviewBase, VersionRef), ApiError> {
    let fingerprint = get_version_fingerprint(conn, base_id)?;
    // SQL 버전이 없으면 기준 버전이 MD 다 (check_base 가 400 으로 거부한다) — 그 버전 자신을 최신으로 본다
    let latest = latest_sql_version(conn, fingerprint.schema_id)?.unwrap_or(VersionRef {
        id: base_id,
        version_no: fingerprint.version_no,
    });
    let current = PreviewBase {
        fingerprint,
        latest_version_no: latest.version_no,
    };
    Ok((current, latest))
}

/// ALTER 적용(과 그 기본값 제안)은 MySQL 버전에서만 한다 — PostgreSQL 은 ALTER 를 모델에 적용하는 core 가 없다
pub fn check_mysql_base(version: &VersionMeta) -> Result<(), ApiError> {
    if version.dialect == Dialect::Mysql {
        Ok(())
    } else {
        Err(bad_request(MYSQL_ONLY))
    }
}

/// PostgreSQL 버전, MD 출처와 예전 파서로 저장된 모델(stale)은 기준이 될 수 없다
fn check_base(base: &VersionDetail) -> Result<(), ApiError> {
    check_mysql_base(&base.version)?;
    if base.version.source_format != "sql" {
        return Err(bad_request(MD_BASE));
    }
    if base.stale_reason.is_some() {
        return Err(bad_request(format!(
            "기준 버전 v{} 은 예전 파서로 저장된 모델이라 ALTER 를 적용할 수 없습니다 — 같은 원문을 다시 올린 버전을 기준으로 고르세요",
            base.version.version_no
        )));
    }
    Ok(())
}

/// 기본값 병합(문자셋만 주면 그 문자셋의 기본 콜레이션)은 core 가 한다 — 여기서 MYSQL_DEFAULTS 와 먼저 합치면 문자셋만 준 요청이 1253 으로 실패한다.
/// SET SQL_MODE 없이 만든 루틴이 기억할 서버 sql_mode 는 기준 버전 루틴의 SQL_MODE 최빈값으로 짐작한다 (없으면 core 가 MySQL 기본 모드를 쓴다 — 리뷰 5회차 M-1).
/// 적용할 수 없는 문장은 400 이고, core 가 잡지 않은 오류는 500 이다
fn apply(
    input: &AlterInput<'_>,
    model: &SchemaModel,
    schema_name: &str,
) -> Result<Applied, ApiError> {
    let opts = ApplyOptions {
        schema_name: schema_name.to_owned(),
        defaults: input.defaults.clone(),
        sql_mode: suggest_sql_mode(&model.routines)?,
    };
    match apply_script(model, input.script, &opts)? {
        ApplyResult::Ok {
            model,
            applied,
            renames,
            defaults,
            ..
        } => Ok(Applied {
            model,
            count: count_of(applied)?,
            renames,
            defaults,
        }),
        ApplyResult::Err { error, .. } => Err(refused(&error)?.into()),
    }
}

/// 적용할 수 없는 문장: 문장 번호가 있으면 앞에 번호와 줄을 붙이고, core 의 오류를 details 로 싣는다
fn refused(error: &ApplyError) -> Result<AppError, ApiError> {
    let index = count_of(error.index)?;
    let message = if index > 0 {
        let line = count_of(error.line)?;
        format!("{index}번째 문장 (줄 {line}): {}", error.reason)
    } else {
        error.reason.clone()
    };
    let details = json!({"error": serde_json::to_value(error)?});
    Ok(AppError::new(StatusCode::BAD_REQUEST, message).with_details(details))
}

/// 결과 모델을 td-export 형식 덤프로 출력한다. core 가 출력할 수 없다고 알린 경우(ApplyFailure — 스키마 이름·루틴 본문에 쓸 수 없는 문자열)만
/// 400 으로 바꾸고, 그 밖의 오류는 서버 오류로 그대로 낸다
fn print_dump(print: &Printer, model: &SchemaModel, schema_name: &str) -> Result<String, ApiError> {
    let named = SchemaModel {
        name: schema_name.to_owned(),
        ..model.clone()
    };
    print(&named).map_err(|e| {
        if is_apply_failure(&e) {
            bad_request(e.message)
        } else {
            e.into()
        }
    })
}

/// 출력한 덤프를 다시 읽은 모델이 적용 결과와 같아야 한다 (alter_round_trip.rs). 어긋나면 그대로 저장할 때 기준 버전의 판정을 물려받은 채 객체가 조용히
/// 사라지거나 바뀐 버전이 생기므로 미리보기와 저장 모두 거부한다. 이 도구의 출력·읽기가 어긋난 것이라 스크립트를 고치거나 다시 뽑아 올려도 풀리지 않으므로,
/// 진단할 수 있게 어긋난 객체 이름과 요청 ID 를 서버 로그에 남긴다 (스크립트는 남기지 않는다)
fn assert_round_trip(input: &AlterInput<'_>, check: &RoundTripInput<'_>) -> Result<(), ApiError> {
    let objects = round_trip_mismatches(check)?;
    if objects.is_empty() {
        return Ok(());
    }
    if let Some(warn) = input.warn {
        let mut details = Map::new();
        // undefined 인 requestId 는 로그에 싣지 않는다 (JSON)
        if let Some(id) = input.request_id {
            details.insert("requestId".into(), id.into());
        }
        details.insert("baseVersionId".into(), input.base_id.into());
        details.insert("objects".into(), objects.clone().into());
        warn(Value::Object(details), ROUND_TRIP_LOG);
    }
    let shown = objects.iter().take(MAX_LISTED_OBJECTS).cloned();
    let mut listed = shown.collect::<Vec<_>>().join(", ");
    if objects.len() > MAX_LISTED_OBJECTS {
        listed.push_str(&format!(" 외 {}개", objects.len() - MAX_LISTED_OBJECTS));
    }
    let request = input
        .request_id
        .filter(|id| !id.is_empty())
        .map(|id| format!(" (요청 ID {id})"))
        .unwrap_or_default();
    Err(bad_request(format!(
        "ALTER 결과를 덤프로 출력해 다시 읽으면 적용 결과와 달라 저장할 수 없습니다: {listed} — 스크립트나 기준 버전의 문제가 아니라 이 도구의 출력·읽기가 어긋난 것이므로 관리자에게 알려 주세요{request}"
    )))
}

fn change(kind: String, name: &str, op: Op) -> AlterChange {
    AlterChange {
        kind,
        name: name.to_owned(),
        op: literal(&op),
    }
}

/// `changesOf`: 테이블·뷰·루틴 차례
fn changes_of(diff: &SchemaDiff) -> Vec<AlterChange> {
    let tables = diff
        .tables
        .iter()
        .map(|t| change("table".into(), &t.name, t.op));
    let views = diff
        .views
        .iter()
        .map(|v| change("view".into(), &v.name, v.op));
    let routines = diff
        .routines
        .iter()
        .map(|r| change(literal(&r.kind), &r.name, r.op));
    tables.chain(views).chain(routines).collect()
}

/// 저장할 새 버전: 파일 이름, 원문(출력한 덤프), 적용 결과
struct Draft<'a> {
    filename: &'a str,
    text: &'a str,
    applied: &'a Applied,
}

/// 새 버전을 만드는 저장은 기준 버전이 지금 스키마의 최신 SQL 버전이어야 한다. 더 새 SQL 버전이 있으면(다른 사용자의 ALTER 적용·업로드 — 미리보기 앞이든 뒤든)
/// 이대로 저장한 결과가 그 버전의 변경이 빠진 채 최신 버전이 되므로, 409 와 함께 그 버전을 알린다 (화면은 목록을 다시 받아 최신 버전으로 기준 버전을 옮긴다).
/// 옛 기준 버전을 일부러 고른 것인지는 버전 번호로 짐작하지 않는다 (리뷰 6회차 Codex #1·Claude M-1). 요청이 allowHistoricalBase 로 밝힐 때만 건너뛴다
fn assert_latest_base(base_no: i64, latest: VersionRef) -> Result<(), ApiError> {
    if latest.version_no <= base_no {
        return Ok(());
    }
    let message = format!(
        "기준 버전(v{base_no})보다 더 새 버전(v{})이 있습니다 — 다른 사용자가 저장했을 수 있습니다. 이대로 저장하면 최신 버전에서 그 변경이 빠지므로, 최신 버전에서 미리보기를 다시 실행하세요",
        latest.version_no
    );
    let details = json!({"latestVersion": {"id": latest.id, "versionNo": latest.version_no}});
    Err(AppError::new(StatusCode::CONFLICT, message)
        .with_details(details)
        .into())
}

/// ingest 로 저장한다: 판정은 기준 버전에서 물려받는다. 중복 판정이 먼저다 — 결과가 최신 버전과 같으면(같은 저장을 다시 보냄) 빠지는 변경이 없으므로
/// duplicate 로 그 버전을 돌려주고, 새 버전을 만들 때만 기준 버전이 최신 SQL 버전인지 본다 (리뷰 5회차 M-2·6회차)
fn save(
    conn: &Connection,
    input: &AlterInput<'_>,
    base: &VersionMeta,
    latest: VersionRef,
    draft: &Draft<'_>,
) -> Result<IngestResult, ApiError> {
    let evidence = load_evidence(conn, input.base_id)?.unwrap_or_else(|| SchemaEvidence {
        level: EvidenceLevel::Unknown,
        reason: Some(NO_EVIDENCE_REASON.to_owned()),
        objects: Vec::new(),
    });
    let before_create = || {
        if input.allow_historical_base {
            Ok(())
        } else {
            assert_latest_base(base.version_no, latest)
        }
    };
    let on_created = |version_id: i64| -> Result<(), ApiError> {
        let derivation = Derivation {
            base_version_id: Some(input.base_id),
            base_version_no: base.version_no,
            script: input.script.to_owned(),
            statement_count: draft.applied.count,
            defaults: draft.applied.defaults.clone(),
        };
        save_derivation(conn, version_id, &derivation)?;
        write_renames(
            conn,
            input.base_id,
            version_id,
            &draft.applied.renames,
            input.user_id,
        )
    };
    let ingest_input = IngestInput {
        database_name: &base.database_name,
        schema_name: &base.schema_name,
        filename: draft.filename,
        text: draft.text,
        note: input.note,
        user_id: input.user_id,
        evidence: Some(&evidence),
        before_create: Some(&before_create),
        on_created: Some(&on_created),
    };
    ingest(conn, &ingest_input)
}
