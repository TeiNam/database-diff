//! 사용자 (repos/users.ts). Task 6 은 로그인·세션에 쓰는 것만 옮긴다. 목록·생성·수정은 Task 7 이 더한다
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Value, json};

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
