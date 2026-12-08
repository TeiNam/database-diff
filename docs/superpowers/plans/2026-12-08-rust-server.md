# 2단계: 서버를 Rust 로 — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Node 서버(`apps/server`, Fastify)를 Rust 서버(`crates/tdm-server`, axum)로 바꾼다. API·DB·비밀번호·`.tdm` 호환을 지키고, Docker 이미지에서 Node 를 뺀다.

**Architecture:**
- `crates/tdm-server` 는 라이브러리(라우터 생성·실행)와 실행 파일 `tdm-server`(하위 명령 `serve`·`create-admin`·`backup`·`healthcheck`)로 이루어진다.
- `tdm-core` 를 직접 부른다(WASM 없음).
- 모듈은 `apps/server/src` 와 1:1 로 맞춘다. 테스트도 TS 테스트 파일마다 Rust 테스트 파일 하나로 옮긴다.
- 지우기 전에 Node 서버로 만든 골든 자료로 두 서버의 응답·파일을 맞대 본다.

**Tech Stack:** Rust 1.100.1, axum + tokio, rusqlite(bundled), serde/serde_json, RustCrypto(scrypt, sha2, aes, ctr, ghash, subtle), base64, chrono. 크레이트는 `cargo add` 로 그때의 최신 안정판을 쓴다.

**Spec:** docs/superpowers/specs/2026-12-08-rust-rewrite-design.md (§5). 서버 정찰: `.superpowers/sdd/rust-port-recon/server-api.md`(이하 "정찰"). core 경계 판정: docs/superpowers/plans/2026-12-08-rust-core.md 의 "공통 규칙".

## Global Constraints

- **동등성(설계 §5.2)**
  - 정찰이 계약이다. Task 마다 자기 범위의 정찰 절을 먼저 읽는다.
  - 같아야 하는 것: 경로·메서드·상태 코드, 오류 문구(한국어, zod 영어 문구 포함), 헤더 값, 쿠키 문자열, DB 에 저장되는 문자열(바이트), 해시, `.tdm` 바이트 형식.
  - 응답 JSON 본문은 값이 같으면 된다(키 순서·숫자 표기는 계약이 아니다. core 판정 1).
- **새 동작을 만들지 않는다.** 버그도 그대로 옮기고, 고칠 것은 보고서 "후속 과제"에 적는다.
- **보안(ARCC 확인)**
  - `HOST` 기본값은 `127.0.0.1` 이다.
  - 인증은 지금의 로그인 방식만 옮긴다. 새 인증을 만들지 않는다.
  - 모든 라우트는 지금과 같은 역할 검사를 받는다. 권한 테스트는 허용과 거부를 모두 옮긴다(authz·users·dba).
  - 비밀값·세션 토큰·비밀번호를 로그에 남기지 않는다(정찰 §2.12 의 가림 목록).
  - 암호는 RustCrypto 크레이트만 쓴다. 직접 구성하는 것은 스트리밍 GCM(판정 S4) 하나다.
