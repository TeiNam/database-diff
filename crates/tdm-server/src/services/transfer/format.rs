//! Database 내보내기 파일(.tdm) 형식 (services/transfer/format.ts): 앱 DB 와 같은 스키마의 SQLite 파일 + 파일 전용 표 transfer_meta·transfer_refs
use std::collections::HashSet;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use serde_json::{Value, json};

use crate::validate::{
    Schema, array, discriminated_union, enumeration, literal, number, object, string,
};

/// PRAGMA application_id ('TDM1'). 이 값이 아닌 SQLite 파일은 받지 않는다
pub const TRANSFER_APP_ID: i64 = 0x5444_4d31;
/// transfer_meta.format. 파일 전용 표의 구성이 바뀌면 올린다 (앱 스키마 버전은 user_version 이 따로 나타낸다)
pub const TRANSFER_FORMAT: i64 = 1;

// 앱 DB 테이블 분류. 마이그레이션이 테이블을 추가하면 표류 방지 테스트가 실패해 여기와 내보내기·가져오기 코드를 함께 고치게 한다
/// 행을 그대로 옮기는 표
pub const COPIED_TABLES: &[&str] = &[
    "databases",
    "schemas",
    "schema_versions",
    "schema_version_sources",
    "schema_version_evidence",
    "schema_version_derivations",
    "objects",
    "object_revisions",
    "version_objects",
];
/// 파일에서는 비우고 논리 키 ref(transfer_refs)로 옮기는 매핑 표
pub const REF_TABLES: &[&str] = &[
    "rename_mappings",
    "rename_mapping_sets",
    "migration_mappings",
    "migration_mapping_sources",
    "migration_pairs",
];
/// 옮기지 않는 표 (users 는 업로더 이름만 남기고 해시·권한을 지운다)
pub const EXCLUDED_TABLES: &[&str] = &["users", "sessions"];

/// 인스턴스마다 다른 id 대신 쓰는 논리 키
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaKey {
    pub db_uid: String,
    pub db_name: String,
    pub schema_name: String,
}

/// `VersionKey extends SchemaKey`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionKey {
    pub schema: SchemaKey,
    pub version_no: i64,
}

/// rename 매핑 한 줄. kind 는 'table'·'column'·'index' 이고 table 매핑에만 table_name 이 없다
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameRow {
    pub kind: String,
    pub table_name: Option<String>,
    pub old_name: String,
    pub new_name: String,
    pub created_by: String,
}

/// DMS 매핑 리비전 하나 (올린 사람은 username)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationRevision {
    pub revision: i64,
    pub filename: String,
    pub rule_count: i64,
    pub note: Option<String>,
    pub uploaded_by: String,
    pub uploaded_at: String,
    pub source: String,
}

/// `{kind: 'rename_set', …}`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameSet {
    pub base: VersionKey,
    pub target: VersionKey,
    pub mappings: Vec<RenameRow>,
}

/// `{kind: 'migration_pair', …}`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationPair {
    pub from: SchemaKey,
    pub to: SchemaKey,
    pub next_revision: i64,
    pub revisions: Vec<MigrationRevision>,
}

/// 매핑 하나를 논리 키로 적은 것 (transfer_refs.payload)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingRef {
    RenameSet(RenameSet),
    MigrationPair(MigrationPair),
}

impl SchemaKey {
    fn to_json(&self) -> Value {
        json!({"dbUid": self.db_uid, "dbName": self.db_name, "schemaName": self.schema_name})
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            db_uid: text(v, "dbUid")?,
            db_name: text(v, "dbName")?,
            schema_name: text(v, "schemaName")?,
        })
    }
}

impl VersionKey {
    fn to_json(&self) -> Value {
        let mut key = self.schema.to_json();
        key["versionNo"] = self.version_no.into();
        key
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            schema: SchemaKey::from_json(v)?,
            version_no: v["versionNo"].as_i64()?,
        })
    }
}

