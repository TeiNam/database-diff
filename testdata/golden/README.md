# 골든 호환 자료 (Node 서버 → Rust 서버)

2단계에서 Node 서버(`apps/server`)를 Rust 서버로 옮겼다(0.2). 이 폴더는 Node 서버를 지우기 전에 Node 서버에서 뜬 기준 자료다. Rust 서버가 같은 동작을 하는지 이 자료와 비교한다. 무엇을 어떻게 판정하는지는 정찰(`.superpowers/sdd/rust-port-recon/server-api.md`) §9.2 의 G1–G8 표를 따른다.

- 손으로 고치지 않는다. Node 서버(0.1.x)를 지우기 전에 그 서버에서 뜬 자료라 이제는 다시 만들 수 없는 고정 기준 자료다. 생성 스크립트(`scripts/golden-capture.mjs`)는 0.2 에서 Node 서버와 함께 지웠다(git 이력에 있다). 아래 "생성 스크립트" 는 그 스크립트다.
- Rust 쪽 대조는 `crates/tdm-server/tests/golden.rs`(G1·G2·G3·G8), `golden_g4.rs`, `golden_g7.rs` 이고, 기록을 다시 보내는 재생기는 `tests/golden/replay.rs` 다.
- 계약은 `docs/superpowers/plans/2026-12-08-rust-server.md` 의 공통 규칙이다.
  - 같아야 하는 것: 상태 코드, 오류 문구, 헤더 값, 쿠키 문자열, DB 에 저장되는 바이트, 해시, `.tdm` 형식
  - 응답 JSON 은 값만 같으면 된다. 키 순서와 숫자 표기는 계약이 아니다.

## 파일

| 자료 | 파일 | 바이트 | 내용 |
|---|---|---|---|
| G1 | `g1-tdm.sqlite` | 577,536 | G3 요청으로 만든 DB 를 `backup` CLI(VACUUM INTO)로 뜬 스냅샷. 확장자가 `.db` 가 아닌 것은 `.gitignore` 의 `*.db` 때문이다 |
| G2·G8 | `g2-read.json` | 705,255 | G1 사본으로 띄운 서버의 읽기 응답 165건. 맨 앞 3건이 G1 계정 로그인(G8)이다 |
| G3 | `g3-write.json` | 112,880 | 빈 DB 에서 G1 을 만든 변경 요청 93건. 실패 요청도 담았다 |
| G4 | `g4-single.tdm` | 213,041 | G1 상태에서 Database 하나(`고객/A:1 🚀`)를 내보낸 파일 |
| G4 | `g4-multi.tdm` | 221,233 | Database 둘(`고객/A:1 🚀`, `newapp`)을 내보낸 파일. DMS 매핑과 수동 rename 이 둘을 잇는다 |
| G4 | `g4-transfer.json` | 59,398 | 내보내기·가져오기 기록 37건 |
| G6 | `g6-kat.json` | 16,113 | 정찰 §4 의 KAT 입력과 출력 |
| G7 | `g7-headers.json` | 70,952 | 두 쿠키 모드의 응답 헤더 원문, 쿠키 문자열, rate limit. 62건 |

이 README 를 빼면 1,976,408 바이트다. G5(Rust 가 만든 `.tdm` → Node)는 Task 13 에서 확인한다.

## 만든 방법 (기록)

- 생성 스크립트는 Node 서버를 띄워 요청을 보내고 응답을 기록했다. 10–15초 걸렸다.
- JSON 다섯 개(g2·g3·g4-transfer·g6·g7)는 다시 떠도 바이트가 같았다. rate limit 키마다 요청이 60초 창 안에 끝났기 때문이다(`x-ratelimit-remaining`).
- `g1-tdm.sqlite` 와 `.tdm` 두 개는 시각·uid·salt·IV 가 실행마다 달라 바이트가 바뀐다. 세 파일은 같은 실행에서 나온 것끼리 uid 가 맞는다.

