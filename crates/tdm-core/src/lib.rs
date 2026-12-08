//! Database Diff core (packages/core 의 Rust 판). 모듈은 TS 모듈과 1:1 로 맞춘다
#![forbid(unsafe_code)]

pub mod api;
pub mod apply;
pub mod auto_name;
pub mod canonical;
pub mod charset_ddl;
pub mod comment_scan;
pub mod comment_text;
pub mod completeness;
pub mod convert_keys;
pub mod cursor;
pub mod ddl;
pub mod ddl_alter;
pub mod delimiter_search;
pub mod diff;
pub mod dms_mapping;
pub mod error;
pub mod fk_retype;
pub mod js;
pub mod lexer;
pub mod manual_review;
pub mod migration_flow;
pub mod model;
pub mod normalize;
pub mod parse_dump;
pub mod partial_fill;
pub mod partition_ddl;
pub mod partition_values;
pub mod print;
pub mod rename_check;
pub mod routine_body;
pub mod routine_defaults;
pub mod sql_safety;
pub mod suggest;
