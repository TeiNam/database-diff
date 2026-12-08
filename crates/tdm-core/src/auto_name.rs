//! auto-name.ts: 자동 제약명 '<테이블>_chk_N'·'<테이블>_ibfk_N' 의 테이블 rename 보정.
//! RENAME TABLE 은 자동 제약명 '<옛 테이블>_chk_N'·'<옛 테이블>_ibfk_N' 을 '<새 테이블>_…_N' 으로 바꾼다 (맞바꾸기·연쇄의
//! 임시 이름을 거쳐도 마지막 이름이 남는다). CHECK·FK 추가는 rename 뒤에 실행되므로 새 이름으로 비교·출력한다
use crate::model::ForeignKey;

/// kind 는 'chk' 또는 'ibfk'. 번호(`/^\d+$/`)는 ASCII 숫자만이다
pub fn renamed_auto_name(name: &str, from: &str, to: &str, kind: &str) -> String {
    if from == to {
        return name.to_owned();
    }
    let n = name.strip_prefix(&format!("{from}_{kind}_")).unwrap_or("");
    if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
        format!("{to}_{kind}_{n}")
    } else {
        name.to_owned()
    }
}

/// 보정한 FK 이름이 같은 테이블의 다른 FK 이름과 겹치는지 (c_ibfk_1 과 명시적 c2_ibfk_1 이 함께 있고 c→c2).
/// 다른 FK 는 배열 위치로 가린다 (TS 는 객체 동일성 `o !== f`)
pub fn fk_auto_name_collides(fks: &[ForeignKey], from: &str, to: &str) -> bool {
    fks.iter().enumerate().any(|(i, f)| {
        let renamed = renamed_auto_name(&f.name, from, to, "ibfk");
        renamed != f.name
            && fks
                .iter()
                .enumerate()
                .any(|(j, o)| j != i && o.name == renamed)
    })
}

/// 테이블 rename 뒤의 FK 이름 (fks 순서). 보정명이 다른 FK 이름과 겹치면 보정하지 않고 원래 이름을 쓴다 (그 테이블은 수동 확인)
pub fn renamed_fk_names(fks: &[ForeignKey], from: &str, to: &str) -> Vec<String> {
    if fk_auto_name_collides(fks, from, to) {
        return fks.iter().map(|f| f.name.clone()).collect();
    }
    fks.iter()
        .map(|f| renamed_auto_name(&f.name, from, to, "ibfk"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fk(name: &str) -> ForeignKey {
        ForeignKey {
            name: name.into(),
            columns: vec![],
            ref_schema: None,
            ref_table: "p".into(),
            ref_columns: vec![],
            on_delete: None,
            on_update: None,
        }
    }

    /// 번호는 ASCII 숫자만이다 (`\d`: 아랍 숫자 ١ 은 아니다)
    #[test]
    fn renames_only_ascii_numbered_auto_names() {
        let cases = [
            ("a_ibfk_1", "a", "b", "ibfk", "b_ibfk_1"),
            ("a_chk_12", "a", "b", "chk", "b_chk_12"),
            ("a_ibfk_x", "a", "b", "ibfk", "a_ibfk_x"),
            ("a_ibfk_", "a", "b", "ibfk", "a_ibfk_"),
            ("a_ibfk_١", "a", "b", "ibfk", "a_ibfk_١"),
            ("a_ibfk_1", "a", "a", "ibfk", "a_ibfk_1"),
            ("é_ibfk_1", "é", "ü", "ibfk", "ü_ibfk_1"),
            ("a_chk_1", "a", "b", "ibfk", "a_chk_1"),
        ];
        for (name, from, to, kind, expected) in cases {
            assert_eq!(renamed_auto_name(name, from, to, kind), expected, "{name}");
        }
    }

    /// 조사 §5.2: 다른 FK 는 배열 위치로 가린다 (이름이 같은 두 FK 도 서로 다른 FK 다)
    #[test]
    fn collisions_compare_other_foreign_keys_by_position() {
        let cases = [
            (
                ["c_ibfk_1", "c2_ibfk_1"],
                "c2",
                true,
                ["c_ibfk_1", "c2_ibfk_1"],
            ),
            (["c_ibfk_1", "x"], "c2", false, ["c2_ibfk_1", "x"]),
            (
                ["c_ibfk_1", "c_ibfk_1"],
                "d",
                false,
                ["d_ibfk_1", "d_ibfk_1"],
            ),
            (
                ["c_ibfk_1", "d_ibfk_1"],
                "d",
                true,
                ["c_ibfk_1", "d_ibfk_1"],
            ),
        ];
        for (names, to, collides, renamed) in cases {
            let fks = names.map(fk);
            assert_eq!(fk_auto_name_collides(&fks, "c", to), collides, "{names:?}");
            assert_eq!(renamed_fk_names(&fks, "c", to), renamed, "{names:?}");
        }
    }
}