스크립트는 다음 경우에 멈췄다(자체 검사):
- 요청의 상태 코드가 기대와 다를 때
- 정찰 §4 의 값이 재현되지 않을 때
- G1 으로 기동해 읽은 뒤 표 내용이 바뀌었을 때(backfill no-op 검사, sessions 표는 뺀다)
- §1.1 의 라우트에 성공 기록이 없거나, G2 에 대표 오류가 빠졌을 때
- 가리기 전의 `Date` 형식이 다르거나, rate limit 헤더가 아래 "가린 값" 의 불변식과 어긋날 때

### 서버를 띄운 방법

- 실행 명령은 `node --import tsx src/server.ts`(cwd `apps/server`)였다.
  - `HOST=127.0.0.1` 로만 띄운다.
  - 포트는 빈 포트를 고르고 8000 은 피한다.
- 환경변수는 `PATH`, `TMPDIR`, `HOST`, `PORT`, `DATA_DIR`, `WEB_DIST` 만 넘긴다. 사용자 환경변수는 넘기지 않는다.
  - insecure 모드만 `COOKIE_SECURE=false` 를 더한다.
  - secure 모드는 기본값(변수 없음)이다.
  - G2·G3·G4 는 insecure 서버에서 만들었다.
- `DATA_DIR`·`TMPDIR`·`WEB_DIST` 는 OS 임시 폴더의 `tdm-golden-*` 아래에 만든다. 끝나면 실패했더라도 서버를 끄고 지운다.
- `WEB_DIST` 는 스크립트가 만든 정적 파일 여섯 개다(`index.html`, `assets/app.{js,css}`, `assets/icon.svg`, `assets/font.{woff,woff2}`). mtime 을 2026-01-01T00:00:00Z 로 고정해서 ETag(`W/"e7-19b76daa800"` 등)와 Last-Modified 가 실행마다 같다.
- 첫 admin 은 HTTP 로 만들 수 없다. 그래서 서버를 띄우기 전에 `create-admin` CLI 와 같은 함수(`createAdmin`)를 부른다. 나머지는 모두 공개 HTTP API 로 만든다.
- 요청은 node:http 로 보낸다.
  - 요청마다 연결을 새로 연다. `Connection: keep-alive` 는 보내지만 소켓을 다시 쓰지 않는다.
  - `Host`·`Connection`·`Content-Length` 는 node:http 와 스크립트가 붙이고, 기록에는 남기지 않는다.

순서:
1. 서버 A(빈 DB + admin)
   - G3 을 보낸다.
   - `backup` 으로 G1 을 뜬다.
   - G4 내보내기를 한다.
   - 같은 서버에 가져오기 미리보기와 실패 요청을 보낸다(G4 `importOnG1`). 적용되는 요청은 없다.
2. 서버 B(G1 사본)
   - G8 로그인과 G2 를 보낸다.
   - 서버를 끈 뒤 표 내용이 G1 과 같은지 본다.
3. 서버 C(빈 DB + admin): G4 `importOnEmpty`. 가져오기를 적용하고, 그 뒤 읽기 응답을 남긴다.
4. 서버 secure·insecure(각각 빈 DB + admin): G7. rate limit 은 insecure 서버에서만 본다.
5. G6 KAT 는 서버 없이 스크립트 안에서 계산한다(node:crypto, 서버 함수).

## 판 정보

| 항목 | 판 |
|---|---|
| 바탕 커밋 | `658842d`(feat/rust-server) |
| 만든 때·환경 | 2026-12-09, macOS 27.2.1 arm64, 시간대 KST(+09:00). 내보내기 파일 이름의 로컬 시각은 가렸다 |
| Node | 26.14.0 |
| SQLite(node:sqlite) | 3.54.1 |
| fastify | 5.12.5 |
| zod | 4.6.6 |
| @fastify/cookie | 11.1.2 |
| @fastify/helmet | 13.1.2 |
| @fastify/multipart | 10.1.2 |
| @fastify/rate-limit | 11.2.1 |
| @fastify/static | 10.1.5 |
| tsx | 4.23.15 |

