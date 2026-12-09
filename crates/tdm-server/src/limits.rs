//! 업로드·본문 크기 제한 (limits.ts)과 연결 제한 (Node http 서버 기본값). HTTP 셸과 라우트가 함께 쓴다
use std::time::Duration;

const MIB: usize = 1024 * 1024;

/// 요청 헤더를 다 받기까지와 쉬는 keep-alive 연결의 한도. hyper 는 둘을 한 값으로 잰다: Node keepAliveTimeout 72초(Fastify 값)와 같고, 헤더를 끝내지 않는 연결은 Node 실측 60–90초 안에서 닫힌다
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(72);
/// 요청 줄과 헤더를 합친 바이트 수 (Node `--max-http-header-size` 기본 16 KiB). 넘으면 431 이다
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// 헤더 줄 수 (Node `maxHeadersCount` 2000). Node 는 넘는 줄을 버리고 hyper 는 431 이다
pub const MAX_HEADERS: usize = 2000;

/// 업로드 파일 하나의 한도 (multipart fileSize, app.ts:69)
pub const MAX_UPLOAD_BYTES: u64 = 20 * 1024 * 1024;
/// 한 번에 올릴 수 있는 파일 수 (multipart files, app.ts:69)
pub const MAX_UPLOAD_FILES: usize = 20;
/// 기본 본문 한도 (Fastify bodyLimit)
pub const JSON_BODY_LIMIT: usize = MIB;
/// 업로드 라우트의 본문 한도. multipart 본문에는 걸리지 않고, JSON 처럼 읽는 본문에만 걸린다
pub const UPLOAD_BODY_LIMIT: usize = MAX_UPLOAD_BYTES as usize * MAX_UPLOAD_FILES + MIB;
/// 전환 매핑은 JSON 본문에 원문을 문자열로 담는다. 따옴표 이스케이프로 늘어나는 만큼 여유를 둔다
pub const MIGRATION_BODY_LIMIT: usize = MAX_UPLOAD_BYTES as usize * 2;
/// ALTER 적용 스크립트 (JSON 문자열)
pub const MAX_ALTER_SCRIPT: usize = 1_000_000;
/// ALTER 본문 한도. 이스케이프로 늘어나는 만큼 여유를 둔다
pub const ALTER_BODY_LIMIT: usize = 4 * MIB;
/// Database 가져오기(.tdm) 파일: 파일 하나를 임시 파일로 흘려 받는다
pub const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;

/// multipart 한도 (busboy limits). 값이 없는 항목은 busboy 기본값이다 (무한은 `usize::MAX`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultipartLimits {
    /// 파일 하나의 바이트 수. 넘으면 잘라 내고 `truncated` 로 표시한다
    pub file_size: u64,
    pub files: usize,
    pub fields: usize,
    /// 파트 수 (@fastify/multipart 기본 1000)
    pub parts: usize,
    /// 필드 값 바이트 수 (busboy 기본 1 MiB). 넘으면 잘라 낸다
    pub field_size: usize,
    /// 파트 헤더 줄 수 (busboy 기본 2000)
    pub header_pairs: usize,
    /// 파트 헤더 바이트 수 (busboy 기본 80 KiB)
    pub header_size: usize,
}

impl MultipartLimits {
    /// app.ts 의 multipart 등록 값 `{fileSize: MAX_UPLOAD_BYTES, files: MAX_UPLOAD_FILES}` 과 플러그인·busboy 기본값
    pub const DEFAULT: MultipartLimits = MultipartLimits {
        file_size: MAX_UPLOAD_BYTES,
        files: MAX_UPLOAD_FILES,
        fields: usize::MAX,
        parts: 1000,
        field_size: MIB,
        header_pairs: 2000,
        header_size: 80 * 1024,
    };
}
