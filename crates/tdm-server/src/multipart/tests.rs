//! multipart 읽기: 파트 순서, 프레임 경계에 걸친 boundary, 빈 본문, 한도, 끝나지 않은 본문
use std::collections::VecDeque;
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{HeaderMap, HeaderValue};
use http_body::Frame;

use super::*;

/// 조각을 프레임 하나씩 내는 본문 (청크 경계 시험)
struct Chunks(VecDeque<Vec<u8>>);

impl HttpBody for Chunks {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(
            self.0
                .pop_front()
                .map(|chunk| Ok(Frame::data(Bytes::from(chunk)))),
        )
    }
}

const SIMPLE: &[u8] = b"--XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nhello\r\n--XB\r\nContent-Disposition: form-data; name=\"f\"; filename=\"dir/y.sql\"\r\nContent-Type: application/sql\r\n\r\nSELECT 1;\r\n--XB--\r\n";

fn headers(content_type: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers
}

fn form(chunks: Vec<Vec<u8>>, limits: MultipartLimits) -> Multipart {
    let body = Body::new(Chunks(chunks.into()));
    Multipart::new(&headers("multipart/form-data; boundary=XB"), body, limits).expect("boundary")
}

/// 필드 `a=hello` 다음 파일 `y.sql` 이 오고 끝난다
async fn assert_simple_form(mut parts: Multipart) {
    let Some(Part::Field(field)) = parts.next_part().await.expect("필드") else {
        panic!("필드가 아닙니다");
    };
    assert_eq!(field.name.as_deref(), Some("a"));
    assert!(matches!(&field.value, FieldValue::Text(text) if text == "hello"));
    let Some(Part::File(file)) = parts.next_part().await.expect("파일") else {
        panic!("파일이 아닙니다");
    };
    assert_eq!(file.filename.as_deref(), Some("y.sql"));
    assert_eq!(file.mimetype, "application/sql");
    assert_eq!(parts.file_to_vec().await.expect("데이터"), b"SELECT 1;");
    assert!(parts.next_part().await.expect("끝").is_none());
}

#[tokio::test]
async fn reads_fields_and_files_in_order() {
    assert_simple_form(form(vec![SIMPLE.to_vec()], MultipartLimits::DEFAULT)).await;
}

/// boundary·헤더 끝이 프레임 사이에 걸쳐도 같게 읽는다
#[tokio::test]
async fn boundary_split_across_frames() {
    for size in [1, 2, 3, 7] {
        let chunks = SIMPLE.chunks(size).map(<[u8]>::to_vec).collect();
        assert_simple_form(form(chunks, MultipartLimits::DEFAULT)).await;
    }
}

/// 빈 본문은 빈 폼이다
#[tokio::test]
async fn empty_body_is_an_empty_form() {
    let mut parts = form(Vec::new(), MultipartLimits::DEFAULT);
    assert!(parts.next_part().await.expect("빈 폼").is_none());
}

/// boundary 가 없으면 busboy 가 던지는 500 이다
#[test]
fn missing_boundary_is_500() {
    let err = Multipart::new(
        &headers("multipart/form-data"),
        Body::empty(),
        MultipartLimits::DEFAULT,
    )
    .err()
    .expect("오류");
    assert_eq!(err, MultipartError::BoundaryNotFound);
    assert_eq!(err.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(err.code(), None);
}

/// fileSize 를 넘은 파일은 읽으면 413 이고, 읽지 않고 넘겨도 끝에서 413 이다
#[tokio::test]
async fn oversized_file_is_413() {
    let limits = MultipartLimits {
        file_size: 4,
        ..MultipartLimits::DEFAULT
    };
    let mut read = form(vec![SIMPLE.to_vec()], limits);
    read.next_part().await.expect("필드");
    read.next_part().await.expect("파일");
    assert_eq!(read.file_to_vec().await, Err(MultipartError::FileTooLarge));
    assert!(read.file_truncated());
    let mut skipped = form(vec![SIMPLE.to_vec()], limits);
    skipped.next_part().await.expect("필드");
    skipped.next_part().await.expect("파일");
    assert_eq!(
        skipped.next_part().await.err(),
        Some(MultipartError::FileTooLarge)
    );
}

/// 끝 boundary 전에 본문이 끝나면 500 이다
#[tokio::test]
async fn unexpected_end_is_500() {
    let cut = b"--XB\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nhel".to_vec();
    let mut parts = form(vec![cut], MultipartLimits::DEFAULT);
    let err = parts.next_part().await.expect_err("오류");
    assert_eq!(err, MultipartError::UnexpectedEnd);
    assert_eq!(err.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

/// boundary 검색: 첫 자리, 없으면 None, 빈 needle 은 0 (windows().position() 판과 같다)
#[test]
fn find_returns_the_first_position() {
    assert_eq!(find(b"a\r\n--XB\r\n--XB", b"\r\n--XB"), Some(1));
    assert_eq!(find(b"abc", b"\r\n--XB"), None);
    assert_eq!(find(b"", b"x"), None);
    assert_eq!(find(b"abc", b""), Some(0));
}
