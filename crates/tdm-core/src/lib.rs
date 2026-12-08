//! Database Diff core (packages/core 의 Rust 판). 모듈은 TS 모듈과 1:1 로 맞춘다
#![forbid(unsafe_code)]

pub mod api;
pub mod apply;
pub mod canonical;
pub mod completeness;
pub mod ddl;
pub mod ddl_alter;
pub mod diff;
pub mod dms_mapping;
pub mod error;
pub mod js;
pub mod manual_review;
pub mod migration_flow;
pub mod model;
pub mod parse_dump;
pub mod rename_check;
pub mod suggest;
