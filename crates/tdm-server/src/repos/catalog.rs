//! Database·Schema 목록과 트리 (repos/catalog.ts, 정찰 §3.6)
use axum::http::StatusCode;
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Value, json};
use tdm_core::dialect::Dialect;

use crate::app::ApiError;
use crate::errors::AppError;
use crate::repos::users::is_unique_violation;
use crate::time::{iso_from_ms, now_ms};

/// `newDatabaseUid` 의 난수 바이트 수 (소문자 hex 32자)
const UID_BYTES: usize = 16;
const CONFIRM_MISMATCH: &str = "확인용 이름이 일치하지 않습니다";
const TREE_SQL: &str = "
    SELECT d.id, d.name, d.description, d.created_at, d.dialect, s.id AS schema_id, s.name AS schema_name,
           v.id AS version_id, v.version_no, v.uploaded_at
      FROM databases d
      LEFT JOIN schemas s ON s.database_id = d.id
      LEFT JOIN schema_versions v ON v.id = (
        SELECT id FROM schema_versions WHERE schema_id = s.id ORDER BY version_no DESC LIMIT 1)
     ORDER BY d.name, s.name";

/// `DatabaseRow`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseRow {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub created_at: String,
    pub dialect: Dialect,
}

impl DatabaseRow {
    /// `{id, name, description, createdAt, dialect?}`
    pub fn to_json(&self) -> Value {
        let mut database = json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "createdAt": self.created_at,
        });
        put_dialect(&mut database, self.dialect);
        database
    }
}

/// `SchemaRow`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaRow {
    pub id: i64,
    pub name: String,
    pub database_id: i64,
    pub database_name: String,
    /// 응답에는 싣지 않는다 (DMS 매핑처럼 MySQL 만 받는 요청을 가른다)
    pub dialect: Dialect,
}

impl SchemaRow {
    /// `{id, name, databaseId, databaseName}`
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "databaseId": self.database_id,
            "databaseName": self.database_name,
        })
    }
}

/// `toDatabase`: id, name, description, created_at, dialect 열
fn database_from_row(row: &Row<'_>) -> rusqlite::Result<DatabaseRow> {
    Ok(DatabaseRow {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        created_at: row.get(3)?,
        dialect: dialect_at(row, 4)?,
    })
}

/// `mysql`·`postgresql` 의 Dialect
pub fn dialect_of(text: &str) -> Option<Dialect> {
    [Dialect::Mysql, Dialect::Postgresql]
        .into_iter()
        .find(|d| d.as_str() == text)
}

/// `databases.dialect` 열의 값 (011 의 CHECK 가 mysql·postgresql 만 둔다)
pub fn dialect_at(row: &Row<'_>, idx: usize) -> rusqlite::Result<Dialect> {
    let text: String = row.get(idx)?;
    dialect_of(&text).ok_or_else(|| {
        let message = format!("알 수 없는 dialect 입니다: {text}");
        rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, message.into())
    })
}

/// MySQL 응답은 지금 그대로 둔다: PostgreSQL 일 때만 `dialect` 키를 싣는다
pub fn put_dialect(json: &mut Value, dialect: Dialect) {
    if dialect != Dialect::Mysql {
        json["dialect"] = dialect.as_str().into();
    }
}

/// unique 위반은 409 `DUPLICATE` 다
fn duplicate_or(err: rusqlite::Error) -> ApiError {
    if is_unique_violation(&err) {
        AppError::new(StatusCode::CONFLICT, "이미 존재하는 Database 이름입니다").into()
    } else {
        err.into()
    }
}

/// 확인용 이름은 trim 없이 정확히 같아야 한다
fn confirm(name: &str, confirm_name: &str) -> Result<(), AppError> {
    if name == confirm_name {
        Ok(())
    } else {
        Err(AppError::new(StatusCode::BAD_REQUEST, CONFIRM_MISMATCH))
    }
}

/// `getDatabase`: 없으면 404
pub fn get_database(conn: &Connection, id: i64) -> Result<DatabaseRow, ApiError> {
    let found = conn
        .query_row(
            "SELECT id, name, description, created_at, dialect FROM databases WHERE id = ?",
            [id],
            database_from_row,
        )
        .optional()?;
    Ok(found.ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "Database를 찾을 수 없습니다"))?)
}

