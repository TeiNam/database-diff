//! ALTER 적용으로 만든 버전의 기준·스크립트 (repos/derivations.ts, 마이그레이션 009)
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tdm_core::apply::types::ApplyDefaults;

/// `Derivation`
#[derive(Debug, Clone, PartialEq)]
pub struct Derivation {
    /// 기준 버전이 지워지면 None
    pub base_version_id: Option<i64>,
    pub base_version_no: i64,
    pub script: String,
    pub statement_count: i64,
    pub defaults: ApplyDefaults,
}

impl Derivation {
    /// `{baseVersionId, baseVersionNo, script, statementCount, defaults: {charset, collation}}`
    pub fn to_json(&self) -> Value {
        json!({
            "baseVersionId": self.base_version_id,
            "baseVersionNo": self.base_version_no,
            "script": self.script,
            "statementCount": self.statement_count,
            "defaults": {"charset": self.defaults.charset, "collation": self.defaults.collation},
        })
    }
}

/// `saveDerivation`: 트랜잭션은 호출자가 연다 (새 버전과 같은 트랜잭션)
pub fn save_derivation(conn: &Connection, version_id: i64, d: &Derivation) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO schema_version_derivations (version_id, base_version_id, base_version_no, script, statement_count, default_charset, default_collation)
           VALUES (?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            version_id,
            d.base_version_id,
            d.base_version_no,
            d.script,
            d.statement_count,
            d.defaults.charset,
            d.defaults.collation
        ],
    )?;
    Ok(())
}

/// `loadDerivation`: ALTER 로 만든 버전이 아니면 None
pub fn load_derivation(conn: &Connection, version_id: i64) -> rusqlite::Result<Option<Derivation>> {
    conn.query_row(
        "SELECT base_version_id, base_version_no, script, statement_count, default_charset, default_collation FROM schema_version_derivations WHERE version_id = ?",
        [version_id],
        |row| {
            Ok(Derivation {
                base_version_id: row.get(0)?,
                base_version_no: row.get(1)?,
                script: row.get(2)?,
                statement_count: row.get(3)?,
                defaults: ApplyDefaults {
                    charset: row.get(4)?,
                    collation: row.get(5)?,
                },
            })
        },
    )
    .optional()
}