## 계정과 암호 (테스트 전용)

| 사용자명 | 비밀번호 | 역할 | id |
|---|---|---|---|
| admin | `golden-admin-1` | admin | 1(`createAdmin` 으로 만듦) |
| dba | `golden-dba-1` | dba | 2 |
| viewer | `golden-viewer-1` | viewer | 3 |

- `.tdm` 내보내기 암호는 `Golden-Pass#2026` 이다.
- G6 의 `.tdm` KAT 암호는 정찰 §4.5 와 같은 `Kat-Vector#2026` 이다.
- 실제 비밀은 없다.

## 기록 형식

- `g2-read.json`·`g3-write.json` 은 레코드 배열이다.
- `g4-transfer.json` 은 `{exports, importOnG1, importOnEmpty}`, `g7-headers.json` 은 `{secure, insecure, rateLimit}` 객체다.
- 한 줄에 레코드 하나이고, 배열 순서가 보낸 순서다. 뒤 요청이 앞 요청이 만든 상태(id, 세션, rate limit 횟수)에 기대므로 같은 순서로 다시 보내야 한다.

```text
{"label":"…","route":13,"request":{"method":"POST","path":"/api/uploads","as":"dba","headers":{…},"body":{…}},"status":200,"headers":{…},"body":{…}}
```

| 필드 | 뜻 |
|---|---|
| `label` | 한국어 설명. Rust 결과와 짝을 지을 때 쓴다 |
| `route` | 정찰 §1.1 의 라우트 번호. `%XX` 를 디코딩해 맞추고, HEAD 는 GET 으로 본다. API 라우트가 아니면(없는 경로, SPA 폴백, 정적 파일) `null` |
| `request.as` | 세션 쿠키를 보낸 역할. 없으면 쿠키 없이 보냈다 |
| `request.headers` | 스크립트가 넣은 헤더만 있다: `cookie`, 변경 메서드의 `x-requested-with: tdm`, `content-type`, 그 밖에 요청마다 넣은 것 |
| `request.body` | JSON 요청은 그 값, 문자열 본문은 그 문자열, multipart 는 `{multipart: [파트…]}` |
| `status` | 상태 코드 |
| `headers` | G2·G3·G4 에만 있다. 아래 관련 헤더만 담고, 이름은 소문자, `set-cookie` 는 배열이다 |
| `rawHeaders` | G7 에만 있다. 응답 헤더 전부를 `[이름, 값]` 쌍으로, 받은 순서와 대소문자 그대로 담는다 |
| `body` | 아래 규칙으로 읽은 응답 본문 |
| `session` | 로그인 기록에만 있다. 그 뒤 `request.as` 가 이 역할인 요청은 이 응답의 쿠키를 보냈다 |

- 관련 헤더: `content-type`, `content-disposition`, `connection`, `set-cookie`, `x-ratelimit-limit`, `x-ratelimit-remaining`, `x-ratelimit-reset`, `retry-after`
- 보안 헤더 묶음, ETag 등 나머지 헤더는 G7 에만 있다.

multipart 파트:
- 필드는 `{name, value}` 다.
- 파일은 `{name, filename, 내용}` 이다.
  - 내용은 `source`(저장소 경로), `golden`(이 폴더의 파일), `text`(UTF-8), `hex` 중 하나다.
  - `bom: true` 면 내용 앞에 `EF BB BF` 를 붙였다.
- 보낸 바이트의 모양:
  - boundary 는 `----tdmgolden` 이다.
  - 파트마다 `--boundary\r\nContent-Disposition: form-data; name="…"` 로 시작한다.
  - 파일 파트는 여기에 `; filename="…"` 와 `\r\nContent-Type: application/octet-stream` 이 붙는다.
  - 그 뒤 `\r\n\r\n` + 내용 + `\r\n` 이고, 끝은 `--boundary--\r\n` 이다.

