# tdm-server

[English](README.md) | 한국어

td-export 정의서(.sql/.md)를 버전으로 관리하고, 두 버전의 diff와 DDL을 제공하는 API 서버입니다. Rust(axum, 번들 SQLite)로 작성했고, 파싱·diff·DDL 생성은 Rust core(`tdm-core`)를 직접 부릅니다. 0.2에서 Node.js 서버(`apps/server`)를 대신했습니다. [0.1.x와 다른 점](../../docs/server-0.2-differences.md)을 참고하세요.

## 실행

```bash
# 저장소 루트에서
cargo run --release -p tdm-server -- create-admin admin             # 최초 관리자 (비밀번호는 프롬프트로 입력)
COOKIE_SECURE=false cargo run --release -p tdm-server -- serve      # http://127.0.0.1:3000 (API 만, 웹은 WEB_DIST 참고)
```

실행 파일 `tdm-server`의 명령은 `serve`(기본), `create-admin <username>`, `backup <경로>`, `healthcheck`(Docker 이미지의 `HEALTHCHECK`가 씀) 넷입니다. `create-admin`은 비밀번호를 터미널에서만 받고, Unix 계열에서만 동작합니다.

| 환경변수 | 기본값 | 설명 |
|---|---|---|
| `HOST` | `127.0.0.1` | 바인딩 주소 |
| `PORT` | `3000` | 포트 |
| `DATA_DIR` | `./data` | SQLite 파일(`tdm.db`) 위치. 작업 디렉터리 기준입니다. 0.1.x Node 서버는 `apps/server`에서 실행했으므로 0.2 이전의 로컬 설치는 데이터가 `apps/server/data`에 있습니다. `DATA_DIR=apps/server/data`로 지정하거나 폴더를 옮기세요 |
| `COOKIE_SECURE` | `true` | 평문 HTTP로 접속할 때만 `false`로 설정(로컬 개발, 또는 `127.0.0.1`에만 바인딩하는 `docker/compose.yaml`). LAN에 열 때 권장하는 HTTPS 리버스 프록시 뒤에서는 `true`로 둡니다. localhost가 아닌 주소로 접속하면 Secure 쿠키가 전송되지 않습니다. `false`이면 HSTS와 `upgrade-insecure-requests`도 꺼집니다 |
| `WEB_DIST` | `<cwd>/../web/dist` | 빌드된 웹(`apps/web/dist`) 위치. 기본값은 0.1.x 배치(서버를 `apps/server`에서 실행)에 맞춘 값이라, 저장소 루트에서 실행할 때는 `WEB_DIST=apps/web/dist`로 지정합니다. Docker 이미지는 이미 지정합니다. 웹을 다시 빌드하면 서버를 재시작해야 반영됩니다 |
| `TRUST_PROXY` | `false` | 리버스 프록시 뒤에서 `X-Forwarded-For`를 신뢰할 범위. `true`/`false`, 또는 쉼표로 구분한 IP/CIDR 목록(예: `10.0.0.0/8,127.0.0.1`). `1` 같은 홉 수는 무시되어 어떤 프록시도 신뢰하지 않습니다 |

## 운영(리버스 프록시)

nginx·ALB 같은 리버스 프록시 뒤에 두면 모든 요청의 소켓 주소가 프록시 IP가 되어, 로그인 rate limit(분당 5회)이 접속자 전체에 하나로 적용됩니다. 이때 공격자 한 명이 실패를 반복하면 모든 사용자가 로그인할 수 없게 됩니다.

