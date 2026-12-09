//! apply/native-functions.ts: MySQL 8.0/8.4 의 내장 함수 이름 (리뷰 10회차 R10-1). 따옴표·스키마 없이 쓴 '이름(' 이 이름이 같은 저장 함수가 있어도 내장 함수를 부르는지 가른다
//! (stored-call.ts). 두 버전에서 같게 내장 함수인 이름만 둔다 (8.0.46·8.4.11 실측). 빠진 내장 함수 이름은 저장 함수 호출로 세어 보수적이다

use std::collections::HashSet;
use std::sync::LazyLock;

/// 이름과 '(' 사이에 공백·주석을 끼워도 내장 함수인 이름 (소문자). 키워드 문법 함수(IF·CHAR·INSERT·REPLACE·VALUES …)와 네이티브 함수 표의 이름(CONCAT·JSON_LENGTH …)이다
const NATIVE: [&str; 356] = [
    "abs",
    "acos",
    "addtime",
    "aes_decrypt",
    "aes_encrypt",
    "any_value",
    "ascii",
    "asin",
    "atan",
    "atan2",
    "avg",
    "benchmark",
    "bin",
    "bin_to_uuid",
    "bit_count",
    "bit_length",
    "ceil",
    "ceiling",
    "char",
    "char_length",
    "character_length",
    "charset",
    "coalesce",
    "coercibility",
    "collation",
    "compress",
    "concat",
    "concat_ws",
    "connection_id",
    "conv",
    "convert",
    "convert_tz",
    "cos",
    "cot",
    "crc32",
    "cume_dist",
    "current_date",
    "current_role",
    "current_time",
    "current_timestamp",
    "current_user",
    "database",
    "date",
    "date_format",
    "datediff",
    "day",
    "dayname",
    "dayofmonth",
    "dayofweek",
    "dayofyear",
    "default",
    "degrees",
    "dense_rank",
    "elt",
    "exp",
    "export_set",
    "extractvalue",
    "field",
    "find_in_set",
    "first_value",
    "floor",
    "format",
    "format_bytes",
    "format_pico_time",
    "found_rows",
    "from_base64",
    "from_days",
    "from_unixtime",
    "geomcollection",
    "geometrycollection",
    "get_format",
    "get_lock",
    "greatest",
    "grouping",
    "gtid_subset",
    "gtid_subtract",
    "hex",
    "hour",
    "icu_version",
    "if",
    "ifnull",
    "inet6_aton",
    "inet6_ntoa",
    "inet_aton",
    "inet_ntoa",
    "insert",
    "instr",
    "interval",
    "is_free_lock",
    "is_ipv4",
    "is_ipv4_compat",
    "is_ipv4_mapped",
    "is_ipv6",
    "is_used_lock",
    "is_uuid",
    "isnull",
    "json_array",
    "json_array_append",
    "json_array_insert",
    "json_contains",
    "json_contains_path",
    "json_depth",
    "json_extract",
    "json_insert",
    "json_keys",
    "json_length",
    "json_merge",
    "json_merge_patch",
    "json_merge_preserve",
    "json_object",
    "json_overlaps",
    "json_pretty",
    "json_quote",
    "json_remove",
    "json_replace",
    "json_schema_valid",
    "json_schema_validation_report",
    "json_search",
    "json_set",
    "json_storage_free",
    "json_storage_size",
    "json_table",
    "json_type",
    "json_unquote",
    "json_valid",
    "json_value",
    "lag",
    "last_day",
    "last_insert_id",
    "last_value",
    "lcase",
    "lead",
    "least",
    "left",
    "length",
    "linestring",
    "ln",
    "load_file",
    "localtime",
    "localtimestamp",
    "locate",
    "log",
    "log10",
    "log2",
    "lower",
    "lpad",
    "ltrim",
    "make_set",
    "makedate",
    "maketime",
    "master_pos_wait",
    "mbrcontains",
    "mbrcoveredby",
    "mbrcovers",
    "mbrdisjoint",
    "mbrequals",
    "mbrintersects",
    "mbroverlaps",
    "mbrtouches",
    "mbrwithin",
    "md5",
    "microsecond",
    "minute",
    "mod",
    "month",
    "monthname",
    "multilinestring",
    "multipoint",
    "multipolygon",
    "name_const",
    "nth_value",
    "ntile",
    "nullif",
    "oct",
    "octet_length",
    "ord",
    "percent_rank",
    "period_add",
    "period_diff",
    "pi",
    "point",
    "polygon",
    "pow",
    "power",
    "ps_current_thread_id",
    "ps_thread_id",
    "quarter",
    "quote",
    "radians",
    "rand",
    "random_bytes",
    "rank",
    "regexp_instr",
    "regexp_like",
    "regexp_replace",
    "regexp_substr",
    "release_all_locks",
    "release_lock",
    "repeat",
    "replace",
    "reverse",
    "right",
    "roles_graphml",
    "round",
    "row_count",
    "row_number",
    "rpad",
    "rtrim",
    "schema",
    "sec_to_time",
    "second",
    "sha",
    "sha1",
    "sha2",
    "sign",
    "sin",
    "sleep",
    "soundex",
    "source_pos_wait",
    "space",
    "sqrt",
    "st_area",
    "st_asbinary",
    "st_asgeojson",
    "st_astext",
    "st_aswkb",
    "st_aswkt",
    "st_buffer",
    "st_buffer_strategy",
    "st_centroid",
    "st_contains",
    "st_convexhull",
    "st_crosses",
    "st_difference",
    "st_dimension",
    "st_disjoint",
    "st_distance",
    "st_distance_sphere",
    "st_endpoint",
    "st_envelope",
    "st_equals",
    "st_exteriorring",
    "st_frechetdistance",
    "st_geohash",
    "st_geomcollfromtext",
    "st_geomcollfromtxt",
    "st_geomcollfromwkb",
    "st_geometrycollectionfromtext",
    "st_geometrycollectionfromwkb",
    "st_geometryfromtext",
    "st_geometryfromwkb",
    "st_geometryn",
    "st_geometrytype",
    "st_geomfromgeojson",
    "st_geomfromtext",
    "st_geomfromwkb",
    "st_hausdorffdistance",
    "st_interiorringn",
    "st_intersection",
    "st_intersects",
    "st_isclosed",
    "st_isempty",
    "st_issimple",
    "st_isvalid",
    "st_latfromgeohash",
    "st_latitude",
    "st_length",
    "st_linefromtext",
    "st_linefromwkb",
    "st_lineinterpolatepoint",
    "st_lineinterpolatepoints",
    "st_linestringfromtext",
    "st_linestringfromwkb",
    "st_longfromgeohash",
    "st_longitude",
    "st_makeenvelope",
    "st_mlinefromtext",
    "st_mlinefromwkb",
    "st_mpointfromtext",
    "st_mpointfromwkb",
    "st_mpolyfromtext",
    "st_mpolyfromwkb",
    "st_multilinestringfromtext",
    "st_multilinestringfromwkb",
    "st_multipointfromtext",
    "st_multipointfromwkb",
    "st_multipolygonfromtext",
    "st_multipolygonfromwkb",
    "st_numgeometries",
    "st_numinteriorring",
    "st_numinteriorrings",
    "st_numpoints",
    "st_overlaps",
    "st_pointatdistance",
    "st_pointfromgeohash",
    "st_pointfromtext",
    "st_pointfromwkb",
    "st_pointn",
    "st_polyfromtext",
    "st_polyfromwkb",
    "st_polygonfromtext",
    "st_polygonfromwkb",
    "st_simplify",
    "st_srid",
    "st_startpoint",
    "st_swapxy",
    "st_symdifference",
    "st_touches",
    "st_transform",
    "st_union",
    "st_validate",
    "st_within",
    "st_x",
    "st_y",
    "statement_digest",
    "statement_digest_text",
    "str_to_date",
    "strcmp",
    "substring_index",
    "subtime",
    "tan",
    "time",
    "time_format",
    "time_to_sec",
    "timediff",
    "timestamp",
    "timestampadd",
    "timestampdiff",
    "to_base64",
    "to_days",
    "to_seconds",
    "truncate",
    "ucase",
    "uncompress",
    "uncompressed_length",
    "unhex",
    "unix_timestamp",
    "updatexml",
    "upper",
    "user",
    "utc_date",
    "utc_time",
    "utc_timestamp",
    "uuid",
    "uuid_short",
    "uuid_to_bin",
    "validate_password_strength",
    "values",
    "version",
    "wait_for_executed_gtid_set",
    "week",
    "weekday",
    "weekofyear",
    "weight_string",
    "year",
    "yearweek",
];

