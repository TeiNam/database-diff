# 서버 운영

[English](server.md) · **한국어** · [README 로 돌아가기](../README.ko.md)

Docker, 로컬 빌드, 백업, 업그레이드, 권한.

## Docker로 실행

```bash
docker compose -f docker/compose.yaml up -d --build      # http://127.0.0.1:3000 (이 호스트에서만)
docker compose -f docker/compose.yaml exec -it app \
  tdm-server create-admin admin                                 # 최초 관리자 (비밀번호 프롬프트)
```

README 의 Quick Start 는 올려 둔 이미지를 `docker run` 으로 띄웁니다. 이 절은 저장소를 클론해 이미지를 직접 빌드하고 Compose 로 띄우는 방법입니다.

- 이미지에는 Rust 서버 실행 파일(`tdm-server`)과 빌드된 웹만 들어 있습니다. 이전 Node.js 이미지와 같은 uid·gid 1000으로 실행하므로 기존 `tdm-data` 볼륨에도 그대로 씁니다.
- 데이터(SQLite)는 `tdm-data` 볼륨의 `/data`에 저장됩니다.
- 빌드된 이미지는 GHCR에도 올라갑니다: `docker pull ghcr.io/teinam/database-diff:latest`. 레포 이름을 바꾸면서 v0.2.2부터 이 이름으로 올립니다. 예전 이름 `ghcr.io/teinam/database-diff-manager`는 삭제했으므로, 그 이름을 쓰던 서버는 이미지 주소를 새 이름으로 바꾸세요(데이터 볼륨은 그대로 씁니다).
- compose 파일은 포트를 `127.0.0.1`에만 열고, 이 호스트에서 HTTP로 직접 접속하도록 `COOKIE_SECURE=false`를 둡니다. LAN에 열려면 HTTPS 리버스 프록시를 앞에 두고 `COOKIE_SECURE`를 지운 뒤(기본 `true`), 필요하면 `TRUST_PROXY`를 설정하세요.
- 브라우저는 core를 WebAssembly로 실행합니다. 서버의 Content-Security-Policy는 `script-src`의 `'wasm-unsafe-eval'`로 이를 허용합니다. 앞단 프록시가 이 값 없는 정책을 더하거나 바꾸면, 또는 브라우저에서 WebAssembly를 끄면 웹 화면이 뜨지 않습니다.

## 로컬 실행 (Node.js 22.22+, Rust)

서버(`tdm-server`)와 core는 Rust로 작성했습니다. 웹은 core를 WebAssembly(`@tdm/core`)로 실행하고, Node.js는 웹을 빌드·테스트할 때만 씁니다. 로컬 빌드에는 다음이 필요합니다.

