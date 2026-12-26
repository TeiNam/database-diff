# 개발

[English](development.md) · **한국어** · [README 로 돌아가기](../README.ko.md)

## 구조

| 패키지 | 역할 |
|---|---|
| `packages/core` | 파서·프린터·diff·DDL 생성·ALTER 적용. Rust core를 WebAssembly로 빌드해 넣고 TypeScript 타입·래퍼를 둠 (런타임 의존성 0, 웹에서 씀) — [README](../packages/core/README.md) |
| `crates/` | Rust core(`tdm-core`)와 WebAssembly 바인딩(`tdm-core-wasm`). `npm run build:wasm`이 `packages/core`에 넣음 |
| `crates/tdm-server` | Rust API 서버(axum + SQLite), 인증, 업로드, 빌드된 웹 서빙. `tdm-core`를 직접 부름 — [README](../crates/tdm-server/README.ko.md) |
| `apps/web` | React 화면 (트리, GitHub 스타일 diff, DDL, 업로드, 이력, 계정) |
| `apps/desktop` | Tauri 데스크톱 앱. `tdm-server`와 웹을 창 하나에서 돌리고 트레이·데이터 폴더를 맡음. 따로 둔 Cargo workspace(`src-tauri`) — [데스크톱 앱](desktop.ko.md) |
| `docker/` | Dockerfile, compose.yaml |

## 개발

```bash
COOKIE_SECURE=false cargo run -p tdm-server -- serve   # API (127.0.0.1:3000, HTTP 개발용 쿠키)
npm run dev:web      # Vite (http://localhost:5173, /api 는 3000으로 프록시)
npm test             # 워크스페이스 전체 테스트 (Rust 테스트는 아래 cargo test)
npm run typecheck
npm run build:wasm   # Rust core → WebAssembly (packages/core/wasm). 위 스크립트는 먼저 실행하고, -w 스크립트 전에는 직접 실행
cargo test --workspace            # Rust 테스트: core, 그리고 0.1.x와의 골든 대조를 포함한 서버 (CI는 cargo fmt --check, cargo clippy도 실행)
npm run test:mysql -w @tdm/core   # 생성 DDL과 ALTER 적용 결과를 MySQL 8.0/8.4 컨테이너에서 실제로 적용해 검증 (Docker 필요)
                                  #   (포트는 MYSQL80_PORT / MYSQL84_PORT 로 변경, 기본 33080 / 33084)
TD_EXPORT=/path/to/td-export npm run test:pg -w @tdm/core   # 생성 DDL을 PostgreSQL 13/17/18 컨테이너에서 실제로 적용해 검증
                                  #   (Docker 와 td-export 0.1.59 바이너리 필요: TD_EXPORT 또는 PATH. PG_IT=1 이 없으면 건너뜀)
                                  #   (포트는 PG13_PORT / PG17_PORT / PG18_PORT 로 변경, 기본 55613 / 55617 / 55618, 127.0.0.1 에만 열림)
```

## CI

`main`으로 가는 PR마다 타입 검사·테스트·빌드와 MySQL·PostgreSQL DDL 테스트를 돌립니다. 머지하면 제품 버전을 계산해 그 커밋에 태그 두 개를 붙입니다: `vX.Y.N`(서버)과 `desktop-vX.Y.N`(데스크톱 앱). 문서(`*.md`, `docs/`)·`LICENSE`·`.gitignore`만 바뀌면 버전을 만들지 않습니다.

`vX.Y.N` 태그가 GitHub Actions의 `docker` 워크플로를 시작합니다. `linux/amd64` 이미지를 한 번 띄워 healthy가 되는지 확인하고, 그 버전을 붙인 Docker 이미지(`linux/amd64`, `linux/arm64`)를 GHCR에 올린 뒤 `desktop` 워크플로를 부릅니다. GitHub Release는 데스크톱판만 만듭니다. 어떤 버전을 다시 빌드하려면 워크플로를 직접 실행하면서(`workflow_dispatch`) 그 태그를 고릅니다.

`latest`는 그 커밋이 아직 `main`의 HEAD일 때만 옮깁니다. `X.Y` 이미지 태그는 그 버전이 원격 `vX.Y.*` 태그 중 가장 큰 패치일 때만 옮기고, `X.Y.Z`와 짧은 SHA 태그는 항상 올립니다. 원격의 `vX.Y.Z` 태그가 다른 커밋을 가리키면 image 잡이 push 전에 실패합니다.

**버전 규칙**: `major.minor`는 `apps/web/package.json`에서 가져오고, 패치 번호는 같은 `vX.Y.*` 태그 중 가장 큰 값 + 1입니다(처음은 0). 계산은 `scripts/next-version.mjs`가 합니다. 마이너·메이저를 올리려면 `apps/web/package.json`의 version을 바꾸면 됩니다. 상단·푸터에 보이는 버전은 빌드 때 넣은 값(`APP_VERSION`)이고, 로컬 빌드는 git 태그로 정합니다(`scripts/local-version.mjs`). 태그가 붙은 커밋이면 `0.1.2`, 태그 뒤로 커밋이 3개 더 있으면 `0.1.2-dev+3.44e9b27`(커밋하지 않은 변경이 있으면 끝에 `.dirty`), git이나 태그가 없으면(예: 로컬 `docker compose` 빌드) `<package.json 버전>-dev`로 표시됩니다. `v*` 태그를 직접 푸시하면(형식은 `vX.Y.Z`) 새 버전을 만들지 않고 그 태그 버전으로 이미지를 빌드합니다.

**데스크톱 앱**: `docker` 워크플로가 `v*` 태그의 이미지를 올린 뒤 같은 버전으로 `desktop` 워크플로를 부르므로, 서버판 버전이 나올 때마다 데스크톱판이 릴리즈됩니다. `desktop` 워크플로는 웹을 한 번 빌드하고, 데스크톱 crate의 `cargo fmt --check`·clippy·테스트를 돌린 뒤(루트 workspace에 들어 있지 않음), macOS dmg는 `macos-26`에서, Windows 설치 파일은 `windows-latest`에서 빌드합니다. 두 파일은 `desktop-vX.Y.Z` Release에 올리고, 이 Release를 latest로 둡니다. 다시 실행하면 파일을 바꿔 올립니다. 직접 실행(`workflow_dispatch`)할 수도 있습니다. `main`에서는 그 커밋의 `vX.Y.Z` 태그로 버전을 정하고(태그가 없으면 실패합니다), 다른 브랜치나 태그에서는 버전 `0.0.0`으로 빌드해 워크플로 아티팩트로만 남깁니다.