impl RenameRow {
    fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "tableName": self.table_name,
            "oldName": self.old_name,
            "newName": self.new_name,
            "createdBy": self.created_by,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            kind: text(v, "kind")?,
            table_name: v["tableName"].as_str().map(str::to_owned),
            old_name: text(v, "oldName")?,
            new_name: text(v, "newName")?,
            created_by: text(v, "createdBy")?,
        })
    }
}

impl MigrationRevision {
    fn to_json(&self) -> Value {
        json!({
            "revision": self.revision,
            "filename": self.filename,
            "ruleCount": self.rule_count,
            "note": self.note,
            "uploadedBy": self.uploaded_by,
            "uploadedAt": self.uploaded_at,
            "source": self.source,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            revision: v["revision"].as_i64()?,
            filename: text(v, "filename")?,
            rule_count: v["ruleCount"].as_i64()?,
            note: v["note"].as_str().map(str::to_owned),
            uploaded_by: text(v, "uploadedBy")?,
            uploaded_at: text(v, "uploadedAt")?,
            source: text(v, "source")?,
        })
    }
}

impl MappingRef {
    /// `JSON.stringify(ref)` 의 키 순서 그대로 (format.ts 의 타입 순서)
    pub fn to_json(&self) -> Value {
        match self {
            MappingRef::RenameSet(r) => json!({
                "kind": "rename_set",
                "base": r.base.to_json(),
                "target": r.target.to_json(),
                "mappings": r.mappings.iter().map(RenameRow::to_json).collect::<Value>(),
            }),
            MappingRef::MigrationPair(p) => json!({
                "kind": "migration_pair",
                "from": p.from.to_json(),
                "to": p.to.to_json(),
                "nextRevision": p.next_revision,
                "revisions": p.revisions.iter().map(MigrationRevision::to_json).collect::<Value>(),
            }),
        }
    }

    /// [`mapping_ref_schema`] 를 통과한 값(zod 출력)에서. 통과한 값이면 None 이 아니다
    pub fn from_json(v: &Value) -> Option<Self> {
        match v["kind"].as_str()? {
            "rename_set" => Some(MappingRef::RenameSet(RenameSet {
                base: VersionKey::from_json(&v["base"])?,
                target: VersionKey::from_json(&v["target"])?,
                mappings: items(&v["mappings"], RenameRow::from_json)?,
            })),
            "migration_pair" => Some(MappingRef::MigrationPair(MigrationPair {
                from: SchemaKey::from_json(&v["from"])?,
                to: SchemaKey::from_json(&v["to"])?,
                next_revision: v["nextRevision"].as_i64()?,
                revisions: items(&v["revisions"], MigrationRevision::from_json)?,
            })),
            _ => None,
        }
    }