- 프록시가 `X-Forwarded-For`를 덧붙이도록 설정하고, 서버에는 `TRUST_PROXY`로 신뢰할 프록시를 알려 주세요. 프록시 IP/CIDR 목록(예: `10.0.0.0/8`)을 지정하세요. `1` 같은 숫자 값은 무시됩니다(서버가 어떤 프록시도 신뢰하지 않아 Fastify 와 같음). 그러면 모든 클라이언트가 프록시 IP 를 공유합니다.
- 프록시를 거치지 않고 서버에 직접 접근할 수 있는 상태에서 `TRUST_PROXY=true`로 모두 신뢰하면 클라이언트가 `X-Forwarded-For`를 위조해 제한을 우회할 수 있습니다. 서버 포트는 프록시에서만 접근되게 막으세요.
- 로그인 제한 키는 `IP:사용자명`(사용자명은 소문자)이라 같은 NAT 뒤의 다른 사용자는 서로 영향을 주지 않습니다.

## 운영(백업과 스키마 업그레이드)

- **백업**: `tdm-server backup <경로>`(저장소 루트에서는 `cargo run --release -p tdm-server -- backup <경로>`)는 `VACUUM INTO` 로 일관된 스냅샷을 만듭니다. 서버가 실행 중이어도 안전하고, 이미 있는 파일은 덮어쓰지 않습니다. 파일은 소유자만 읽고 쓰게(0600) 만듭니다. Docker 에서는 `docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-YYYYMMDD.db`. 서버 실행 중에 `tdm.db` 만 복사하면 안 됩니다 — 최근 커밋이 아직 `tdm.db-wal` 에 있을 수 있습니다.
- **스키마 업그레이드**: `migrations/NNN_*.sql`(실행 파일에 들어 있음)을 기동 시 `PRAGMA user_version` 기준으로 적용합니다. 첫 줄이 `-- foreign_keys: off` 인 파일은 외래 키를 끈 채(테이블 재생성용) 실행하고, 커밋 전에 `PRAGMA foreign_key_check` 로 검증한 뒤 `VACUUM` 합니다. 업그레이드 전에 백업하세요.
- 마이그레이션 003(스키마 v3)은 사용자 계정을 보존하고(대소문자만 다른 사용자명은 먼저 만든 것만 남김), 모든 세션을 끊으며, **업로드 데이터**(Database·Schema·버전·rename·DMS 매핑)를 **비웁니다**. 정의서를 다시 올리세요.
- 마이그레이션 004 는 MySQL 루틴(`function`·`procedure`, td-export 0.1.52+)을 저장할 수 있도록 `objects` 를 다시 만듭니다. 데이터는 모두 보존합니다.
- 마이그레이션 005 는 수동 rename 을 명시적으로 저장한 쌍(빈 목록 저장 포함)을 기록하는 `rename_mapping_sets` 를 추가합니다. 매핑이 있던 기존 쌍은 채워 둡니다.
- 마이그레이션 009 는 ALTER 적용으로 만든 버전의 기준 버전·스크립트를 기록하는 `schema_version_derivations` 를 추가합니다. 009 이전 이미지로 내리려면 업그레이드 전에 받아 둔 백업으로 복원하거나, 서버를 멈추고 DB 에서 먼저 `DROP TABLE schema_version_derivations; PRAGMA user_version = 8;` 을 실행하세요(ALTER 적용으로 만든 버전은 보통 SQL 버전으로 남습니다).
- DB 의 `user_version` 이 서버가 아는 최신 마이그레이션보다 크면(구 버전 이미지로 내려간 경우 등) 기동을 거부합니다. 그 버전에서 받아 둔 백업으로 복원하세요.
- 연결 설정: WAL, `synchronous=NORMAL`, `journal_size_limit=64MB`, `busy_timeout=5000`, `foreign_keys=ON`. 종료 시 `PRAGMA optimize` 를 실행합니다.
- **종료**: SIGTERM(`docker stop`)이나 SIGINT 를 받으면 새 연결을 받지 않고 처리 중인 요청을 끝냅니다. Docker 의 stop 제한 시간(Docker Engine 기본 10초, Docker Desktop 29.10 실측 3초. Engine 29.7 부터 데몬 설정 `default-stop-timeout`) 안에 끝나지 않은 연결은 SIGKILL 로 끊기고, 헤더를 보내다 멈춘 클라이언트는 서버를 최대 72초 붙잡습니다. 커밋된 데이터는 WAL 에 남아 다음 기동 때 복구됩니다. 요청에 시간을 더 주려면 `docker/compose.yaml` 에 `stop_grace_period` 를 두거나 `docker stop -t` 를 쓰세요.

