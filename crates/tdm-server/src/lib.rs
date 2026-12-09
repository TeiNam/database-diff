//! Database Diff 서버. 0.1.x Node 서버(apps/server, 0.2 에서 지움)의 Rust 판이고, 모듈은 그 src 와 1:1 로 맞췄다.
//! 모듈·시험 문서의 `apps/server/…`·`*.ts` 는 옮겨 온 Node 파일이다 (git 이력에 있다)
#![forbid(unsafe_code)]

pub mod app;
pub mod auth;
pub mod blocking;
pub mod cli;
pub mod config;
pub mod db;
pub mod desktop;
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