/// 바로 '(' 가 붙어야 내장 함수인 이름 (소문자, MySQL lex.h 의 SYM_FN 35개). 공백·주석을 끼우면 식별자로 읽어 이름이 같은 저장 함수를 부른다 (NOW ()).
/// IGNORE_SPACE 세션에서는 공백만 끼운 꼴도 내장 함수다 (주석을 끼우면 저장 함수)
const ADJACENT: [&str; 35] = [
    "adddate",
    "bit_and",
    "bit_or",
    "bit_xor",
    "cast",
    "count",
    "curdate",
    "curtime",
    "date_add",
    "date_sub",
    "extract",
    "group_concat",
    "json_arrayagg",
    "json_objectagg",
    "max",
    "mid",
    "min",
    "now",
    "position",
    "session_user",
    "st_collect",
    "std",
    "stddev",
    "stddev_pop",
    "stddev_samp",
    "subdate",
    "substr",
    "substring",
    "sum",
    "sysdate",
    "system_user",
    "trim",
    "var_pop",
    "var_samp",
    "variance",
];

pub static NATIVE_FUNCTIONS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| NATIVE.into_iter().collect());
pub static ADJACENT_NATIVE_FUNCTIONS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| ADJACENT.into_iter().collect());

/// MySQL 렉서가 건너뛰는 공백 (IGNORE_SPACE — 공백·탭·줄바꿈·CR·VT·FF. NBSP 는 이름의 글자로 읽는다): TS `/^[ \t\n\r\v\f]+$/`
fn is_mysql_whitespace(gap: &str) -> bool {
    !gap.is_empty()
        && gap
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C))
}