## 운영(Database 내보내기·가져오기)

- **다른 요청이 대기함**: 내보내기 파일 생성과 업로드한 `.tdm` 파일 적용은 서버의 DB 연결 하나를 쥐고 실행되므로, 큰 내보내기·가져오기가 끝날 때까지 서버는 다른 요청에 응답하지 않습니다. 가져오기 미리보기도 파일 전체를 다시 업로드해 처리하고(모두 적용했다가 롤백), 최종 가져오기도 마찬가지입니다.
- **프록시 본문 크기**: 서버는 최대 512 MB 의 `.tdm` 파일 하나를 받습니다. 프록시의 요청 본문 한도를 이보다 크게, multipart 봉투 몫을 조금 더해 설정하세요(nginx: `client_max_body_size 520m;` — 기본값 1 MB 는 거의 모든 파일을 거부합니다).
- **프록시 읽기 타임아웃**: 프록시의 응답 타임아웃(nginx: `proxy_read_timeout`, 기본 60초)을 가장 오래 걸리는 내보내기·가져오기보다 길게 올리세요. 프록시가 먼저 포기하면 사용자는 504 를 보지만 서버는 계속 처리하며 가져오기를 커밋할 수도 있습니다. 다시 가져오기 전에 Database 트리를 확인하세요.
- **임시 공간**: 내보내기는 정리하기 전에 앱 데이터베이스 전체 사본을 OS 임시 디렉터리에 쓰고, 가져오기는 업로드를 거기에 저장합니다. 그곳에 앱 데이터베이스 크기 이상의 여유 공간을 두세요. 가져오기는 받은 암호화 파일과 푼 파일을 같은 임시 디렉터리에 함께 두므로, 가져올 파일 크기의 약 2배(한도에서 약 1GB)가 필요합니다.
- **남은 임시 디렉터리**: 각 요청은 자신의 `tdm-transfer-*`(내보내기) 또는 `tdm-import-*`(가져오기) 디렉터리를 지우지만, 중간에 크래시하거나 강제 종료되면 남습니다. 남은 `tdm-import-*` 디렉터리에는 암호를 푼 평문이 있을 수 있으니, 서버를 멈춘 상태에서 OS 임시 디렉터리의 남은 `tdm-*` 디렉터리를 지우세요.

## API 요약

모든 경로는 `/api` 아래에 있습니다. 상태를 바꾸는 요청에는 `X-Requested-With: tdm` 헤더가 있어야 합니다.

