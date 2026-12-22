//! 사용자 (repos/users.ts, 정찰 §3.6)
use std::ffi::c_int;

use axum::http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row, ffi};
use serde_json::{Value, json};

use crate::app::ApiError;
use crate::db::connection::with_tx;
use crate::errors::AppError;
use crate::time::{iso_from_ms, now_ms};

/// SQLite 확장 오류 코드: SQLITE_CONSTRAINT_UNIQUE · PRIMARYKEY · ROWID
const UNIQUE_ERRCODES: [c_int; 3] = [
    ffi::SQLITE_CONSTRAINT_UNIQUE,
    ffi::SQLITE_CONSTRAINT_PRIMARYKEY,
    ffi::SQLITE_CONSTRAINT_ROWID,
];
const LAST_ADMIN: &str = "마지막 관리자는 강등하거나 비활성화할 수 없습니다";

/// 데스크톱 로컬 사용자의 password_hash (판정 D13). scrypt 형식이 아니라 어떤 비밀번호로도 맞지 않는다. 로컬 사용자는 이 표시로 찾는다
pub const LOCAL_PASSWORD_HASH: &str = "!local";

/// repos/users.ts `User`. role 은 `admin`·`dba`·`viewer` 가운데 하나다 (CHECK 제약)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub role: String,
    pub disabled: bool,
    pub created_at: String,
}

impl User {
    /// routes/auth.ts `publicUser`: `{id, username, role}`
    pub fn public(&self) -> Value {
        json!({"id": self.id, "username": self.username, "role": self.role})
    }

    /// `role === 'admin'`
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }

    /// 사용자 객체 `{id, username, role, disabled, createdAt}` (/api/users 의 응답)
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "username": self.username,
            "role": self.role,
            "disabled": self.disabled,
            "createdAt": self.created_at,
        })
    }
}

/// `UserPatch`: 없는 항목은 바꾸지 않는다. 해시를 담으므로 Debug 를 두지 않는다(로그에 남지 않게)
#[derive(Clone, Default)]
pub struct UserPatch {
    pub role: Option<String>,
    pub disabled: Option<bool>,
    pub password_hash: Option<String>,
}

/// `findLoginCandidate` 의 결과: 사용자와 저장된 비밀번호 해시
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCandidate {
    pub user: User,
    pub password_hash: String,
}

const COLUMNS: &str = "id, username, role, disabled, created_at, password_hash";

/// `toUser`. disabled 는 0 이 아니면 비활성으로 본다 (Node 는 `=== 1`. 앱은 0·1 만 쓰고, 다른 값은 확인할 수 없으니 막는다)
pub(crate) fn user_from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(offset)?,
        username: row.get(offset + 1)?,
        role: row.get(offset + 2)?,
        disabled: row.get::<_, i64>(offset + 3)? != 0,
        created_at: row.get(offset + 4)?,
    })
}

/// `findLoginCandidate`: username 열은 NOCASE 라 대소문자를 가리지 않고 찾는다
pub fn find_login_candidate(
    conn: &Connection,
    username: &str,
) -> rusqlite::Result<Option<LoginCandidate>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM users WHERE username = ?"),
        [username],
        |row| {
            Ok(LoginCandidate {
                user: user_from_row(row, 0)?,
                password_hash: row.get(5)?,
            })
        },
    )
    .optional()
}

/// `isUniqueViolation`
pub fn is_unique_violation(err: &rusqlite::Error) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(e, _) if UNIQUE_ERRCODES.contains(&e.extended_code.get()))
}

/// `createUser`: 같은 이름(대소문자 무시)이 있으면 409 다
pub fn create_user(
    conn: &Connection,
    username: &str,
    password_hash: &str,
    role: &str,
) -> Result<User, ApiError> {
    conn.query_row(
        &format!(
            "INSERT INTO users (username, password_hash, role, created_at) VALUES (?, ?, ?, ?) RETURNING {COLUMNS}"
        ),
        (username, password_hash, role, iso_from_ms(now_ms())),
        |row| user_from_row(row, 0),
    )
    .map_err(|e| {
        if is_unique_violation(&e) {
            AppError::new(StatusCode::CONFLICT, "이미 존재하는 사용자명입니다").into()
        } else {
            e.into()
        }
    })
}

/// `getUser`
pub fn get_user(conn: &Connection, id: i64) -> rusqlite::Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM users WHERE id = ?"),
        [id],
        |row| user_from_row(row, 0),
    )
    .optional()
}

/// 로컬 사용자 ([`LOCAL_PASSWORD_HASH`] 인 사용자 가운데 먼저 만든 것)
pub fn find_local_user_id(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM users WHERE password_hash = ? ORDER BY id LIMIT 1",
        [LOCAL_PASSWORD_HASH],
        |row| row.get(0),
    )
    .optional()
}

/// `listUsers`: 사용자명 순 (NOCASE)
pub fn list_users(conn: &Connection) -> rusqlite::Result<Vec<User>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM users ORDER BY username"))?;
    let users = stmt.query_map([], |row| user_from_row(row, 0))?;
    users.collect()
}

/// `countActiveAdmins`
pub fn count_active_admins(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0",
        [],
        |row| row.get(0),
    )
}

/// `updateUser`: 변경 후에는 (바뀐 것이 없어도) 그 사용자의 세션을 모두 끊는다. 마지막 활성 관리자는 강등·비활성화할 수 없다
pub fn update_user(conn: &Connection, id: i64, patch: &UserPatch) -> Result<User, ApiError> {
    let not_found = || AppError::new(StatusCode::NOT_FOUND, "사용자를 찾을 수 없습니다");
    let user = get_user(conn, id)?.ok_or_else(not_found)?;
    let demoted = patch.role.as_deref().is_some_and(|role| role != "admin");
    let loses_admin =
        user.is_admin() && !user.disabled && (demoted || patch.disabled == Some(true));
    with_tx(conn, || {
        if loses_admin && count_active_admins(conn)? <= 1 {
            return Err(AppError::new(StatusCode::CONFLICT, LAST_ADMIN).into());
        }
        if let Some(role) = &patch.role {
            conn.execute("UPDATE users SET role = ? WHERE id = ?", (role, id))?;
        }
        if let Some(disabled) = patch.disabled {
            conn.execute(
                "UPDATE users SET disabled = ? WHERE id = ?",
                (i64::from(disabled), id),
            )?;
        }
        if let Some(hash) = &patch.password_hash {
            conn.execute(
                "UPDATE users SET password_hash = ? WHERE id = ?",
                (hash, id),
            )?;
        }
        conn.execute("DELETE FROM sessions WHERE user_id = ?", [id])?;
        Ok::<_, ApiError>(())
    })?;
    // Node 의 `getUser(db, id)!`: 연결을 잡은 채라 행은 그대로 있다
    Ok(get_user(conn, id)?.ok_or_else(not_found)?)
}