- **Rust 규칙**
  - `#![forbid(unsafe_code)]`. 입력에 따라 달라지는 경로에서 panic 하지 않는다(`unwrap`·인덱스 포함).
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` 를 통과한다. 주석은 한국어로 쓴다.
- **모듈과 이름**
  - `apps/server/src/foo-bar.ts` 는 `crates/tdm-server/src/foo_bar.rs` 로, `routes/x.ts` 는 `src/routes/x.rs` 로 옮긴다.
  - 마이그레이션 SQL 은 `include_str!("../../../apps/server/src/db/migrations/…")` 로 파일 바이트를 그대로 쓴다. Task 14 에서 `crates/tdm-server/migrations/` 로 옮긴다.
- **테스트**
  - `apps/server/test/<이름>.test.ts` 는 `crates/tdm-server/tests/<이름>.rs` 로 옮긴다(`-` 는 `_`, 예약어인 `static` 은 `static_files`). 테스트 이름(snake_case)과 검사 값은 그대로 둔다.
  - HTTP 테스트는 `tower::ServiceExt::oneshot` 으로 프로세스 안의 라우터를 부른다. 공용 도우미는 `tests/common/mod.rs` 에 둔다(정찰 §7 의 helpers.ts 대응).
  - scrypt·sha2·aes·ctr·ghash 는 dev·release 모두 `[profile.*.package.<이름>] opt-level = 3` 으로 둔다(정찰 §7). release 의 `opt-level = "s"` 는 WASM 크기 때문이다.
  - TS 서버 테스트는 Task 14 까지 Node 서버에 대해 그대로 통과해야 한다.
- **검증 명령**(저장소 루트)
  - `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`
  - `npm run typecheck`, `npm test`, `npm run build`
- **커밋 메시지**: `<type>: <한국어 설명>`. 작성자 표기는 넣지 않는다.
- **작업 위치**
  - `.worktrees/rust-server-t<N>`(브랜치 `feat/rust-server-t<N>`)에서 일한다. 바탕은 그때의 `feat/rust-server` 다.
  - push 하지 않는다.

## 판정 (정찰 §8 에 대한 결정)
- **S1 `TRUST_PROXY` 숫자 값**(H16)은 지금처럼 아무도 믿지 않는다(Fastify 5.12.5 와 같음). README 가 `1` 을 권하는 문제는 후속 과제로 적는다.
- **S2** 사용자 문구에 섞이는 SQLite 오류 문구는 계약에서 뺀다(H24).
- **S3** 비밀번호 검증은 엄격한 base64 로 읽는다. 깨진 해시는 `false` 다(H26).
- **S4 `.tdm` 복호화는 스트리밍이다**(H22).
  - RustCrypto `aes`+`ctr`+`ghash` 로 GCM 을 이루고, 태그는 `subtle` 로 비교한다.
  - 실패하면 출력 파일을 지운다.
  - 검증: NIST GCM 벡터, Node 가 만든 KAT, 변조 테스트.
- **S5 zod 호환 계층**은 지금 서버가 쓰는 스키마만 재현한다. 일반 zod 복제가 아니다. 문구·이슈 순서·coerce 는 H1–H5, H10–H12 를 따른다.
- **S6 로그**는 정찰 §2.12 의 필드 이름·level 숫자·가림 항목을 같게 한다. 그 밖의 서식은 계약이 아니다.
- **S7** 정찰 §2.9·H14 에 적힌 HTTP 경계 동작은 모두 같게 한다.
- **S8 정적 파일**은 기동 때 목록을 만들고, ETag 는 `W/"size-mtime"` 16진이다(H28).
- **S9 동시성**: SQLite 연결 하나를 Mutex 로 감싼다. 읽기→판단→쓰기 동안 놓지 않는다(H20). scrypt·GCM 은 `spawn_blocking` 으로 돌리고, 키 생성은 동시 2개까지다(넘으면 503, H21). 비밀번호 scrypt(hash·verify)는 대기형 세마포어 4개로 묶는다. Node 의 libuv 스레드 풀 기본 크기 4와 같은 효과이고, 503 이 아니라 기다린다(2단계 Task 5 리뷰: 인증 없는 로그인 폭주가 spawn_blocking 512 스레드 × 32 MiB 를 잡는 것을 막는다).
- **S10 시각** 형식은 `%Y-%m-%dT%H:%M:%S%.3fZ` 다. 내보내기 파일 이름은 로컬 시각이다(H19).
- **S11 fail closed**: 앱이 쓰지 않는 인증 상태 값은 거부로 본다. `users.disabled` 가 0 이 아니면 비활성이다(Node 는 `=== 1`). 읽을 수 없는 `expires_at` 은 만료로 보고 행을 지운다(Node 는 NaN 이 되어 영영 유효하다). `TRUST_PROXY` 의 옛 IPv4 형식(`127.1`, 8진)은 기동 실패다. 확인할 수 없으면 거부한다는 보안 지침이 "버그도 그대로" 보다 제한적이어서 이긴다(Task 6). 앱이 쓰는 값으로는 생기지 않는다.

## Review Focus
1. 권한: 역할마다 허용·거부가 Node 와 같은가. 로그인 없는 요청, viewer 의 쓰기, 남의 세션을 막는가 → Task 6·7 의 authz·users·dba 테스트
2. 세션·쿠키·CSRF·rate limit 이 바이트까지 같은가(쿠키 문자열, 연장 규칙, 고정 창) → Task 6, 골든 G7
3. 기존 운영 DB(Node 가 만든 `tdm.db`)를 그대로 열고, 기존 계정으로 로그인되는가 → 골든 G1·G8, Task 14
4. `.tdm` 이 두 방향으로 호환되는가(Node → Rust, Rust → Node), 변조 파일을 거부하는가 → Task 5·13, 골든 G4·G5
5. 동시 요청에서 ALTER 저장·업로드 중복 판정이 Node 처럼 직렬로 동작하는가 → Task 9·12 의 auth-race 형 테스트

## 실행 순서 (묶음 안은 병렬)
| 묶음 | Task | 선행 |
|---|---|---|
| W1 | 1, 2 | 2 은 1단계 Task 2(`tdm_core::js`) |
| W2 | 3, 4, 5 | 2 |
| W3 | 6 | 3, 4, 5 |
| W4 | 7, 8 | 6 |
| W5 | 9 | 7, **1단계 core 완료** |
| W6 | 10, 11, 12 | 9 |
| W7 | 13 | 11, 5 |
| W8 | 14 | 전부 |

---

### Task 1: 골든 호환 자료 (Node 서버로)

**Files:**
- Create
  - `scripts/golden-capture.mjs`: Node 서버를 띄워 자료를 만든다. Task 14 에서 지운다.
  - `testdata/golden/`(저장소 루트. `crates/*` 아래에 Cargo.toml 없는 폴더가 생기면 workspace 가 깨진다): G1 DB 스냅샷, G2·G3 응답 기록(JSON), G4 `.tdm`, G6 KAT 값, G7 헤더 묶음, `README.md`(만든 방법과 판 정보)
- 올릴 샘플: `packages/core/test/fixtures/` 의 `td-export-0115/sample-app.{sql,md}`, `td-export-0152/shop.sql`, `dms/{as-is,to-be}.sql`. 루틴 덤프·BOM 파일·한글·이모지 이름은 스크립트 안에서 만든다.

**Interfaces:**
- 자료 형식은 정찰 §9.2 표를 따른다. G5(Rust → Node)는 Task 13 에서 확인한다.
- 응답 기록 하나는 `{ request: {method, path, headers, body}, status, headers: {…관련 헤더}, body }` 다. 시각·id 는 마스킹 규칙과 함께 남긴다.

- [ ] **Step 1**: 캡처 스크립트를 쓴다. 대상은 127.0.0.1, 임시 DATA_DIR 이고, 정찰 §9.2 의 G1 절차를 따른다.
- [ ] **Step 2**: 두 번 돌려 결과가 같은지 본다(마스킹 뒤 바이트 비교).
- [ ] **Step 3**: 기록이 정찰 §1.1 의 모든 GET 과 대표 오류(404, zod 400, 401, 403, 414, 415)를 담는지 확인하고, 그 목록을 README 에 적는다.
- [ ] **Step 4: Commit**: `git commit -m "test: Node 서버 골든 호환 자료"`

### Task 2: crate 골격 — 설정·오류·로그·기동

**Files:**
- Create: `crates/tdm-server/{Cargo.toml,src/lib.rs,src/main.rs,src/config.rs,src/errors.rs,src/server.rs}`, `tests/common/mod.rs`(뼈대)
- 정찰: §2.2, §2.12, §2.13, §6

**Interfaces:**
- `Config::from_env(…) -> Result<Config, String>`: config.ts 의 기본값·검증·문구와 같다. `PORT` 는 `tdm_core::js::to_number` 로 읽는다(`" 80 "`·`0x50`·`8e1` 통과, `""` 실패).
- `AppError { status, message, extra }` 와 오류 응답 세 형태(`{error}`, `{error, details}`, 500 `{error, requestId}`).
- `requestId` 는 `req-<base36>` 형식이다(H25).
- JSON 로그는 판정 S6 을 따른다.
- `main.rs` 는 하위 명령 이름만 나눈다. `serve` 본체는 Task 6 이 채운다.

- [ ] **Step 1**: proxy-ratelimit 테스트 가운데 설정 파싱 부분과 config 단위 경우를 Rust 로 먼저 쓴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령으로 PASS 를 확인한다.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 골격 — 설정·오류·로그"`

### Task 3: DB — 연결·마이그레이션·백업

**Files:**
- Create: `src/db/{mod.rs,connection.rs}`, `src/cli/backup.rs`, `tests/{db,schema_v3,database_uid,backup}.rs`
- 정찰: §3 전부

**Interfaces:**
- `open_db(path) -> Result<Db, …>`: PRAGMA 5종, 마이그레이션 001–010 을 파일 그대로 실행한다.
  - `FK_OFF_MARKER` 를 처리한다.
  - DB 판이 이 서버보다 새것이면 같은 문구로 거부한다.
  - TS openDb 는 마이그레이션 뒤 `backfillEvidence` 를 부른다. 이 호출은 Task 9 가 더한다.
- `Db` 는 연결 하나를 Mutex 로 감싼다(판정 S9). `with_tx` 도우미를 둔다.
- 값 형식은 정찰 §3.5 를 따른다(시각 문자열은 판정 S10).

- [ ] **Step 1**: `db`·`schema-v3`·`database-uid`·`backup` 테스트를 옮긴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 골든 G1 DB 를 열어 마이그레이션 없이 `user_version` 10 인 것을 테스트로 확인한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 DB 연결과 마이그레이션"`

### Task 4: 입력 검증 호환 계층

**Files:**
- Create: `src/validate.rs`(zod 호환), `src/well_formed.rs`, `src/json_body.rs`, `tests/well_formed.rs`
- 정찰: §2.7, §8 H1–H5·H8–H13, §8.1

**Interfaces:**
- 지금 서버 스키마(`schemas.ts`, 라우트의 zod)를 Rust 검증 함수로 옮긴다.
  - 실패하면 `{error, details:[{path, message}]}` 의 이슈 목록을 낸다. 문구와 순서는 zod 4.6.6 과 같다(§8.1).
- `js` 의미
  - JS ToNumber 는 `tdm_core::js::to_number` 를 쓴다. 공백 판정은 `tdm_core::js::is_js_space` 를 쓴다.
  - 문자열 길이는 코드 포인트로 센다(H4).
- JSON 본문
  - 앞 BOM 을 떼고 `Value` 로 읽는다. 중복 키는 마지막 값이 이긴다.
  - `__proto__`·`constructor.prototype` 키는 400 이다(H12).
  - 큰 수와 `1e400` 은 zod 문구로 처리한다(H11).
  - 짝 없는 서로게이트는 400 이다(core 설계 §4.2).

- [ ] **Step 1**: `well-formed` 테스트를 옮긴다. §8.1 문구 표마다 경우 하나씩 더한다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 입력 검증 호환 계층"`

### Task 5: 암호 — 비밀번호·세션 해시·`.tdm` 암복호화

**Files:**
- Create: `src/auth/password.rs`, `src/auth/token.rs`, `src/services/transfer/crypto.rs`, `tests/{transfer_crypto,auth_primitives_password}.rs`
- 정찰: §4.1–4.5

**Interfaces:**
- `hash_password(&str) -> String`, `verify_password(&str, &str) -> bool`: scrypt 형식은 §4.1 이다. 판정 S3 을 따르고, dummy hash 시간을 맞춘다.
- `new_session_token() -> (cookie_value, sha256_hex)`
- `.tdm`
  - `encrypt_bundle(src, dest, passphrase)`, `decrypt_bundle(src, dest, passphrase)`: TDME 머리, scrypt N=2^17·r=8·p=1, AES-256-GCM, 머리 AAD 다.
  - 복호화는 판정 S4 를 따르고, 512 MiB 상한이 있다.
  - 키 생성은 동시 2개까지다(판정 S9).
- 모두 `spawn_blocking` 으로 부를 수 있게 동기 함수로 둔다.

- [ ] **Step 1**: `transfer-crypto` 와 `auth-primitives` 의 password 부분을 옮긴다. KAT(골든 G6, 정찰 §4)와 변조 테스트도 쓴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 비밀번호·세션·.tdm 암호"`

### Task 6: HTTP 셸 — 처리 순서·인증·보안 헤더·정적 파일

**Files:**
- Create
  - `src/app.rs`, `src/http.rs`, `src/limits.rs`, `src/static_files.rs`, `src/auth/{plugin.rs,session.rs}`, `src/routes/{mod.rs,auth.rs}`, `src/multipart.rs`
  - `tests/{auth,auth_race,authz,proxy_ratelimit,static_files,auth_primitives_session}.rs`
- 정찰: §1.2, §2.1–2.11, §4.7, §8 H13–H18·H28

**Interfaces:**
- `build_app(AppContext) -> Router`: 정찰 §2.1 의 처리 순서를 그대로 따른다(권한은 본문을 읽기 전에 본다).
- 인증
  - 세션 쿠키 `tdm_session`, 12시간 슬라이딩: 남은 시간이 6시간 미만이면 DB 만 늘린다.
  - CSRF 는 `x-requested-with: tdm` 이다.
  - 가드는 `require_login`·`require_editor`·`require_admin` 이다.
  - 로그인 rate limit 은 ip+사용자명, 1분 5회 고정 창이다. 헤더 3개와 `retry-after` 를 낸다(H18).
- 헤더·라우팅
  - helmet 과 같은 헤더 묶음을 낸다(§2.3, CSP 포함). 쿠키 문자열은 H17 을 따른다.
  - 404·414·HEAD·끝 슬래시·메서드별 매칭(S7), `TRUST_PROXY`(S1), 정적 파일·SPA(S8)
- multipart 공통 처리(§2.8). 한도는 `limits.rs` 에 둔다.
- `/api/auth/*` 라우트를 둔다.
- `tdm-server serve`(§2.13): `Config::from_env` → `open_db` → `build_app` → listen. SIGINT·SIGTERM 이면 graceful shutdown → `PRAGMA optimize` → 닫기 → exit 0.

- [ ] **Step 1**: 위 테스트 파일들을 옮긴다. 골든 G7 헤더와 비교하는 테스트를 더한다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 HTTP 셸과 인증"`

### Task 7: 사용자·카탈로그·객체 라우트와 create-admin

**Files:**
- Create: `src/repos/{users.rs,catalog.rs,objects.rs}`, `src/routes/{users.rs,databases.rs,objects.rs}`, `src/cli/create_admin.rs`, `tests/{users,dba,databases}.rs`
- 정찰: §1.1(해당 라우트), §3.6, §6

**Interfaces:**
- 역할은 `admin`·`dba`·`viewer` 다. 비밀번호 최소 길이는 10이다.
- `create-admin` 의 프롬프트·문구·종료 코드는 §6 을 따른다.

- [ ] **Step 1**: `users`·`dba`·`databases` 테스트를 옮긴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 사용자·카탈로그 라우트와 create-admin"`

### Task 8: healthcheck 와 Docker

**Files:**
- Create: `src/cli/healthcheck.rs`
- Modify
  - `docker/Dockerfile`: 실행 이미지는 Rust 실행 파일과 web dist 만 담는다. uid 1000 이고, `WEB_DIST` 는 절대 경로 ENV 다(H30).
  - `.github/workflows/docker.yml`: Rust 서버 빌드와 테스트를 넣는다. amd64·arm64 는 BUILDPLATFORM 에서 교차 컴파일한다(QEMU 로 Rust 를 빌드하지 않는다).
  - README(영·한)의 실행·배포 절(readme-rule)
- 정찰: §6, §8 H30

**Interfaces:**
- HEALTHCHECK 는 `tdm-server healthcheck` 다.
- 포트 공개 방식(compose 의 `ports:`)은 지금 그대로 둔다. 서버판은 개발자들이 다른 PC 에서 로그인해 쓰는 제품이다(사용자 결정).
- 컨테이너 안에서는 지금처럼 `HOST=0.0.0.0` 을 쓴다.

- [ ] **Step 1**: healthcheck 단위 테스트를 쓴다(응답 200 이면 0, 아니면 1).
- [ ] **Step 2**: 구현한다.
  - `docker build --platform linux/amd64,linux/arm64 -f docker/Dockerfile .` 가 성공해야 한다.
  - 컨테이너가 기동해 healthy 가 되어야 한다(127.0.0.1 로만 공개해 확인하고, 확인 뒤 지운다).
- [ ] **Step 3: Commit**: `git commit -m "build: Docker 이미지를 Rust 서버로"`

### Task 9: 업로드·버전·근거·판정 (core 사용 시작)

**Files:**
- Create
  - `src/repos/{versions.rs,evidence.rs,derivations.rs}`, `src/services/{ingest.rs,evidence_backfill.rs,cache.rs}`, `src/routes/{uploads.rs,versions.rs}`
  - `tests/{ingest,uploads,evidence,judge_rev,stale_model,routines}.rs`
- 정찰: §1.1, §4.3·4.4, §5(ingest·backfill·cache)

**Interfaces:**
- `tdm_core` 의 `parse_sql_dump`·`parse_md_dump`·`canonical_json`·`routine_name_key` 를 직접 부른다.
- 모델 해시·원문 해시·`evidenceJson` 은 바이트까지 같다(H6·H8·H29).
- 기동 때 backfill 은 골든 G1 에서 아무것도 바꾸지 않는다.

- [ ] **Step 1**: 위 테스트들을 옮긴다. `judge-rev.snapshot.json` 을 그대로 쓴다. 같은 원문 업로드 두 개를 동시에 보내면 새 버전은 하나이고 다른 하나는 duplicate 인 테스트를 더한다(Review Focus 5). 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 업로드·버전·근거"`

### Task 10: 비교와 rename

**Files:**
- Create: `src/services/diff_service.rs`, `src/repos/renames.rs`, `src/routes/diff.rs`, `tests/diff.rs`
- 정찰: §5(diff-service, LRU 캐시와 키)

- [ ] **Step 1**: `diff` 테스트를 옮긴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 비교와 rename"`

### Task 11: DMS 전환 매핑

**Files:**
- Create: `src/services/migration_service.rs`, `src/repos/migrations.rs`, `src/routes/migrations.rs`, `tests/{migrations,migration_diff,migration_cache}.rs`
- 정찰: §5(migration-service)

- [ ] **Step 1**: 세 테스트 파일을 옮긴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 DMS 전환 매핑"`

### Task 12: ALTER 적용

**Files:**
- Create: `src/services/{alter.rs,alter_round_trip.rs,alter_defaults.rs}`, `tests/{alter,alter_round_trip,alter_defaults}.rs`
- Modify: `src/routes/versions.rs`(ALTER 라우트가 있는 곳)
- 정찰: §5(alter 계열), §3.4

**Interfaces:**
- 저장은 판정 S9 의 직렬 구간 안에서 한다(409 판정 포함).

- [ ] **Step 1**: 세 테스트 파일을 옮긴다. 같은 base 로 ALTER 저장 두 개를 동시에 보내면 하나는 저장되고 하나는 409 인 테스트를 더한다(Review Focus 5). 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: Rust 서버 ALTER 적용"`

### Task 13: Database 내보내기·가져오기

**Files:**
- Create
  - `src/services/transfer/{bundle.rs,export.rs,format.rs,import.rs,merge.rs,refs.rs}`, `src/routes/transfer.rs`
  - `tests/{transfer_bundle,transfer_export,transfer_import,transfer_merge,transfer_refs,transfer_routes}.rs`
- 정찰: §4.5·4.6, §5(transfer)

**Interfaces:**
- `.tdm` 평문(SQLite 파일)의 표·검증은 §4.6 을 따른다. `DEFENSIVE`·`trusted_schema=OFF` 를 켠다(H23).

- [ ] **Step 1**: 여섯 테스트 파일을 옮긴다. 골든 G4(Node `.tdm`)를 가져오는 테스트를 더한다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: G5 확인**: Rust 로 내보낸 `.tdm` 을 Node 서버의 import/preview·import 에 넣는다. 같은 보고서가 나오는지 확인해 보고서에 적는다(일회성, 커밋하지 않음).
- [ ] **Step 4: Commit**: `git commit -m "feat: Rust 서버 Database 내보내기·가져오기"`

### Task 14: 전환 — 골든 대조, Node 서버 지우기, 0.2

**Files:**
- Create: `crates/tdm-server/tests/golden.rs`(G1·G2·G3·G7·G8 대조)
- Delete: `apps/server`, `scripts/golden-capture.mjs`
- Modify
  - 마이그레이션 SQL 을 `crates/tdm-server/migrations/` 로 옮긴다.
  - 루트 `package.json`(workspaces, 스크립트), `apps/web` 의 dev 프록시·스크립트
  - `apps/web/package.json` 의 버전 0.2.0(설계 §5.4, `scripts/next-version.mjs` 가 major.minor 를 여기서 읽는다)
  - README(영·한) 기술 배지·실행 방법(readme-rule), CI

**Interfaces:**
- 개발 실행: `cargo run -p tdm-server -- serve` + `npm run dev:web` 이다(웹 dev 서버는 3000 으로 프록시한다).

- [ ] **Step 1**: `golden.rs` 를 쓴다. G1 을 연 Rust 서버가 G2·G3 과 같은 응답(JSON 값·헤더 값)을 내야 한다. G8 로그인이 200 이어야 한다.
- [ ] **Step 2**: Node 서버를 지우고 경로를 고친다. 검증 명령 전부와 `docker build` 를 돌린다. Expected: PASS
- [ ] **Step 3: Commit**: `git commit -m "refactor: Node 서버를 지우고 Rust 서버로 전환 (0.2)"`