| 메서드 | 경로 | 권한 |
|---|---|---|
| POST | `/auth/login`, `/auth/logout` · GET `/auth/me` | — / 로그인 |
| GET·POST·PATCH | `/users[/:id]` | admin |
| GET | `/tree`, `/schemas/:id`, `/schemas/:id/versions` | 로그인 |
| POST·PATCH·DELETE | `/databases[/:id]` (삭제 시 `confirmName` 필요) | admin, dba |
| POST | `/databases/export` (JSON: `ids`(1~100개), `passphrase`. 암호화된 `.tdm` 파일을 첨부로 반환. 암호화한 파일이 가져오기 한도를 넘으면 413. 키 생성이 이미 2개 돌고 있으면 503) | admin, dba |
| GET | `/databases/links` (이름 변경이나 DMS 매핑으로 이어진 Database id 쌍: `[[a, b], …]`) | admin, dba |
| POST | `/databases/import/preview` (multipart: `files`(`.tdm` 하나) + `passphrase` + `choices` JSON `{ [uid]: { mode: 'create'\|'append'\|'overwrite', name?, confirmName? } }`. 드라이런, 가져오기 보고서를 반환. 키 생성이 이미 2개 돌고 있으면 503) | admin, dba |
| POST | `/databases/import` (입력 동일. 실제로 적용. 거부되거나 새 이름이 필요한 Database 가 있으면 409 이고 `details` 에 보고서. 키 생성이 이미 2개 돌고 있으면 503) | admin, dba |
| DELETE | `/schemas/:id` (`confirmName` 필요, 버전·객체 이력까지 연쇄 삭제) | admin, dba |
| POST | `/uploads` (multipart: `meta` JSON + `files`) | admin, dba |
| GET | `/versions/:id`, `/versions/:id/source` | 로그인 |
| DELETE | `/versions/:id` | admin, dba |
| POST | `/versions/:id/alter` (JSON: `script`, `filename?`, `note?`, `dryRun?`, `defaults?: { charset?, collation? }`, `expectedBase?: { schemaId, versionNo, modelHash, uploadedAt, databaseName, schemaName, latestVersionNo }`, `allowHistoricalBase?` — SQL 출처 버전에 ALTER 스크립트를 적용해 새 버전을 만든다. `dryRun` 은 저장하지 않고 변경 목록과 `base`(`expectedBase` 와 같은 모양: 기준 버전 지문과 미리보기 때 Schema 의 최신 SQL 버전 번호)만 돌려준다. 저장에는 `expectedBase` 가 필요하다(없으면 400): 미리보기가 돌려준 `base` 를 그대로 보낸다. 미리보기 뒤에 기준 버전이 지워지고 다른 버전으로 바뀌었거나(행 ID, Schema 를 통째로 지우면 Schema ID 도 다시 쓰일 수 있다), 저장할 때 기준 버전이 Schema 의 최신 SQL 버전이 아니면(`details.latestVersion: { id, versionNo }`) 409 이고 저장하지 않는다. 옛 버전을 기준으로 저장하려면 `allowHistoricalBase: true` 를 보낸다(사용자가 그 버전을 직접 고른 저장만 보낸다. 서버는 버전 번호로 짐작하지 않고, `latestVersionNo` 는 화면이 미리보기 때 더 새 버전이 있었는지 알리는 데만 쓴다). 결과가 최신 버전과 같으면(다시 보낸 저장 등) 지금처럼 `duplicate` 다. `expectedBase` 를 보내면 `dryRun` 에서는 지문만 대조한다. `SET SQL_MODE` 없이 만든 루틴에는 기준 버전 루틴의 SQL_MODE 최빈값을, 기록이 없으면 MySQL 기본 모드를 붙인다) | admin, dba |
| GET | `/versions/:id/derivation` (ALTER 적용으로 만든 버전의 기준 버전·스크립트) | 로그인 |
| GET | `/diff?base=&target=` | 로그인 |
| PUT | `/diff/renames` | admin, dba |
| GET | `/objects/:id/history` | 로그인 |
| POST | `/migrations` (JSON: `fromSchemaId`, `toSchemaId`, `filename`, `source`, `note?`, 파싱 경고를 함께 돌려줌) · DELETE `/migrations/:id` | admin, dba |
| GET | `/migrations?from=&to=`, `/migrations/:id/source`, `/migration-flow?base=&target=` | 로그인 |

역할: `admin`(계정 관리 포함 전부), `dba`(데이터 변경 전부), `viewer`(읽기 전용). `PUT /diff/renames`(rename 매핑 저장)는 admin·dba 만 할 수 있습니다. 모든 라우트는 로그인·권한을 본문을 파싱하기 전에 확인하므로, 익명 요청은 401, viewer 는 403 을 본문(JSON·업로드 multipart)을 읽기 전에 받습니다. BASE 와 TARGET 이 같은 버전이면 400 입니다.

