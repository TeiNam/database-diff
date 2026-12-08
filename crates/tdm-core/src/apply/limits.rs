//! apply/limits.ts: 테이블 한도. 테이블 하나를 다루는 계산(키 짝 비교·이름 짓기·위치 찾기·FK 다시 확인)도 이 한도로 묶인다
//! - InnoDB 한도 (MySQL 8.0.46·8.4.11 실측): 키는 PRIMARY·FK 자동 인덱스를 포함해 64개, 컬럼은 1017개
//! - FK 는 MySQL 에 한도가 없지만 문장마다 그 테이블의 FK 를 모두 다시 확인하므로 적용 시간을 묶으려고 64개까지만 받는다

use crate::apply::types::{RE_EXPORT, fail};
use crate::error::CoreError;
use crate::model::Table;

pub const MAX_KEYS: usize = 64;
pub const MAX_COLUMNS: usize = 1017;
pub const MAX_FOREIGN_KEYS: usize = 64;
/// 바이트 한도 (MySQL 8.0.46·8.4.11 실측): VARCHAR·VARBINARY 는 65535 바이트. 엄격하지 않은 세션은 정의를 조용히 바꿔 받으므로 SQL_MODE 와 상관없이 거부한다
pub const MAX_VARCHAR_BYTES: u32 = 65535;

pub fn assert_key_count(count: usize) -> Result<(), CoreError> {
    if count > MAX_KEYS {
        return fail(format!(
            "키가 너무 많습니다 — 테이블당 {MAX_KEYS}개까지입니다 (MySQL 1069)"
        ));
    }
    Ok(())
}

pub fn assert_column_count(count: usize) -> Result<(), CoreError> {
    if count > MAX_COLUMNS {
        return fail(format!(
            "컬럼이 너무 많습니다 — InnoDB 테이블당 {MAX_COLUMNS}개까지입니다 (MySQL 1117)"
        ));
    }
    Ok(())
}

pub fn assert_foreign_key_count(t: &Table) -> Result<(), CoreError> {
    if t.foreign_keys.len() <= MAX_FOREIGN_KEYS {
        return Ok(());
    }
    fail(format!(
        "테이블 `{}` 의 FK 가 {MAX_FOREIGN_KEYS}개를 넘습니다 — 문장마다 테이블의 FK 를 모두 다시 확인하므로 FK 가 이렇게 많은 테이블은 1차 지원 범위가 아닙니다 — {RE_EXPORT}",
        t.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table_with_fks(count: usize) -> Table {
        let fks: Vec<_> = (0..count)
            .map(|k| json!({ "name": format!("fk{k}"), "columns": ["a"], "refTable": "p", "refColumns": ["id"] }))
            .collect();
        serde_json::from_value(json!({
            "kind": "table", "name": "t", "columns": [], "indexes": [], "foreignKeys": fks,
            "checks": [], "options": [], "fidelity": "full"
        }))
        .unwrap()
    }

    #[test]
    fn counts_up_to_the_limit_pass() {
        assert!(assert_key_count(MAX_KEYS).is_ok());
        assert_eq!(
            assert_key_count(65).unwrap_err().message,
            "키가 너무 많습니다 — 테이블당 64개까지입니다 (MySQL 1069)"
        );
        assert!(assert_column_count(MAX_COLUMNS).is_ok());
        assert_eq!(
            assert_column_count(1018).unwrap_err().message,
            "컬럼이 너무 많습니다 — InnoDB 테이블당 1017개까지입니다 (MySQL 1117)"
        );
        assert_eq!(MAX_VARCHAR_BYTES, 65535);
    }

    #[test]
    fn foreign_keys_over_64_are_out_of_scope() {
        assert!(assert_foreign_key_count(&table_with_fks(MAX_FOREIGN_KEYS)).is_ok());
        let e = assert_foreign_key_count(&table_with_fks(65)).unwrap_err();
        assert_eq!(e.kind, "ApplyFailure");
        assert_eq!(
            e.message,
            format!(
                "테이블 `t` 의 FK 가 64개를 넘습니다 — 문장마다 테이블의 FK 를 모두 다시 확인하므로 FK 가 이렇게 많은 테이블은 1차 지원 범위가 아닙니다 — {RE_EXPORT}"
            )
        );
    }
}