    /// `refDbUids`: ref 가 잇는 두 Database 의 uid
    pub fn db_uids(&self) -> [&str; 2] {
        match self {
            MappingRef::RenameSet(r) => [&r.base.schema.db_uid, &r.target.schema.db_uid],
            MappingRef::MigrationPair(p) => [&p.from.db_uid, &p.to.db_uid],
        }
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}

fn items<T>(v: &Value, item: fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    v.as_array()?.iter().map(item).collect()
}

/// `sameSchema`
pub fn same_schema(a: &SchemaKey, b: &SchemaKey) -> bool {
    a.db_uid == b.db_uid && a.schema_name == b.schema_name
}

/// Database uid: 소문자 hex 32자 (catalog.newDatabaseUid 와 같은 형식, `/^[0-9a-f]{32}$/`)
pub fn is_database_uid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `DatabaseUidSchema`
pub fn database_uid_schema() -> Schema {
    string().regex(is_database_uid, "/^[0-9a-f]{32}$/")
}

fn schema_key_schema() -> Schema {
    object([
        ("dbUid", database_uid_schema()),
        ("dbName", string()),
        ("schemaName", string()),
    ])
}

fn version_key_schema() -> Schema {
    schema_key_schema().extend([("versionNo", number().int().positive())])
}

/// table 매핑에는 table_name 이 없고 column·index 매핑에는 있다 (rename_mappings 의 CHECK 와 같다)
fn rename_row_schema() -> Schema {
    object([
        ("kind", enumeration(&["table", "column", "index"])),
        ("tableName", string().nullable()),
        ("oldName", string()),
        ("newName", string()),
        ("createdBy", string()),
    ])
    .refine(|r| (r["kind"] == "table") == r["tableName"].is_null())
}

fn migration_revision_schema() -> Schema {
    object([
        ("revision", number().int().positive()),
        ("filename", string()),
        ("ruleCount", number().int().nonnegative()),
        ("note", string().nullable()),
        ("uploadedBy", string()),
        ("uploadedAt", string()),
        ("source", string()),
    ])
}

/// zod 출력(JSON)의 `sameSchema`
fn same_schema_json(a: &Value, b: &Value) -> bool {
    a["dbUid"] == b["dbUid"] && a["schemaName"] == b["schemaName"]
}

/// 값을 JSON 텍스트로 바꿔 Set 에 넣었을 때 크기가 그대로인지 (`new Set(…).size === length`)
fn all_distinct(keys: impl Iterator<Item = Value>) -> bool {
    let mut seen = HashSet::new();
    keys.map(|k| k.to_string()).all(|k| seen.insert(k))
}

fn not_same_version(r: &Value) -> bool {
    !(same_schema_json(&r["base"], &r["target"])
        && r["base"]["versionNo"] == r["target"]["versionNo"])
}

/// 한 쌍 안에서 ux_renames 와 같은 키 (kind, coalesce(table_name, ''), old_name) 가 겹치면 넣을 때 UNIQUE 위반이 난다
fn distinct_renames(r: &Value) -> bool {
    let mappings = r["mappings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    all_distinct(mappings.iter().map(|m| {
        let table = if m["tableName"].is_null() {
            json!("")
        } else {
            m["tableName"].clone()
        };
        json!([m["kind"], table, m["oldName"]])
    }))
}

fn different_schemas(r: &Value) -> bool {
    !same_schema_json(&r["from"], &r["to"])
}

fn revisions_of(r: &Value) -> &[Value] {
    r["revisions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn distinct_revisions(r: &Value) -> bool {
    all_distinct(revisions_of(r).iter().map(|v| v["revision"].clone()))
}

fn next_above_revisions(r: &Value) -> bool {
    let next = r["nextRevision"].as_f64();
    revisions_of(r)
        .iter()
        .all(|v| matches!((next, v["revision"].as_f64()), (Some(n), Some(rev)) if n > rev))
}

/// `MappingRefSchema`: 받은 파일의 transfer_refs.payload 검증용. 가져올 때 SQLite 제약 오류로 터지지 않도록 불변식도 여기서 거른다
pub fn mapping_ref_schema() -> Schema {
    discriminated_union(
        "kind",
        [
            object([
                ("kind", literal("rename_set")),
                ("base", version_key_schema()),
                ("target", version_key_schema()),
                ("mappings", array(rename_row_schema())),
            ])
            .refine(not_same_version)
            .refine(distinct_renames),
            object([
                ("kind", literal("migration_pair")),
                ("from", schema_key_schema()),
                ("to", schema_key_schema()),
                ("nextRevision", number().int().positive()),
                ("revisions", array(migration_revision_schema())),
            ])
            .refine(different_schemas)
            .refine(distinct_revisions)
            .refine(next_above_revisions),
        ],
    )
}

/// 받은 파일의 TEXT 값 (carry §7). node:sqlite 는 V8 의 UTF-8 디코더로 읽어 잘못된 바이트를 U+FFFD 로 바꾼다. TEXT 가 아니면 None
pub(crate) fn lossy_text(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

/// 받은 파일에서 읽는 TEXT 열. 잘못된 UTF-8 은 U+FFFD 로 바꾸고(rusqlite `String` 은 오류다), TEXT 가 아니면 타입 오류다
pub(crate) struct Lossy(pub String);

impl FromSql for Lossy {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        lossy_text(value)
            .map(Lossy)
            .ok_or(FromSqlError::InvalidType)
    }
}
