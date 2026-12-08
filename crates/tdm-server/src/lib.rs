//! Database Diff 서버 (apps/server 의 Rust 판). 모듈은 apps/server/src 와 1:1 로 맞춘다
#![forbid(unsafe_code)]

pub mod auth;
pub mod cli;
pub mod config;
pub mod db;
pub mod errors;
pub mod json_body;
pub mod schemas;
pub mod server;
pub mod services;
pub mod validate;
pub mod well_formed;

#[cfg(test)]
mod test_support;