응답 본문:
- 빈 본문은 `null` 이다.
- `application/json` 이고 `content-disposition` 이 없으면 JSON 값이다.
- `text/*`, `charset=` 가 있는 타입, `image/svg+xml` 은 문자열이다. 다운로드 원문도 여기에 든다.
- 그 밖의 바이너리는 `{bytes: 길이}` 다. 내보내기 응답은 `{golden: 파일 이름, bytes: 길이}` 이고, 받은 바이트가 그 `.tdm` 파일이다.

## 가린 값

실행마다 바뀌는 값만 가렸다. 가리기는 모든 문자열(객체 키 포함)과 헤더 값에 적용했다. G6 은 입력이 고정이라 가리지 않았다.

| 값 | 기록 | 나오는 곳 |
|---|---|---|
| G1 의 `databases.uid`(32자 16진) | `<UID:이름>` | 가져오기 보고서, `choices` 키. 실제 값은 `g1-tdm.sqlite` 의 `databases` 표에 있다 |
| `tdm_session=` + base64url 43자 | `tdm_session=<TOKEN>` | 요청 `cookie`, 응답 `set-cookie` |
| ISO 시각 `YYYY-MM-DDTHH:MM:SS.sssZ` | `<ISO>` | 본문의 `createdAt`·`uploadedAt` 등 |
| 내보내기 파일 이름의 `-YYYYMMDD-HHmm.tdm`(서버 로컬 시각) | `-<YYYYMMDD-HHmm>.tdm` | `content-disposition` |
| 문자열 전체가 `req-` + 36진수 | `<REQ_ID>` | 500 응답의 `requestId` |
| `Date` 헤더 | `<DATE>` | 가리기 전에 IMF-fixdate 형식인지 확인했다 |
| `x-ratelimit-reset`, `retry-after` | `<RESET>` | 가리기 전에 아래 불변식을 확인했다. G7 `rateLimit` 의 첫 기록(키의 첫 요청)의 `x-ratelimit-reset` 만 `60` 그대로 남겼다 |

rate limit 헤더의 불변식(@fastify/rate-limit 11.2.1 LocalStore, 키마다 고정 창):
- 창은 키의 첫 요청에서 시작해 60초다. 429 가 와도 창이 늘어나지 않는다.
- 키의 첫 요청: `x-ratelimit-reset` 은 정확히 `60` 이다(창 길이).
- 그 뒤 요청: `x-ratelimit-reset` = ceil(창에 남은 ms / 1000) 이라 1..60 의 정수다.
- 429: `retry-after` 는 같은 응답의 `x-ratelimit-reset` 과 같다. 상수 60 이 아니다. 창 중간의 429 는 남은 초(예: 30)를 보낸다.
- 첫 요청 말고는 값이 실행 속도에 따라 달라서(창 시작 1초 뒤면 59) 가렸다. Rust 응답도 가리기 전에 같은 불변식으로 확인한다.

가리지 않은 것:
- 정수 id(사용자, Database, Schema, 버전, 객체, 매핑). 표가 `INTEGER PRIMARY KEY` 라서 SQLite 가 rowid 를 정한다. 빈 DB 에 같은 요청을 같은 순서로 보내면 같은 id 가 나온다. 여러 번 만들어 같은 것을 확인했다. Rust 도 같은 순서로 다시 보내면 같은 id 가 나와야 한다.
- `content-length`(G7). 고정 문구와 정적 파일에서는 값이 같아야 한다. JSON 본문은 키 순서와 숫자 표기가 계약이 아니므로 길이도 비교 대상이 아니다.
- ETag, Last-Modified. WEB_DIST 의 mtime 을 고정했다.
- `x-ratelimit-remaining`. 키마다 첫 요청부터 60초 고정 창이고, G3 는 2초 안에 끝난다.

## 비교하는 법

- Rust 응답에도 위 가리기를 똑같이 적용한 뒤 비교한다.
- 본문은 JSON 값으로 비교한다. 문자열 본문(원문 다운로드)은 바이트로 비교한다.
- G2·G3·G4 의 헤더는 관련 헤더의 값을 비교한다.
- G7 의 헤더는 이름(대소문자 무시)마다 값을 비교한다. 순서와 이름 대소문자도 Node 가 보낸 그대로 남겼다. 이것까지 맞출지는 비교하는 Task 가 정한다.