/// 따옴표·스키마 없이 쓴 이름 name 을 gap(이름 끝과 '(' 사이의 원문 — 공백·주석) 뒤의 '(' 로 부르면 MySQL 이 내장 함수를 부르는가 (아니면 이름이 같은 저장 함수를 부른다).
/// ignore_space: 세션 SQL_MODE 의 IGNORE_SPACE (모르면 None — 공백을 끼운 SYM_FN 이름도 저장 함수 호출로 본다, 보수적)
pub fn calls_native_function(name: &str, gap: &str, ignore_space: Option<bool>) -> bool {
    let lower = name.to_lowercase();
    if NATIVE_FUNCTIONS.contains(lower.as_str()) {
        return true;
    }
    if !ADJACENT_NATIVE_FUNCTIONS.contains(lower.as_str()) {
        return false;
    }
    gap.is_empty() || (ignore_space == Some(true) && is_mysql_whitespace(gap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_match_the_ts_tables() {
        assert_eq!(NATIVE_FUNCTIONS.len(), 356);
        assert_eq!(ADJACENT_NATIVE_FUNCTIONS.len(), 35);
        assert!(NATIVE_FUNCTIONS.is_disjoint(&ADJACENT_NATIVE_FUNCTIONS));
    }

    /// TS native-functions.test '내장 함수 이름 목록' 3개 (Task 14 에서 옮김)
    #[test]
    fn names_are_lowercase_and_lists_hold_expected_members() {
        let is_name = |name: &str| {
            let mut chars = name.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        for name in NATIVE_FUNCTIONS
            .iter()
            .chain(ADJACENT_NATIVE_FUNCTIONS.iter())
        {
            assert!(is_name(name), "{name}");
        }
        // 9회차까지 빠졌던 이름(JSON_LENGTH·POW·DAYOFMONTH …)과 키워드 문법 함수(CHAR·INSERT·VALUES …)도 든다
        for name in [
            "json_length",
            "pow",
            "dayofmonth",
            "sha",
            "st_aswkt",
            "char",
            "insert",
            "values",
            "default",
            "interval",
            "regexp_like",
            "json_table",
            "row_number",
        ] {
            assert!(NATIVE_FUNCTIONS.contains(name), "{name}");
        }
        for name in [
            "adddate",
            "mid",
            "position",
            "extract",
            "json_arrayagg",
            "st_collect",
            "session_user",
            "variance",
        ] {
            assert!(ADJACENT_NATIVE_FUNCTIONS.contains(name), "{name}");
        }
        // 연산자·시스템 뷰 전용 내부 함수·Enterprise 함수·8.4 에 없는 함수·없어진 함수는 들지 않는다
        for name in [
            "and",
            "in",
            "like",
            "regexp",
            "exists",
            "internal_auto_increment",
            "can_access_table",
            "asymmetric_encrypt",
            "wait_until_sql_thread_after_gtids",
            "password",
            "encode",
        ] {
            assert!(
                !NATIVE_FUNCTIONS.contains(name) && !ADJACENT_NATIVE_FUNCTIONS.contains(name),
                "{name}"
            );
        }
    }

    /// TS native-functions.test 'callsNativeFunction — 이름과 괄호 사이의 글(gap)과 IGNORE_SPACE' 표 그대로 (Task 14 에서 옮김)
    #[test]
    fn calls_native_function_matches_ts_table() {
        let cases: [(&str, &str, Option<bool>, bool); 17] = [
            ("CONCAT", "", Some(false), true),
            ("concat", " ", Some(false), true),
            ("Json_Length", "/* x */", Some(false), true),
            ("POW", "\n", None, true),
            ("NOW", "", Some(false), true),
            ("NOW", " ", Some(false), false),
            ("now", "/**/", Some(false), false),
            ("COUNT", "\t", Some(false), false),
            ("NOW", " ", Some(true), true),
            ("NOW", "\r\n\t\u{B}\u{C} ", Some(true), true),
            ("NOW", "/**/", Some(true), false),
            ("NOW", " -- x\n", Some(true), false),
            ("NOW", "\u{A0}", Some(true), false),
            ("NOW", " ", None, false),
            ("NOW", "", None, true),
            ("fn_one", "", Some(false), false),
            ("fn_one", "", Some(true), false),
        ];
        for (name, gap, ignore_space, expected) in cases {
            assert_eq!(
                calls_native_function(name, gap, ignore_space),
                expected,
                "{name} {gap:?} {ignore_space:?}"
            );
        }
    }

    #[test]
    fn native_names_ignore_the_gap_and_adjacent_names_need_no_gap() {
        assert!(calls_native_function("CONCAT", "", None));
        assert!(calls_native_function("concat", " /* x */ ", Some(false)));
        assert!(calls_native_function("NOW", "", None));
        assert!(!calls_native_function("now", " ", None));
        assert!(!calls_native_function("now", " ", Some(false)));
        assert!(calls_native_function(
            "now",
            " \t\n\r\u{B}\u{C}",
            Some(true)
        ));
        assert!(!calls_native_function("now", "/**/", Some(true)));
        assert!(!calls_native_function("now", "\u{A0}", Some(true))); // NBSP 는 이름의 글자다
        assert!(!calls_native_function("my_func", "", None));
        // 위험: toLowerCase 는 ſ 를 s 로 바꾸지 않는다
        assert!(!calls_native_function("ſum", "", None));
    }
}