/// `newDatabaseUid`: 소문자 hex 32자 (마이그레이션 010 의 lower(hex(randomblob(16))) 와 같은 형식)
pub fn new_database_uid() -> String {
    let mut bytes = [0; UID_BYTES];
    // OS 난수원이 없으면 계속할 수 없다(입력과 무관한 실패라 panic 한다)
    getrandom::fill(&mut bytes).expect("OS 난수원을 읽을 수 없습니다");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `createDatabase`: 이름이 있으면 409 다. dialect 는 만든 뒤 바꾸지 않는다
pub fn create_database(
    conn: &Connection,
    name: &str,
    description: Option<&str>,
    dialect: Dialect,
) -> Result<DatabaseRow, ApiError> {
    let row = (
        new_database_uid(),
        name,
        description,
        iso_from_ms(now_ms()),
        dialect.as_str(),
    );
    conn.execute(
        "INSERT INTO databases (uid, name, description, created_at, dialect) VALUES (?, ?, ?, ?, ?)",
        row,
    )
    .map_err(duplicate_or)?;
    get_database(conn, conn.last_insert_rowid())
}

/// `updateDatabase`: 없는 항목은 지금 값을 둔다(빈 설명 `""` 은 그대로 저장한다)
pub fn update_database(
    conn: &Connection,
    id: i64,
    name: Option<&str>,
    description: Option<&str>,
) -> Result<DatabaseRow, ApiError> {
    let current = get_database(conn, id)?;
    let description = description.or(current.description.as_deref());
    conn.execute(
        "UPDATE databases SET name = ?, description = ? WHERE id = ?",
        (name.unwrap_or(&current.name), description, id),
    )
    .map_err(duplicate_or)?;
    get_database(conn, id)
}

/// `deleteDatabase`: 하위 Schema·버전·객체까지 함께 지워지므로 이름을 한 번 더 받는다
pub fn delete_database(conn: &Connection, id: i64, confirm_name: &str) -> Result<(), ApiError> {
    confirm(&get_database(conn, id)?.name, confirm_name)?;
    conn.execute("DELETE FROM databases WHERE id = ?", [id])?;
    Ok(())
}

/// `deleteSchema`: 버전·객체 이력까지 함께 지워지므로(FK 연쇄) 이름을 한 번 더 받는다
pub fn delete_schema(conn: &Connection, id: i64, confirm_name: &str) -> Result<(), ApiError> {
    confirm(&get_schema(conn, id)?.name, confirm_name)?;
    conn.execute("DELETE FROM schemas WHERE id = ?", [id])?;
    Ok(())
}

/// 있는 Database 와 dialect 가 다른 정의서 (dialect 는 mysql·postgresql 둘뿐이라 있는 쪽만 보면 된다)
fn dialect_mismatch(existing: Dialect) -> AppError {
    let message = match existing {
        Dialect::Mysql => {
            "이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요"
        }
        Dialect::Postgresql => {
            "이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요"
        }
    };
    AppError::new(StatusCode::BAD_REQUEST, message)
}

/// `ensureDatabase`: 그 이름의 id, 없으면 (설명 없이) 그 dialect 로 만든다. 있는 Database 의 dialect 가 다르면 400 이다
pub fn ensure_database(conn: &Connection, name: &str, dialect: Dialect) -> Result<i64, ApiError> {
    let found = conn
        .query_row(
            "SELECT id, dialect FROM databases WHERE name = ?",
            [name],
            |row| Ok((row.get::<_, i64>(0)?, dialect_at(row, 1)?)),
        )
        .optional()?;
    if let Some((id, existing)) = found {
        return if existing == dialect {
            Ok(id)
        } else {
            Err(dialect_mismatch(existing).into())
        };
    }
    conn.execute(
        "INSERT INTO databases (uid, name, created_at, dialect) VALUES (?, ?, ?, ?)",
        (
            new_database_uid(),
            name,
            iso_from_ms(now_ms()),
            dialect.as_str(),
        ),
    )?;
    Ok(conn.last_insert_rowid())
}

/// `ensureSchema`: 그 Database 에서 그 이름의 id, 없으면 만든다
pub fn ensure_schema(conn: &Connection, database_id: i64, name: &str) -> rusqlite::Result<i64> {
    let found = conn
        .query_row(
            "SELECT id FROM schemas WHERE database_id = ? AND name = ?",
            (database_id, name),
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO schemas (database_id, name) VALUES (?, ?)",
        (database_id, name),
    )?;
    Ok(conn.last_insert_rowid())
}

/// `getSchema`: 없으면 404
pub fn get_schema(conn: &Connection, id: i64) -> Result<SchemaRow, ApiError> {
    let found = conn
        .query_row(
            "SELECT s.id, s.name, s.database_id, d.name AS database_name, d.dialect
               FROM schemas s JOIN databases d ON d.id = s.database_id WHERE s.id = ?",
            [id],
            |row| {
                Ok(SchemaRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    database_id: row.get(2)?,
                    database_name: row.get(3)?,
                    dialect: dialect_at(row, 4)?,
                })
            },
        )
        .optional()?;
    Ok(found.ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "Schema를 찾을 수 없습니다"))?)
}