다시 보내는 법:
- 어느 DB 에서 시작하는가
  - G3, G4 `importOnEmpty`, G7 은 빈 DB 에서 시작한다. create-admin 으로 admin(`golden-admin-1`)을 만든 뒤 레코드 순서대로 보낸다.
  - G2 와 G4 `exports`·`importOnG1` 은 `g1-tdm.sqlite` 의 사본으로 띄운다. 원본은 열지 않는다. Node 서버는 연 DB 를 WAL 로 바꾸고 세션 행을 더한다.
  - `exports`·`importOnG1` 에는 로그인 기록이 없다(서버 A 의 G3 세션을 썼다). 먼저 dba·viewer 로 로그인한다.
  - 내보내기 응답의 `bytes` 는 Node 가 만든 파일의 크기다. `.tdm` 의 호환은 G4(Node 파일을 Rust 가 읽기)와 G5(Rust 파일을 Node 가 읽기)로 본다.
- 요청 본문의 가린 값은 같은 실행에서 받은 실제 값으로 바꿔 보낸다.
  - `<TOKEN>`: `session` 이 붙은 로그인 응답의 쿠키(`request.as` 참고)
  - G3 ALTER 저장의 `expectedBase`(그 안의 `uploadedAt` 이 `<ISO>`)
    - 기본은 `ALTER 미리보기` 응답의 `base` 다.
    - `ALTER 저장 — 더 새 버전 있음 409` 는 `ALTER 미리보기 — 옛 기준 버전` 응답의 `base` 다.
    - `ALTER 저장 — 지문 다름 409` 는 `base` 에서 `modelHash` 만 `0` 64개로 바꾼 것이다.
  - G4 `importOnG1` 의 `choices` 키 `<UID:이름>`: G1 에서 그 이름인 Database 의 uid
- G7 의 세션 연장과 만료는 DB 를 직접 고쳐 만들었다.
  - 연장: 로그인 뒤 `UPDATE sessions SET expires_at = <지금+1시간>` 을 한다. 그 뒤 `/api/auth/me` 는 200 이고 Set-Cookie 가 없다. DB 의 만료만 12시간 뒤로 늘어난다.
  - 만료: 다시 로그인한 뒤 만료를 `<지금-1초>` 로 바꾼다. 그 뒤 요청은 401 이고 그 행이 지워진다.

## G1 내용

`PRAGMA user_version` 10, `journal_mode` delete(VACUUM INTO 결과), `application_id` 0, 표 16개다.

| Database(id) | Schema(id) | 버전(id) |
|---|---|---|
| `고객/A:1 🚀`(1). 설명 `DMS As-Is`. 만들 때 앞뒤 공백은 trim 됐다 | legacy(3) | v1(4) DMS `as-is.sql` |
| sample-app(2) | sample-app(1) | v1(1) td-export 0.1.15 SQL(note `0.1.15 SQL`), v2(2) 같은 덤프의 MD(note `''`) |
| shop(3) | shop(2) | v1(3) td-export 0.1.52 `shop.sql`(루틴·뷰), v2(9) ALTER 저장(`alter-1.sql`, note `ALTER 저장`, derivation 있음) |
| newapp(4) | newapp(4) | v1(5) DMS `to-be.sql`. 앞에 BOM 을 붙여 올렸다 |
| rt(5) | rt(5) | v1(6) 루틴 덤프(함수 `Calc_Tax`), v3(8) 함수 `CALC_TAX` + 표 하나 더. v2(7, 함수 이름 대소문자만 바꾼 판)는 지워서 번호가 빈다 |

