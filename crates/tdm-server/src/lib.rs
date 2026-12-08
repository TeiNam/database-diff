//! Database Diff 서버 (apps/server 의 Rust 판). 모듈은 apps/server/src 와 1:1 로 맞춘다
#![forbid(unsafe_code)]

pub mod app;
pub mod auth;
pub mod cli;
pub mod config;
pub mod db;
pub mod errors;
pub mod http;
pub mod json_body;
pub mod limits;
pub mod multipart;
pub mod repos;
pub mod routes;
pub mod schemas;
pub mod server;
pub mod services;
mod static_files;
pub mod time;
pub mod validate;
pub mod well_formed;

#[cfg(test)]
mod test_support;