전환 매핑은 Schema 쌍(As-Is → To-Be)에 붙습니다. 같은 쌍에 다시 올리면 리비전이 늘고, BASE 버전이 From Schema, TARGET 버전이 To Schema 에 속하면 최신 리비전이 자동 적용됩니다. BASE·TARGET 이 반대이면 역쌍의 DMS 매핑과 수동 rename 을 뒤집어 rename 으로 반영해 되돌리기 DDL 에도 RENAME 이 나옵니다(그 쌍에 저장된 수동 매핑이 있으면 그것을 쓰고, 그 쌍에 저장한 적이 없을 때만 — 빈 목록 저장도 저장입니다 — 역쌍에 저장된 수동 매핑을 뒤집어 `reversed: true` 로 돌려줌. 컬럼·인덱스 rename 의 테이블은 뒤집은 수동 테이블 rename, 없으면 DMS 테이블 rename 으로 대응시킴. 역쌍 diff 에서 실제로 적용된 rename 만 뒤집음). 수동 테이블 rename 이 DMS 테이블 rename 을 덮으면 DMS 컬럼·인덱스 rename 의 테이블도 최종 테이블 대응으로 옮깁니다. 전환 표는 정방향 쌍에서만 만듭니다. `GET /diff` 의 `renames` 항목에는 `source: 'dms' | 'manual'` 이 붙습니다. `PUT /diff/renames` 는 수동 rename 만 저장하며, DMS 에서 온 rename 과 같은 항목은 500개 한도를 적용하기 전에 서버가 거릅니다. 같은 이름으로 가는 매핑이 둘 이상(그중 수동 매핑 포함)이면 400 으로 거부합니다.

### PostgreSQL

- JSON 응답은 PostgreSQL 일 때만 `"dialect": "postgresql"` 을 싣습니다: `GET /tree` 의 Database 객체, `VersionMeta`, `GET /diff` 의 `diff`·`baseModel`·`targetModel`. MySQL 응답에는 `dialect` 키가 없고 바뀌지 않았습니다.
- Database 의 dialect 는 첫 업로드가 정하고 바꿀 수 없습니다(`PATCH /databases/:id` 가 받지 않습니다). `POST /databases` 는 선택 필드 `dialect`(기본 `mysql`)를 받습니다: API 로 `dialect` 없이 만든 Database 는 MySQL 이라 PostgreSQL 업로드가 거부됩니다. `.tdm` 내보내기·가져오기가 dialect 를 함께 옮기고, PostgreSQL 지원 이전에 내보낸 `.tdm` 은 MySQL 로 들어옵니다.
- 업로드 거부는 HTTP 오류가 아닙니다: `POST /uploads` 는 200 으로 답하고 파일마다 `{ status: 'error', message }` 를 줍니다. 메시지는 다음과 같습니다:
  - `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요` / `이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요`, `PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({x})과 같아야 합니다`, 거부하는 PostgreSQL 파일(`.md`, `.cross-schema-fk.sql`, td-export 0.1.53 이하).
- 새로 생긴 400 응답:
  - `GET /diff`, `PUT /diff/renames`: `MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다`, `PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({a} ↔ {b})`.
  - `POST /versions/:id/alter`, `GET /versions/:id/alter-defaults`: `ALTER 적용은 MySQL 버전에서만 할 수 있습니다`.
  - `POST /migrations`, `GET /migration-flow?base=&target=`: `DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다`.
- `/* PostgreSQL database dump complete */` 끝 표시가 없는 PostgreSQL TARGET 은 완전하지 않아, 없어진 객체의 삭제 문장이 `[수동 확인 필요]` 주석으로 나옵니다.

## 테스트

```bash
cargo test -p tdm-server        # 0.1.x Node 서버와의 골든 대조(testdata/golden) 포함
cargo clippy -p tdm-server --all-targets -- -D warnings
```