/// `getTree`: Database 마다 `schemas: [{id, name, latestVersion}]` 를 붙인다. 버전이 없으면 latestVersion 은 null 이다.
/// Database 이름은 UNIQUE 라 이름 순으로 읽으면 한 Database 의 줄이 이어서 나온다(Node 의 id 별 Map 과 같은 묶음)
pub fn get_tree(conn: &Connection) -> rusqlite::Result<Value> {
    let mut stmt = conn.prepare(TREE_SQL)?;
    let mut rows = stmt.query([])?;
    let mut tree: Vec<(DatabaseRow, Vec<Value>)> = Vec::new();
    while let Some(row) = rows.next()? {
        let database = database_from_row(row)?;
        if tree.last().is_none_or(|(last, _)| last.id != database.id) {
            tree.push((database, Vec::new()));
        }
        let (Some(schema_id), Some((_, schemas))) =
            (row.get::<_, Option<i64>>(5)?, tree.last_mut())
        else {
            continue;
        };
        let latest = match row.get::<_, Option<i64>>(7)? {
            None => Value::Null,
            Some(id) => {
                json!({"id": id, "versionNo": row.get::<_, i64>(8)?, "uploadedAt": row.get::<_, String>(9)?})
            }
        };
        schemas.push(
            json!({"id": schema_id, "name": row.get::<_, String>(6)?, "latestVersion": latest}),
        );
    }
    let tree = tree.into_iter().map(|(database, schemas)| {
        let mut entry = database.to_json();
        entry["schemas"] = schemas.into();
        entry
    });
    Ok(tree.collect())
}

/// `databaseLinks`: rename·DMS 매핑으로 이어진 서로 다른 Database 쌍 `[a, b]` (a < b). 화면이 내보낼 Database 를 고를 때 함께 고르라고 알린다
pub fn database_links(conn: &Connection) -> rusqlite::Result<Value> {
    const VERSION_DB: &str = "(SELECT s.database_id FROM schema_versions v JOIN schemas s ON s.id = v.schema_id WHERE v.id = ";
    const SCHEMA_DB: &str = "(SELECT database_id FROM schemas WHERE id = ";
    let sql = format!(
        "SELECT DISTINCT min(a, b) AS a, max(a, b) AS b FROM (
           SELECT {VERSION_DB}base_version_id) AS a, {VERSION_DB}target_version_id) AS b FROM rename_mappings
           UNION ALL SELECT {VERSION_DB}base_version_id), {VERSION_DB}target_version_id) FROM rename_mapping_sets
           UNION ALL SELECT {SCHEMA_DB}from_schema_id), {SCHEMA_DB}to_schema_id) FROM migration_mappings
           UNION ALL SELECT {SCHEMA_DB}from_schema_id), {SCHEMA_DB}to_schema_id) FROM migration_pairs
         ) WHERE a <> b ORDER BY a, b"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok(json!([row.get::<_, i64>(0)?, row.get::<_, i64>(1)?]))
    })?;
    rows.collect()
}