- [rustup](https://rustup.rs)으로 설치한 Rust. 툴체인 버전은 `rust-toolchain.toml`에 고정되어 있고, 처음 쓸 때 rustup이 설치합니다(또는 저장소에서 `rustup toolchain install` 실행).
- `crates/tdm-core-wasm/Cargo.toml`에 고정한 버전의 wasm-bindgen-cli: `cargo install wasm-bindgen-cli --version 0.2.130 --locked`

```bash
npm install
npm run build                                              # 웹 빌드 (apps/web/dist)
cargo run --release -p tdm-server -- create-admin admin    # 최초 관리자 (터미널에서 비밀번호 입력)
COOKIE_SECURE=false WEB_DIST=apps/web/dist cargo run --release -p tdm-server -- serve   # http://127.0.0.1:3000
```

모두 저장소 루트에서 실행합니다. 데이터는 그 아래 `data/tdm.db`(`DATA_DIR`)에 저장됩니다. 0.1.x의 로컬 설치는 데이터가 `apps/server/data`에 있으니 `DATA_DIR=apps/server/data`로 지정하거나 폴더를 옮기세요.

루트 스크립트(`npm run build`, `npm test`, `npm run typecheck`, `npm run dev:web`)는 WebAssembly를 먼저 빌드합니다(`npm run build:wasm`). `npm test -w @tdm/core` 같은 워크스페이스 스크립트를 돌리기 전에는 `npm run build:wasm`을 직접 실행하세요.

환경변수(`HOST`, `PORT`, `DATA_DIR`, `COOKIE_SECURE`, `WEB_DIST`, `TRUST_PROXY`)와 API 목록은 [crates/tdm-server/README.ko.md](../crates/tdm-server/README.ko.md)에 있습니다.

## 백업

데이터는 WAL 모드의 SQLite 파일 하나입니다. 서버가 실행 중이면 최근 커밋이 아직 `tdm.db-wal` 에 있을 수 있으므로 **`.db` 파일만 복사하면 안 됩니다** — 데이터가 빠지거나 깨진 사본이 될 수 있습니다. 대신 백업 명령을 쓰세요. `VACUUM INTO` 로 한 시점의 일관된 스냅샷을 만들며, 서버가 실행 중이어도 안전합니다.

```bash
# Docker
docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-$(date +%Y%m%d).db
docker compose -f docker/compose.yaml cp app:/data/backup-$(date +%Y%m%d).db .   # 볼륨 밖으로 꺼내기

# docker run 으로 띄운 경우 (Quick Start)
docker exec database-diff tdm-server backup /data/backup-$(date +%Y%m%d).db
docker cp database-diff:/data/backup-$(date +%Y%m%d).db .

# 로컬 (저장소 루트에서)
cargo run --release -p tdm-server -- backup ./backup-$(date +%Y%m%d).db
```

이미 있는 파일은 덮어쓰지 않습니다. 백업 파일은 비밀번호·세션 해시가 들어 있어 소유자만 읽고 쓰게(0600) 만듭니다. 복원할 때는 서버를 멈추고 `tdm.db` 를 백업 파일로 바꾼 뒤 남아 있는 `tdm.db-wal`·`tdm.db-shm` 을 지웁니다. 더 새 버전이 만든 DB 로는 서버가 기동하지 않습니다(구 버전 이미지로 내려간 경우 등). 그때는 그 구 버전에서 받아 둔 백업으로 복원하세요.

## 0.1.x에서 올리기

0.2는 Node.js 서버를 Rust 서버(`tdm-server`)로 바꿨습니다. 기존 `tdm.db`와 계정을 그대로 열고, API·쿠키·저장 데이터·`.tdm` 파일도 호환됩니다(저장된 DMS 매핑 원문은 예외이니 마지막 항목을 보세요. 0.1.x 서버에서 뜬 응답 `testdata/golden`과 대조해 확인). 올리기 전에 백업하세요. 운영자가 알아차릴 수 있는 차이는 다음과 같습니다.

- **로컬 설치**: 서버를 저장소 루트에서 실행하므로 `DATA_DIR` 기본값이 그 아래 `data/`이고, `WEB_DIST=apps/web/dist`를 지정해야 합니다(로컬 실행 참고). 0.1.x는 데이터를 `apps/server/data`에 두었습니다.
- **로그인 상태를 엄격하게 읽음**: `disabled` 값이 0이 아닌 계정은 비활성으로 보고, 만료 시각을 읽을 수 없는 세션은 만료로 보고 지웁니다. 앱이 쓰는 값에는 영향이 없고, DB를 손으로 고친 경우에만 해당합니다.
- **`TRUST_PROXY`**: 0.1.x가 목록에서 받던 옛 IPv4 형식(`127.1`, 8진 `0177.0.0.1`)이 있으면 서버가 기동하지 않습니다. 점 네 개의 10진 형식으로 쓰세요.
- **느리거나 잘못된 요청**: 72초 안에 요청 헤더를 다 보내지 않은 클라이언트는 응답 없이 연결이 끊깁니다(keep-alive 연결은 쉬기 시작한 때부터 잽니다). 0.1.x는 408을 보냈습니다. 너무 큰(431)·잘못된(400) 요청은 JSON 대신 빈 본문을 받습니다.
- **헬스체크**: 이미지의 `HEALTHCHECK`(`tdm-server healthcheck`)는 `PORT`를 서버와 같은 규칙으로 읽으므로 `" 80 "` 같은 값에서 더는 unhealthy가 되지 않습니다.
- **create-admin**: 명령은 `tdm-server create-admin <username>`이고 사용법 문구도 그렇게 나옵니다. Unix 계열에서만 동작합니다. 비밀번호 프롬프트에서 입력이 끝나면 `취소되었습니다`를 내고 exit 1입니다(0.1.x는 아무 말 없이 exit 0). 프롬프트가 밖에서 온 신호(`kill`)로 끝나면 터미널이 raw 모드로 남으니 `stty sane`을 실행하세요. 프롬프트에서 Ctrl-C를 누르면 취소하고 터미널을 되돌립니다.
- **종료**: 종료 중 503이 없습니다. 서버는 새 연결을 받지 않고 처리 중인 요청을 끝낸 뒤 내려갑니다. 헤더를 보내다 멈춘 클라이언트처럼 끝나지 않는 연결이 있으면 Docker의 stop 제한 시간(Docker Engine 기본 10초, Docker Desktop 29.10 실측 3초)이 지나 컨테이너가 강제 종료되고, 커밋된 데이터는 WAL에 남습니다.
- **저장된 DMS 매핑 원문**: 0.2 파서는 짝이 없는 서로게이트 이스케이프(예: `\ud800`), 128 단계를 넘는 중첩, 범위를 벗어난 숫자를 거부합니다. 0.1.x 는 이런 원문을 받은 그대로 저장했고, 0.2 에서 읽으면 500 으로 실패합니다. 그 쌍의 diff(`GET /api/diff`)와 전환 흐름(`GET /api/migration-flow`)이 막히고 로그에 level 50 으로 `JSON 형식이 아닙니다` 가 남습니다(`GET /api/migrations/:id/source` 는 그대로 200). 해당 행은 `SELECT migration_id FROM migration_mapping_sources WHERE source GLOB '*\[uU][dD][89a-fA-F][0-9a-fA-F][0-9a-fA-F]*';` 로 찾습니다(짝이 맞는 이스케이프도 걸리므로 나온 행을 하나씩 확인하세요. 깊이와 큰 숫자는 이렇게 찾을 수 없고 실제 DMS 파일에는 없습니다). 고치려면 `GET /api/migrations/:id/source` 로 원문을 받아 고친 뒤, 매핑을 지우고 다시 올립니다.

손상된 DB·손으로 꾸민 파일 같은 가장자리까지 모든 차이는 [server-0.2-differences.md](server-0.2-differences.md)에 있습니다.

## 권한

| 작업 | admin | dba | viewer |
|---|---|---|---|
| 조회·비교·DDL 복사/다운로드·HTML 리포트 내보내기 | O | O | O |
| rename 매핑 저장 (모든 사용자의 diff 결과에 반영) | O | O | — |
| 업로드, ALTER 적용, Database 생성·수정·삭제, 버전·Schema 삭제 | O | O | — |
| Database 내보내기·가져오기 | O | O | — |
| DMS 전환 매핑 올리기·삭제 | O | O | — |
| 계정 관리 | O | — | — |

viewer 는 읽기 전용입니다. rename 후보는 보이지만 처리·해제는 dba 나 admin 만 할 수 있습니다.

Schema·Database 삭제는 이름을 직접 입력해야 진행되며, 그 아래 모든 버전과 객체 이력이 함께 지워집니다.