- 사용자는 위 표의 3명이다. 세션 행 4개가 남아 있지만 토큰은 기록하지 않았다. 만료 시각은 만든 때부터 12시간 뒤다.
- DMS 매핑: legacy → newapp 리비전 1(note `1차`, 규칙 19개). 원문은 `packages/core/test/fixtures/dms/mapping.json` 이다. 리비전 2 는 올린 뒤 지웠다.
- 수동 rename: legacy v1 → newapp v1 에 `column promotion.reg_dt → registered_at` 가 있다.
- ALTER 저장이 만든 rename: shop v1 → v2 에 `column order_audit.at → logged_at` 가 있다.
- links 는 `[[1, 4]]` 다.
- 만들고 지운 것:
  - Database `임시 DB`
  - Schema `shop_tmp`(shop Database 아래)와 그 버전
- BOM 만 다른 shop 원문은 duplicate 판정을 받아 저장되지 않았다.

## 담은 요청 (정찰 §1.1 대비)

| # | 라우트 | G2 | G3 | G4 |
|---|---|---|---|---|
| 1 | POST /api/auth/login | 3 | 9 | 1 |
| 2 | POST /api/auth/logout | 0 | 3 | 0 |
| 3 | GET /api/auth/me | 4 | 2 | 0 |
| 4 | GET /api/users(/) | 4 | 0 | 1 |
| 5 | POST /api/users(/) | 0 | 5 | 0 |
| 6 | PATCH /api/users/:id | 0 | 9 | 0 |
| 7 | GET /api/tree | 4 | 1 | 1 |
| 8 | GET /api/schemas/:id | 13 | 0 | 0 |
| 9 | DELETE /api/schemas/:id | 0 | 4 | 0 |
| 10 | POST /api/databases | 5 | 7 | 0 |
| 11 | PATCH /api/databases/:id | 1 | 3 | 0 |
| 12 | DELETE /api/databases/:id | 0 | 2 | 0 |
| 13 | POST /api/uploads(/) | 0 | 14 | 0 |
| 14 | GET /api/schemas/:id/versions | 6 | 0 | 2 |
| 15 | GET /api/versions/:id | 9 | 1 | 2 |
| 16 | GET /api/versions/:id/source | 9 | 0 | 0 |
| 17 | POST /api/versions/:id/alter | 0 | 15 | 0 |
| 18 | GET /api/versions/:id/derivation | 9 | 0 | 0 |
| 19 | GET /api/versions/:id/alter-defaults | 9 | 0 | 0 |
| 20 | DELETE /api/versions/:id | 0 | 3 | 0 |
| 21 | GET /api/diff(/) | 14 | 0 | 1 |
| 22 | PUT /api/diff/renames | 0 | 7 | 0 |
| 23 | GET /api/objects/:id/history | 52 | 0 | 0 |
| 24 | POST /api/migrations | 0 | 6 | 0 |
| 25 | GET /api/migrations | 4 | 0 | 1 |
| 26 | GET /api/migrations/:id/source | 2 | 0 | 0 |
| 27 | DELETE /api/migrations/:id | 0 | 2 | 0 |
| 28 | GET /api/migration-flow | 4 | 0 | 1 |
| 29 | POST /api/databases/export | 0 | 0 | 5 |
| 30 | GET /api/databases/links | 2 | 0 | 1 |
| 31 | POST /api/databases/import/preview | 0 | 0 | 17 |
| 32 | POST /api/databases/import | 0 | 0 | 4 |

- GET 15개는 모두 G2 에 2xx 기록이 있다. G2 는 G1 의 모든 Schema·버전·객체를 읽는다(버전 8개 × 상세·원문·파생 정보·ALTER 기본값, 객체 이력 51개).
- 변경 17개는 G2·G3·G4 중 어딘가에 2xx 기록이 있다.
- 빠진 라우트는 없다. 이 표는 스크립트가 같은 기준으로 검사한 뒤 찍은 것이다.

G2 의 대표 오류:

| 상태 | 기록(label) |
|---|---|
| 400 zod(`details` 있음) | `zod·coerce /api/schemas/abc`, `…/0`, `…/1.5`, `…/9007199254740993`, `/api/diff`(쿼리 없음), `base` 두 번, `base[]`, `/api/migrations?from=…`(to 없음), `/api/migration-flow?base=abc…`, `400 text/plain 은 문자열로 받아 zod`, `PATCH /api/databases/links 는 :id 라우트 400` |
| 400 그 밖 | `400 깨진 JSON`, `400 __proto__ 키`, `400 짝 없는 서로게이트` |
| 401 | `401 익명 트리`, `401 익명 사용자 목록(scope 훅)`, `401 익명 diff(scope 훅)`, `HEAD 익명 /api/auth/me`, `/%61pi/tree 는 디코딩 뒤 매칭(익명 401)` |
| 403 | `403 dba 의 사용자 목록`, `403 viewer 의 links` |
| 404 | `404 /api/nope`, 없는 id 11가지(`404 /api/schemas/9999` 등), `404 /api`, `404 /api/`, `404 /api?x=1`, `404 /api/tree/`, `메서드 불일치 DELETE /api/tree 404`, `OPTIONS /api/tree 404`, `404 scope 안의 없는 경로는 scope 훅 없이 404(익명)`, ALTER 로 만들지 않은 버전의 `파생 정보 …` 7건 |
| 414 | `414 경로 파라미터 101자` |
| 415 | `415 application/xml` |

다른 파일에 있는 상태:
- G3
  - 201
  - 409 6건: 사용자명 대소문자, Database 이름 중복, ALTER 지문 다름, 더 새 버전 있음, 마지막 admin 강등, 마지막 admin 비활성
  - 400·401·403·404
- G4: 400 11건(내보내기 zod 1건, 가져오기 검사 문구 10가지), 403, 404, 409 덮어쓰기 확인 이름 없음(details = 보고서), 413 필드 셋
- G7: 206, 304, 429, 500

## G6 (`g6-kat.json`)

| 키 | 정찰 | 내용 |
|---|---|---|
| `password` | §4.1 | scrypt 파라미터, 고정 salt 벡터(`stored` 는 정찰 값과 같다), verify 11건 |
| `modelHash` | §4.3 | m1·m2(정찰 값)와 m3. m3 은 UTF-16 코드 유닛 순서와 코드 포인트 순서가 갈리는 이름(`😀`, `ｚ`)이다. 모델, canonical 문자열, 해시를 담았다 |
| `canonicalJson` | §4.3 | `inputJson`(JSON 원문, `-0`·`1e21`·정수 모양 키 포함) → 출력 |
| `sourceSha256` | §4.3 | 원문 바이트(hex) → 앞 BOM 하나를 뗀 텍스트 → sha256. BOM 이 둘이면 하나만 뗀다 |
| `contentHash` | §4.3 | 객체 → canonicalJson → sha256 |
| `sessionToken` | §4.2 | 바이트 `00..1f` → base64url 토큰 → sha256(토큰 문자열) |
| `evidenceJson` | §4.4 | 입력 → 저장 문자열. 제어 문자, U+2028, U+007F, 한글, 이모지의 이스케이프 경계를 담았다 |
| `tdm` | §4.5 | scrypt 파라미터, 벡터 3개, 거부 6건, 암호 규칙 7건 |
| `contentDisposition` | §4.7 | 정찰 6건과 한글·이모지·`/` 가 든 내보내기 파일 이름 |

- `tdm` 의 벡터 3개는 기존 KAT, 고정 salt·IV, 빈 평문(49바이트 파일)이다. 각 벡터에 key, 암호문, tag, 파일 hex 를 담았다.
- `tdm` 의 거부 6건에는 Node 의 `status` 와 `error` 문구를 담았다. 암호 규칙 7건에는 zod 문구를 담았다.
- `password.verify[].node` 는 Node 의 결과다. 정찰 §4.1 과 판정 S3 에 따라 Rust 는 엄격한 base64 로 읽는다. 그래서 관대한 변형 넷(N `0x8000`, hash 패딩 없음, base64url hash, salt 패딩 없음)은 Rust 에서 false 가 될 수 있다. 나머지 7건은 같아야 한다.

