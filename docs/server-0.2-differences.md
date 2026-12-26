# 0.2 서버: 0.1.x Node 서버와 다른 점

0.2 에서 API 서버를 Node.js 서버(Fastify, `apps/server`)에서 Rust 서버(axum, `crates/tdm-server`)로 바꿨습니다. 기존 `tdm.db` 와 계정은 그대로 열립니다. 다음은 0.1.x 와 같습니다.

- 경로·메서드·상태 코드
- 오류 문구, 헤더 값, 쿠키 문자열
- DB 에 저장하는 값(바이트), 해시. 단 1.8 의 DMS 매핑 원문은 예외입니다
- `.tdm` 파일 형식

0.1.x 서버에서 뜬 골든 자료(`testdata/golden`)와 대조해 확인합니다(`crates/tdm-server/tests/golden.rs`·`golden_g4.rs`·`golden_g7.rs`).

아래는 0.1.x 와 다르게 동작하는 곳입니다. 1절은 운영자가 알아야 할 것입니다(요약은 [server.ko.md](server.ko.md#01x에서-올리기) 의 "0.1.x에서 올리기"). 2절부터는 보통 쓰임에서는 닿지 않는 가장자리입니다(응답 표기, 로그, 손상된 DB, 손으로 꾸민 파일).

## 1. 운영

### 1.1 인증 상태를 엄격하게 읽습니다 (fail closed)

앱이 쓰지 않는 값은 거부로 봅니다. 앱이 쓰는 값(`disabled` 0·1, `toISOString` 시각)으로는 생기지 않고, DB 를 손으로 고쳤을 때만 닿습니다.

- `users.disabled` 가 0 이 아니면 비활성입니다. 0.1.x 는 1 일 때만 비활성이었습니다.
- `sessions.expires_at` 은 24자 `toISOString` 형식(`2026-01-01T00:00:00.000Z`)만 읽습니다. 읽지 못하면 만료로 보고 그 세션을 지웁니다.
  - 0.1.x 는 `Date.parse` 가 읽는 다른 형식도 받았습니다. 그런 세션도 이제 지웁니다.
  - 0.1.x 에서 `Date.parse` 가 읽지 못한 값(NaN)은 영영 만료되지 않았습니다.

### 1.2 `TRUST_PROXY` 의 옛 IPv4 형식은 기동 실패입니다

IP·CIDR 목록을 표준 형식으로만 읽습니다. 0.1.x(ipaddr.js)가 받던 줄인 형식(`127.1`)이나 8진(`0177.0.0.1`)이 목록에 있으면 `invalid IP address: 127.1` 같은 문구를 내고 기동하지 않습니다. 점 네 개의 10진 형식으로 쓰세요.

### 1.3 연결 처리

| 상황 | 0.1.x | 0.2 |
|---|---|---|
| 요청 헤더를 제한 시간 안에 다 보내지 않음 | 408 JSON 을 쓰고 닫음 | 아무것도 쓰지 않고 닫음 |
| 헤더 제한 시간 | headersTimeout 60초(30초 점검 주기라 실제로는 60–90초)와 keep-alive 유휴 72초를 따로 잼 | 72초 하나가 둘을 함께 잼. 쉬던 keep-alive 연결은 쉰 때부터 72초 안에 다음 요청의 헤더를 끝내야 함 |
| 헤더가 16 KiB 를 넘음 (431) | JSON 본문 | 빈 본문 |
| 요청 줄·헤더 문법 오류 (400) | JSON 본문 | 빈 본문 |
| 헤더 줄이 2000 줄을 넘음 | 넘는 줄을 버리고 처리 | 431 |
| 요청 대상에 ASCII 밖 바이트 | 400 JSON | 400 빈 본문, 보안 헤더 없음 |
| llhttp 가 모르는 메서드 | 400 JSON | 404 JSON. PROPFIND 처럼 Fastify 가 아는 메서드는 둘 다 404 JSON |
| absolute-form 요청 대상(`GET http://host/api/x`)의 없는 `/api` 경로 | SPA `index.html` 200 | 404 JSON |
| 종료 중 들어온 요청 | 503 | 새 연결을 받지 않음. 처리 중인 요청은 끝냄 |
| `HOST=localhost` | 127.0.0.1 과 ::1 둘 다 엶 | 처음 풀린 주소 하나만 엶. 기본값 `127.0.0.1` 에는 영향 없음 |

종료(SIGTERM·SIGINT) 때 헤더를 보내다 멈춘 연결이 있으면 서버는 그 연결의 헤더 제한(72초)까지 기다립니다. Docker 는 stop 제한 시간(Docker Engine 기본 10초, Docker Desktop 29.10 실측 3초)이 지나면 SIGKILL 로 끝내므로, 그런 연결이 있으면 컨테이너가 강제 종료됩니다. 커밋된 데이터는 WAL 에 남아 다음 기동 때 복구됩니다.

- 실측(Docker Desktop 29.10.1, 멈춘 연결 하나): `docker stop` 3.2초 exit 137, `docker stop -t 10` 10.3초 exit 137, `docker stop -t 90` 71.2초 exit 0. 연결이 없으면 0.2초 exit 0. 강제 종료 뒤 다시 띄우면 같은 계정으로 로그인됩니다.

### 1.4 healthcheck

Docker 이미지의 `HEALTHCHECK`(`tdm-server healthcheck`)는 `PORT` 를 서버와 같은 규칙으로 읽습니다.

- 0.1.x 이미지의 헬스체크는 `PORT` 값을 URL 에 그대로 넣었습니다. 그래서 `" 80 "`·`0x50`·`8e1` 처럼 서버는 80 으로 읽는 값이면 서버는 떠 있는데 unhealthy 였습니다.
- 서버가 받지 않는 값(`abc`)이면 서버처럼 `PORT 값이 올바르지 않습니다: abc` 로 실패합니다.

### 1.5 create-admin

- 명령은 `tdm-server create-admin <username>` 입니다. 사용법 문구도 `사용법: tdm-server create-admin <username>` 입니다. 0.1.x 의 문구는 `사용법: npm run create-admin -w @tdm/server -- <username>` 였습니다.
  - Docker: `docker compose -f docker/compose.yaml exec -it app tdm-server create-admin admin`
  - 저장소 루트: `cargo run --release -p tdm-server -- create-admin admin`
- 비밀번호 프롬프트 중에 입력이 끝나면(EOF) `취소되었습니다` 를 내고 exit 1 입니다. 0.1.x 는 아무 말 없이 exit 0 으로 끝났습니다(관리자는 만들지 않음). 읽기 오류도 그 오류 문구를 내고 exit 1 입니다.
- Unix 계열(Linux·macOS)에서만 동작합니다. 그 밖의 운영체제에서는 비밀번호를 받지 않고 거부합니다(입력이 화면에 보이므로). 0.1.x 는 Windows 에서도 동작했습니다.
- 프롬프트 중에 밖에서 온 신호(`kill` 의 SIGTERM·SIGINT)로 끝나면 터미널이 raw 모드로 남습니다. `stty sane` 으로 되돌리세요. 0.1.x 는 되돌렸습니다. 키보드 Ctrl-C 는 입력으로 읽으므로 터미널을 되돌린 뒤 취소합니다.

### 1.6 저장소 루트에서 실행

0.1.x 는 서버를 `apps/server` 에서 실행했고, 0.2 는 저장소 루트에서 `cargo run -p tdm-server` 로 실행합니다. 기본값은 0.1.x 와 같은 상대 경로라 루트에서는 위치가 달라집니다.

- `DATA_DIR`(기본 `./data`): 0.2 이전의 로컬 설치는 데이터가 `apps/server/data` 에 있습니다. `DATA_DIR=apps/server/data` 로 지정하거나 폴더를 옮기세요.
- `WEB_DIST`(기본 `<cwd>/../web/dist`): 루트에서는 `WEB_DIST=apps/web/dist` 로 지정합니다.

Docker 이미지는 둘 다 지정하므로 영향이 없습니다(`/data`, `/app/apps/web/dist`).

### 1.7 백업 파일은 0600 으로 만듭니다

백업 파일에는 비밀번호·세션 해시가 들어 있어, unix 에서 `tdm-server backup` 은 소유자만 읽고 쓰는 0600 으로 파일을 만듭니다(0.1.x 는 umask 를 따라 보통 0644). 그 밖의 플랫폼은 그대로입니다.

### 1.8 0.1.x 가 저장한 DMS 매핑 원문 중 읽히지 않는 것이 있습니다

0.1.x 는 DMS 매핑 원문을 받은 그대로 저장했습니다. 0.2 의 파서는 다음 셋을 `DmsParseError` 로 거부합니다.

- 짝이 없는 서로게이트 이스케이프(예: `\ud800`). 0.1.x 는 파싱 결과에 남지 않는 키 안의 이런 이스케이프를 받았습니다.
- 128 단계를 넘는 중첩
- 범위를 벗어난 숫자

이런 원문이 저장돼 있으면 읽을 때 두 번 실패해 500 이 됩니다. 그 쌍의 diff(`GET /api/diff`)와 전환 흐름(`GET /api/migration-flow`)이 막히고, 로그에 level 50 으로 `JSON 형식이 아닙니다` 가 남습니다. `GET /api/migrations/:id/source` 는 그대로 200 입니다. 저장 데이터 손상은 로그를 남기고 닫는다는 같은 판단입니다(회귀 시험: `tests/migration_diff.rs`).

- 찾기: DB 에서 아래를 실행합니다.
  ```sql
  SELECT migration_id FROM migration_mapping_sources WHERE source GLOB '*\[uU][dD][89a-fA-F][0-9a-fA-F][0-9a-fA-F]*';
  ```
  제대로 짝이 맞는 이스케이프도 걸리므로 나온 행을 하나씩 확인하세요. 깊이와 큰 숫자는 GLOB 으로 찾을 수 없습니다. 실제 DMS 파일에는 들어 있지 않습니다.
- 고치기: `GET /api/migrations/:id/source` 로 원문을 받아 고친 뒤, 그 매핑을 지우고 다시 올립니다.

## 2. 응답 표기

- **수**: core 가 실수(f64)로 계산하는 값은 `3.0` 처럼 나갑니다. 값은 같고, 응답 JSON 의 수 표기·키 순서는 계약이 아닙니다. 골든 G2·G3 의 258건 중 5건이 그렇습니다.
  - 업로드 경고의 `warnings[].line`
  - ALTER 적용 실패(400) `details` 의 `line`·`index`
  - 전환 흐름(`/api/migration-flow`)의 개수 필드(`added`·`same`·`renamed` 등)

JavaScript 가 아닌 언어로 응답을 정수 타입에 읽는 클라이언트는 이 필드들을 실수로 읽으세요.

## 3. 로그

- 업로드 오류 로그의 `err.type` 은 늘 `"Error"` 입니다. 0.1.x 는 오류 생성자 이름을 썼고, node:sqlite 오류에는 `code`·`errcode`·`errstr` 도 붙였습니다. 필드 이름·level·msg 는 같습니다.
- 기동 때 저장 모델을 읽지 못한 버전을 stale 로 표시하는 경고(`버전 N 의 저장 모델을 읽지 못해 stale 로 표시합니다: …`)에서 콜론 뒤 원인 문구는 Rust(serde_json) 의 문구입니다. 0.1.x 는 V8 `JSON.parse` 문구였습니다.

## 4. 요청 검사

- 짝 없는 서로게이트(`\ud800`)가 있는 JSON 본문은 400 입니다. 모든 JSON 본문과, 텍스트나 `application/json` 으로 보낸 업로드 `meta` 필드에 같게 적용합니다. 0.1.x 와 다른 경우는 하나뿐입니다. 그 글자가 뒤에서 덮어쓰인 중복 키의 앞 값에만 있으면(`POST /api/databases` 에 `{"name":"\ud800","name":"ok"}`) 0.1.x 는 `JSON.parse` 결과 값만 검사해 받았고, 0.2 는 400 입니다. 웹 화면은 중복 키를 보내지 않습니다.
- 로그인 rate limit 키(`ip:소문자 사용자명`)는 사용자명이 64자(코드 포인트)를 넘으면 ip 만 씁니다. 그런 요청은 0.1.x 에서도 400 이었습니다. 달라진 점은 긴 사용자명으로 잘못 보낸 요청도 ip 단위로 1분에 5회까지만 받는다는 것입니다. 키 하나는 512바이트로 자릅니다.
- 비밀번호 scrypt 와 큰 본문 파싱의 동시 한도(4개, 1개)는 클라이언트가 연결을 끊어도 일이 끝날 때까지 유지합니다.

## 5. 손상된 DB

DB 파일이 깨졌거나 손으로 고친 경우에만 생깁니다. 앱이 저장한 값으로는 닿지 않습니다.

- 잘못된 UTF-8 원문: 버전 원문(`GET /api/versions/:id/source`)과 전환 매핑 원문을 읽으면 500 입니다. 0.1.x 는 깨진 바이트를 U+FFFD 로 바꿔 보냈습니다.
- 저장 모델의 객체 JSON 에 이름이나 종류가 없으면, 새 버전을 저장할 때 객체를 앞 리비전과 맞추는 키(`종류:이름`)에서 없는 값을 `""` 로 봅니다. 0.1.x(JavaScript)는 `"undefined"` 였습니다.
- `GET /api/versions/:id/alter-defaults` 는 저장 모델 전체를 읽으므로, 형이 맞지 않는 저장 모델이면 500 입니다. 0.1.x 는 `model.tables[].options` 만 읽어 200 이었습니다.

## 6. 손으로 꾸민 `.tdm` 파일 (가져오기)

이 도구가 내보낸 파일에서는 생기지 않습니다.

- 매핑 참조(`transfer_refs.payload`, 매핑 하나를 논리 키로 적은 JSON)의 텍스트 어디에든 짝 없는 서로게이트 escape 가 있으면 400 입니다. 모르는 키나 zod 가 버리는 키의 값도 포함합니다. 0.1.x 는 검사를 거친 뒤 남은 값만 봐서 받을(2xx) 수 있었습니다.
- TEXT 가 아닌 `model_json` 은 늘 `TAMPERED` 로 거부합니다(400). 0.1.x 는 `NOT_TDM` 이나 `TAMPERED` 였습니다(둘 다 400).
- 해시가 맞아도 `model_json` 이 객체 모델(표·뷰·루틴)로 풀리지 않으면(예: `null`) 400(`내보내기 파일(.tdm)이 아닙니다 (객체 모델로 읽을 수 없는 값이 있습니다)`)입니다. 0.1.x 는 받았고, 그 버전의 상세·비교가 뒤에 실패할 수 있었습니다.
- 매핑 참조에 든 매핑 원문이 DMS 매핑으로 풀리지 않으면(예: `{}`) 400(`내보내기 파일의 매핑 정보가 올바르지 않습니다`)입니다. 0.1.x 는 받았고, 그 쌍의 diff·전환 흐름이 뒤에 1.8 처럼 실패할 수 있었습니다.
- 스키마(`sqlite_schema` 의 DDL 원문)가 그 파일의 user_version 에서 이 도구가 내보내는 스키마와 다르면, 스키마의 식을 평가하거나 행을 읽기 전에 400(`내보내기 파일의 표 구조가 이 앱과 다릅니다`)입니다. 공백·주석·키워드 대소문자만 다른 것은 같게 보고, 파일 전용 표(`transfer_meta`·`transfer_refs`)와 SQLite 통계 표(`sqlite_stat1`·`sqlite_stat4`)도 봅니다. 0.1.x 는 마이그레이션 뒤 열·인덱스·외래 키만 비교해서, 더한 CHECK·생성 열·부분 인덱스 조건·식 인덱스는 그 식을 평가하다 난 오류로 거부하거나 받았고, STRICT 를 뺀 파일은 받아서 열의 타입과 다른 값을 그대로 넣었습니다.
- 위 검사는 SQLite 가 스키마를 읽기 전에 파일 바이트에서 합니다. 그래서 정상 내보내기와 모양이 다른 파일(예약 바이트, UTF-8 이 아닌 인코딩, 머리글의 페이지 수와 다른 파일 길이, auto_vacuum·incremental vacuum 을 켠 파일, `type` 이 소문자가 아닌 스키마 행, 페이지 고리, 표마다 4096 행이나 16 MiB 를 넘는 통계 표, 512 행이나 SQL 256 KiB 를 넘는 스키마)도 같은 400 입니다. 0.1.x 는 SQLite 가 읽어 주면 받았고, 아니면 `내보내기 파일이 손상되었습니다` 나 `내보내기 파일(.tdm)이 아닙니다 (…)` 였습니다(둘 다 400).

## 7. 내보내기·가져오기의 그 밖

- 가져오기가 쓴 임시 폴더를 지우지 못해도 무시하고 응답합니다. 0.1.x 는 없는 경로 말고는 500 이었습니다. 남은 폴더는 서버 README 의 "남은 임시 디렉터리" 를 따라 지우세요.
- 내보내기 파일 이름의 시각(`-YYYYMMDD-HHmm.tdm`)은 SQLite `localtime`(시스템 시간대)으로 적습니다. 0.1.x 의 `Date` 로컬 시각과 같은 시스템이면 같습니다.

## 8. 생기지 않는 갈래

- 역방향 비교에서 정방향 diff 가 적용한 rename 을 모을 때(`appliedRenameKeys`), 옛 이름이 없는 rename 은 키에 `""` 를 씁니다. 0.1.x 는 `"undefined"` 였습니다. core 는 rename 에 늘 옛 이름을 채우므로 생기지 않습니다.