## 넣지 않은 것

| 무엇 | 이유 |
|---|---|
| G5(Rust `.tdm` → Node) | Rust 서버가 있어야 만든다. Task 13 에서 확인한다 |
| 로그(정찰 §2.12) | 판정 S6 대로 필드 이름·level·가림 항목만 계약이다. 서버 stdout 은 버렸다 |
| `judge-rev.snapshot.json` | `crates/tdm-server/tests/` 에 있다(Node 서버의 `apps/server/test/` 에서 옮겼다). 복사하지 않았다 |
| DMS·rename 비교 키(정찰 §4.3) | 저장도 응답도 되지 않는 내부 값이다. G4 가져오기 보고서(`addedRefs`·`dropped`)로 간접 비교한다 |
| canonicalJson 의 `undefined` 입력(정찰 §4.3) | JSON 으로 적을 수 없다 |
| WAL 상태의 DB | `backup` 이 VACUUM INTO 라 G1 은 journal_mode delete 다. `-wal` 파일이 남은 DB 를 여는 경우는 담지 않았다 |
| 503, 큰 본문의 413, 431, 타임아웃, 종료 중 요청 | 503 은 키 생성이 동시에 2개를 넘을 때 난다. 413 은 업로드 401MiB, 가져오기 512MiB, 내보내기 한도를 넘을 때 난다. 모두 크기나 타이밍에 기대는 동작이라 고정 기록으로 만들 수 없다. 413 은 multipart 필드 셋(G4)만 담았다 |

## 새로 확인한 것 (정찰 §9.3·§2 보충)

- secure 모드의 삭제 쿠키에도 `Secure` 가 없다.
  - 삭제 쿠키는 두 모드 모두 `tdm_session=; Max-Age=0; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT; SameSite=Lax` 다.
  - 발급 쿠키는 secure 모드에서 `tdm_session=<TOKEN>; Path=/; HttpOnly; Secure; SameSite=Strict` 다. insecure 모드는 `Secure` 만 없다.
- 정적 파일의 content-type
  - css: `text/css; charset=utf-8`
  - js: `application/javascript; charset=utf-8`
  - svg: `image/svg+xml`(charset 없음)
  - woff: `font/woff`
  - woff2: `font/woff2`
- SPA 폴백의 304 에는 `content-type: text/html`(charset 없음)이 붙는다. 정적 파일의 304 에는 content-type 이 없다.
- 414 응답에는 보안 헤더가 없고 헤더가 다섯 개뿐이다: `Content-Type: application/json`(대문자, charset 없음), `Content-Length`, `Date`, `Connection`, `Keep-Alive`.
- 깨진 JSON 의 400 은 `connection: close` 이고 `Keep-Alive` 가 없다.
- keep-alive 응답에는 모두 `Connection: keep-alive` 와 `Keep-Alive: timeout=72` 가 붙는다. Fastify 의 기본 keepAliveTimeout 이 72초다.
- 보안 헤더는 secure 모드에서 12개, insecure 모드에서 11개다. 차이는 `Strict-Transport-Security: max-age=31536000; includeSubDomains` 와 CSP 끝의 `upgrade-insecure-requests` 다.
- rate limit
  - 6번째 실패는 429 `요청이 너무 많습니다. 잠시 후 다시 시도하세요` 이고 `retry-after` 가 붙는다. 값은 같은 응답의 `x-ratelimit-reset`(창에 남은 초)이고, 상수 60 이 아니다(정찰 §2.6).
  - 사용자명은 소문자로 묶는다. `GHOST` 도 429 다.
  - CSRF 403 은 세지 않고 rate limit 헤더도 없다.
  - 빈 사용자명 zod 400 은 센다.
  - 로그인 성공에도 rate limit 헤더가 붙는다.
- boundary 없는 multipart 는 500 `서버 오류가 발생했습니다` 이고 본문에 `requestId` 가 있다.
