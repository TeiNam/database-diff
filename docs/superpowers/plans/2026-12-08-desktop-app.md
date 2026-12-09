# 3단계: Tauri 데스크톱판 — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `tdm-server` 를 프로세스 안에서 돌리는 Tauri v2 데스크톱 앱을 만든다. 평소에는 로그인 없는 로컬 앱이고, 설정에서 서버를 켜면 같은 네트워크의 개발자가 브라우저로 로그인해 쓴다.

**Architecture:**
- `tdm-server` 에 데스크톱 모드를 더한다.
  - 로컬 리스너(`127.0.0.1`, 로그인 없음, 로컬 사용자 = admin)와 LAN 리스너(`0.0.0.0`, 서버판과 같은 로그인)다.
  - 두 리스너는 DB·캐시를 함께 쓴다.
- `apps/desktop/src-tauri`(Tauri 셸)는 데이터 폴더·창·트레이·수명만 맡는다.
  - 창은 로컬 리스너 주소를 연다.
  - 웹→Rust IPC 는 쓰지 않는다.
- 웹은 같은 React 앱이다. `GET /api/auth/me` 의 `desktop` 필드로 데스크톱 화면을 고른다.

**Tech Stack:**
- tauri 2.13.0(feature `tray-icon`), tauri-build 2.8.0, @tauri-apps/cli 2.13.0
- tauri-plugin-single-instance 2.5.5, tauri-plugin-opener 2.7.3(free fn 만), if-addrs 0.16.0
- 판은 작업 때 `cargo add`·`npm view` 로 다시 확인해 최신 안정판을 쓴다. npm 의 `next` 태그(3.0 alpha)는 쓰지 않는다.

**Spec:** docs/superpowers/specs/2026-12-08-rust-rewrite-design.md (§6). 정찰: `.superpowers/sdd/rust-port-recon/desktop.md`(이하 "정찰"). 서버 계약: docs/superpowers/plans/2026-12-08-rust-server.md.

## Global Constraints

- **서버판은 바뀌지 않는다.** 서버 모드의 응답·헤더·쿠키는 2단계 그대로다. 2단계의 모든 Rust 테스트와 골든 대조가 그대로 통과해야 한다.
- **보안**(설계 §2 반목표, §6.2·6.3)
  - 로컬 리스너는 `127.0.0.1` 에만 연다.
  - LAN 리스너는 사용자가 켤 때만 `0.0.0.0:<포트>` 에 연다. 앱은 늘 꺼진 상태로 시작한다.
  - 로컬 리스너의 처리 순서는 Host 검사 → 실행 토큰 쿠키 → 기존 CSRF → 라우트다.
  - LAN 리스너
    - `/api/desktop/*` 가 없다. 실행 토큰과 로컬 사용자를 절대 쓰지 않는다.
    - 쿠키에 Secure 가 없다. HSTS·upgrade-insecure-requests 도 끈다(`COOKIE_SECURE=false` 와 같은 헤더). HTTP 는 사용자 결정이다(2026-12-08).
    - `TRUST_PROXY` 는 끈다.
  - 세션은 앱 시작 때, LAN 을 끌 때, `RunEvent::Exit` 때 모두 지운다.
  - `#![forbid(unsafe_code)]` 를 tdm-desktop 에도 둔다.
- **쓰지 않는 것**: tauri-plugin-dialog, `@tauri-apps/api`, IPC command, capability 파일, 커스텀 스킴, tauri-action. tauri-plugin-opener 는 `open_url` 함수만 부르고 `.plugin()` 으로 등록하지 않는다(정찰 B4).
- **이름**
  - productName `Database Diff`(`apps/web/src/meta.ts` 의 `APP_NAME`)
  - identifier `io.github.teinam.database-diff-manager`. 데이터 폴더 이름이 되므로 출시 뒤 바꾸지 않는다.
- **데이터**: `app_local_data_dir()` 아래 `tdm.db`·`desktop.json`·`logs/` 다(판정 D5).
- **문구**: 이 계획에 적은 한국어 문구는 바이트까지 그대로 쓴다.
- **테스트**
  - 서버 데스크톱 모드 테스트는 `crates/tdm-server/tests/desktop_*.rs` 에 둔다(oneshot, 2단계 `tests/common`).
  - 웹 테스트는 vitest 다. Tauri 셸은 순수 함수만 `#[cfg(test)]` 로 시험한다.
  - LAN 리스너 테스트는 `127.0.0.1` 에 bind 한다. 테스트가 0.0.0.0 을 열지 않는다.
- **검증 명령**(저장소 루트)
  - Rust: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`
  - 데스크톱 crate: `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml`, `cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings`
  - npm: `npm run typecheck`, `npm test`, `npm run build`
- **커밋 메시지**: `<type>: <한국어 설명>`. 작성자 표기는 넣지 않는다.
- **작업 위치**
  - `.worktrees/desktop-t<N>`(브랜치 `feat/desktop-t<N>`)에서 일한다. 바탕은 그때의 `feat/desktop-app` 이다.
  - push 하지 않는다.

## 판정 (정찰 결과에 대한 결정)
- **D1 창 주소**: `WebviewWindowBuilder::new(app, "main", WebviewUrl::External(실행 URL))` 다(정찰 B2). axum 은 Tauri 기본 tokio 런타임(`tauri::async_runtime`)에서 돈다.
- **D2 확인창은 웹의 비동기 모달로 바꾼다**(정찰 R1, B6 대책 2).
  - macOS WKWebView 는 `confirm`·`prompt`·`alert` 를 처리하지 않는다.
  - 네이티브 패널 주입은 wry 내부 클래스에 `unsafe` 로 메서드를 붙여야 하고, 실기로만 검증된다. 모달은 모든 웹뷰에서 같게 동작하고 jsdom 으로 시험된다.
  - 서버판 화면도 모달이 된다. 확인해야 실행된다는 동작은 같다.
- **D3 실행 토큰**
  - 로컬 리스너는 실행마다 만드는 32바이트 난수 토큰을 쿠키로 요구한다. 같은 PC 의 다른 OS 사용자나 프로세스가 `127.0.0.1` 로 admin 권한을 얻지 못하게 하려는 것이다.
  - 설계 §6.2 에 더한 보강이다(설계에 적는다).
  - 창은 `GET /api/desktop/launch?token=<hex>` 로 열고, 서버가 쿠키를 심은 뒤 `/` 로 보낸다.
- **D4 로컬 포트**: `desktop.json` 의 `localPort` 를 먼저 시도하고, 쓸 수 없으면 OS 가 고른 빈 포트를 쓴다. origin 이 실행마다 바뀌면 localStorage 가 지워지기 때문이다(정찰 R3).
- **D5 데이터 폴더**: `app_data_dir()` 가 아니라 `app_local_data_dir()` 를 쓴다. Windows 로밍 프로필이 SQLite 파일을 동기화하지 않게 하려는 것이다. macOS 에서는 두 경로가 같다(정찰 B7).
- **D6 WebView2**: 설치 모드는 기본값 `downloadBootstrapper` 다. 오프라인 PC 는 README 에서 Evergreen Standalone 설치를 안내한다. 오프라인 설치본은 +127MB 라 "가벼움" 목표와 맞지 않는다.
- **D7** 창이 없을 때 트레이 "서버 끄기"를 누르면 앱도 끝난다(설계 §6.4 "서버가 꺼져 있으면 앱이 끝난다").
- **D8** macOS Cmd+Q 는 막을 수 없다. 세션 정리는 `RunEvent::Exit` 와 시작 시점 두 곳에서 한다(정찰 R7).
- **D9 내려받기**
  - macOS 에만 `on_download(|_, _| true)` 를 둔다. 목적지는 기본값인 다운로드 폴더다.
  - Windows 는 WebView2 기본 동작을 쓴다.
  - 웹 `download.ts` 는 blob URL 을 `REVOKE_DELAY_MS = 60_000` 뒤에 해제한다(정찰 R4).
- **D10** macOS `Info.plist` 에 `NSAppTransportSecurity.NSAllowsLocalNetworking = true` 와 `NSDownloadsFolderUsageDescription` 을 넣는다(정찰 R2).
- **D11 CI**: 러너는 `macos-15`(arm64)·`windows-latest` 다. 릴리즈는 `gh release create desktop-vX.Y.Z --latest=false` 다(정찰 B9).
- **D12 workspace 분리**: tdm-desktop 은 자기 `[workspace]` 를 가진 별도 workspace 다(Cargo.lock·target 따로).
  - 루트 workspace 에 넣으면 Linux CI·Docker 가 WebKitGTK 없이 빌드하다 깨진다.
  - release profile 은 루트와 같게 둔다(lto, codegen-units 1, opt-level "s", scrypt 계열은 3). 여기에 `strip = true` 를 더한다.
- **D13 로컬 사용자**
  - `password_hash` 에 `!local` 을 넣는다. scrypt 형식이 아니므로 verify 가 늘 false 다. 로컬 사용자는 이 표시로 찾는다.
  - 이름은 다음 후보 가운데 처음 비어 있는 것이다: OS 사용자 이름(macOS `USER`, Windows `USERNAME`. UsernameSchema 를 통과할 때만) → `desktop` → `desktop2`, `desktop3`, …
  - 역할은 admin 이다.
- **D14 LAN 의 admin 로그인**: verify 는 그대로 돌리고(시간을 맞춘다), role 이 admin 이면 잘못된 계정과 같은 401 을 낸다.
- **D15 접속 주소**: `if_addrs::get_if_addrs()` 에서 IPv4 이고 loopback·link-local 이 아닌 것을 `{ name: 인터페이스 이름, url: "http://<ip>:<포트>" }` 로 낸다.
- **D16 그 밖**
  - Dock 은 기본값이다. Dock 을 누르면(`RunEvent::Reopen`) 창을 다시 만든다.
  - 트레이 아이콘은 `app.default_window_icon()` 을 쓴다.
  - App Nap 대응은 하지 않는다(미확인, 후속 과제).

## Review Focus
1. 시작 직후나 서버를 끈 뒤에 loopback 밖에서 listen 하는 것이 없는가. 끄면 포트가 닫히고 세션이 없어지는가 → Task 2 의 LAN 시작·정지 테스트, Task 5 의 `lsof` 확인
2. 로그인 없는 로컬 경로가 LAN 에서 닿지 않는가.
   - LAN 요청이 Host 를 `127.0.0.1:<로컬 포트>` 로 속여도 로컬 사용자가 되지 않아야 한다.
   - 토큰이 없거나 Host 가 다른 로컬 요청은 403 이어야 한다.
   - → Task 2
3. 계정: LAN admin 로그인 불가, 데스크톱에서 admin 생성 불가, 로컬 사용자 수정·삭제 불가, LAN 이 꺼져 있으면 users API 거부 → Task 2
4. 확인 없이 지워지는 경로가 없는가. 모달에서 취소하면 DELETE 요청이 나가지 않아야 한다. 확인창을 Promise 로 바꿔 `confirm() && mutate()` 가 늘 참이 되는 일이 다시 생기지 않아야 한다 → Task 1
5. 창·트레이 수명
   - 서버를 켜 둔 채 창을 닫으면 트레이에 남는다. 꺼 둔 채 닫으면 앱이 끝난다.
   - 창이 없을 때 트레이 "서버 끄기"를 누르면 앱이 끝난다.
   - 앱은 하나만 뜬다.
   - → Task 4 의 결정 함수 테스트, Task 5 의 실기 확인

## 실행 순서
| 묶음 | Task | 선행 |
|---|---|---|
| W1 | 1 | - (웹만) |
| W2 | 3 | 1 (같은 화면 파일) |
| W3 | 2 | **2단계 완료** |
| W4 | 4 | 2 |
| W5 | 5 | 4 |

---

### Task 1: 웹 — 비동기 확인창과 내려받기 해제 지연

**Files:**
- Create: `apps/web/src/lib/dialogs.ts`, `apps/web/src/layout/DialogHost.tsx`, `apps/web/test/dialogs.test.tsx`
- Modify
  - `lib/confirm-name.ts`, `pages/HistoryPage.tsx`, `pages/HomePage.tsx`, `features/migration/MigrationRevisions.tsx`, `pages/UsersPage.tsx`, `lib/download.ts`, 앱 루트(`main.tsx` 나 `App.tsx`)
  - 확인창을 흉내 내던 테스트: `test/pages.test.tsx`, `test/migration-tab.test.tsx`, `test/alter-dialog.test.tsx`
- 정찰: A2, A3

**Interfaces:**
- `askConfirm(message: string): Promise<boolean>`
- `askText(message: string, options?: { password?: boolean }): Promise<string | null>`
- `notify(message: string): Promise<void>`
- `confirmByName(...)` 는 `Promise<boolean>` 을 돌려준다. 호출처는 `if (!(await confirmByName(...))) return;` 이다.
- 문구
  - 메시지는 지금 `confirm`·`prompt`·`alert` 에 넘기던 문자열 그대로다.
  - 버튼은 `확인`·`취소` 다. `notify` 는 `확인` 하나다.
  - Escape 와 바깥 클릭은 `취소` 다.
- 모달은 한 번에 하나만 뜨고, 뒤 요청은 줄을 선다. `hooks/useDialog.ts`(`useDialogFocus`·`trapTab`·`useBackdropClose`)를 쓴다.
- UsersPage 의 새 비밀번호 입력은 `askText(…, { password: true })` 다(입력칸 `type="password"`).
- Task 가 끝나면 `apps/web/src` 에서 `window.confirm`·`window.prompt`·`window.alert` 를 grep 한 결과가 0건이어야 한다.

- [ ] **Step 1**: 실패하는 테스트를 쓴다.
  - `askConfirm`: `확인` 이면 true, `취소`·Escape 면 false 다.
  - 버전 삭제: 취소하면 DELETE 요청이 없고, 확인하면 DELETE 가 한 번 나간다(Review Focus 4).
  - `confirmByName`: 이름이 다르면 `notify` 를 띄우고 false 다.
  - 비밀번호 재설정: 입력칸이 `type="password"` 이고, 빈 값이면 요청이 없다.
  - `downloadBlob`: `revokeObjectURL` 은 60,000ms 뒤에 불린다(가짜 타이머).
- [ ] **Step 2**: 구현하고 기존 테스트의 `window.confirm` 흉내를 모달 조작으로 바꾼다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: 웹 확인창을 비동기 모달로 바꾼다"`

### Task 2: 서버 — 데스크톱 모드

**Files:**
- Create: `crates/tdm-server/src/desktop/{mod.rs,local_user.rs,launch.rs,lan.rs,routes.rs,config_file.rs,addresses.rs}`, `crates/tdm-server/tests/{desktop_local,desktop_lan,desktop_users}.rs`
- Modify: `src/app.rs`(`build_app` 에 리스너 종류), `src/auth/*`(로컬 신원, LAN admin 거부), `src/routes/auth.rs`(`me.desktop`), `src/routes/users.rs`, `src/repos/users.rs`(로컬 사용자), 세션 repo(전부 지우기)
- 정찰: A1, A6, B8

**Interfaces:**
- `pub enum Listener { Server, DesktopLocal(Arc<DesktopState>), DesktopLan(Arc<DesktopState>) }`
- `build_app(ctx: AppContext, listener: Listener) -> Router`. `Listener::Server` 는 2단계 동작 그대로다.
- `ensure_local_user(db: &Db, os_username: Option<&str>) -> Result<i64, AppError>`: 판정 D13 을 따른다.
- `delete_all_sessions(db: &Db) -> Result<(), AppError>`
- `LanServer::start(ctx: AppContext, state: Arc<DesktopState>, ip: IpAddr, port: u16) -> Result<LanServer, std::io::Error>`, `LanServer::stop(self)`
  - stop 은 graceful shutdown 을 시작하고 끝을 기다리지 않는다.
  - 데스크톱은 `0.0.0.0` 을, 테스트는 `127.0.0.1` 을 넘긴다.
- `DesktopState` 가 들고 있는 것
  - 로컬 포트, 토큰, 로컬 사용자 id, `desktop.json` 경로
  - `Mutex<Option<LanServer>>`
  - `on_lan_change: Arc<dyn Fn(LanStatus) + Send + Sync>`(Tauri 트레이용). `LanStatus { on: bool, port: u16 }`
- `desktop.json`
  - 내용은 `{ "lanPort": 3000, "localPort": null }` 이다.
  - 읽을 수 없거나 값이 틀리면 기본값을 쓰고 경고 로그를 남긴다.
  - 쓸 때는 임시 파일에 쓴 뒤 rename 한다.
- 로컬 리스너
  - Host 가 `127.0.0.1:<로컬 포트>`·`localhost:<로컬 포트>` 가 아니면 403 `{"error":"허용되지 않은 호스트입니다"}`.
  - `GET /api/desktop/launch?token=<64 hex>`
    - 토큰이 맞으면(상수 시간 비교) `Set-Cookie: tdm_desktop=<토큰>; Path=/; HttpOnly; SameSite=Strict` 와 302 `Location: /`.
    - 틀리면 403 `{"error":"데스크톱 앱 창에서만 열 수 있습니다"}`.
  - 그 밖의 모든 요청은 `tdm_desktop` 쿠키가 토큰과 같아야 한다. 아니면 같은 403 이다.
  - 신원은 늘 로컬 사용자(admin)다. `/api/auth/login`·`/api/auth/logout` 은 없다(404).
  - `GET /api/auth/me` → `{ id, username, role: "admin", desktop: { lanOn } }`
  - `GET /api/desktop/server` → `{ on, port, addresses: [{ name, url }] }`(판정 D15)
  - `PUT /api/desktop/server`
    - 본문은 `{ on: boolean, port?: integer 1..65535 }` 이다. 2단계 검증 계층으로 보고, 틀리면 zod 문구로 400 이다.
    - 켜기에 실패하면 409 `{"error":"포트 <port> 을(를) 열 수 없습니다"}`.
    - 끄면 LAN 을 멈추고 세션을 모두 지운다.
    - 포트는 `lanPort` 로 저장한다. 바뀔 때마다 `on_lan_change` 를 부른다. 응답은 GET 과 같은 모양이다.
  - `/api/users*`
    - LAN 이 꺼져 있으면 409 `{"error":"서버를 켜야 계정을 관리할 수 있습니다"}`
    - 만들거나 바꿀 때 role 이 admin 이면 400 `{"error":"데스크톱에서는 admin 계정을 만들 수 없습니다"}`
    - 대상이 로컬 사용자면 403 `{"error":"로컬 사용자는 바꿀 수 없습니다"}`
- LAN 리스너: Global Constraints 의 LAN 규칙과 판정 D14 를 따른다.

- [ ] **Step 1**: 세 테스트 파일에 실패하는 테스트를 쓴다(위 문구·상태를 그대로 검사).
  - Host 위조: LAN 라우터로 `Host: 127.0.0.1:<로컬 포트>` 를 보내도 `/api/auth/me` 는 401 이다.
  - LAN 에는 `/api/desktop/server` 가 없다(404).
  - `LanServer` 를 `127.0.0.1` 의 빈 포트로 켰다 끄면 그 포트에 연결할 수 없고 세션 수가 0이다.
  - `desktop.json` 이 깨져 있으면 기본값을 쓴다.
  - 서버 모드 테스트 전체가 그대로 통과한다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: 서버에 데스크톱 모드(로컬·LAN 리스너)를 더한다"`

### Task 3: 웹 — 데스크톱 화면

**Files:**
- Create: `apps/web/src/features/desktop/ServerDialog.tsx`, `apps/web/test/desktop.test.tsx`
- Modify: `api/types.ts`, `api/hooks.ts`, `layout/Topbar.tsx`, `pages/UsersPage.tsx`
- 정찰: A1, A6

**Interfaces:**
- 타입·훅
  - `Me` 에 `desktop?: { lanOn: boolean }` 를 더한다.
  - `useDesktopServer()` 는 `GET /api/desktop/server` 를 부른다.
  - `useSetDesktopServer()` 는 `PUT` 을 부르고, 끝나면 `me`·`users` 쿼리를 무효화한다.
- Topbar(`me.desktop` 일 때)
  - 로그아웃 버튼이 없다.
  - `서버` 버튼을 둔다. LAN 이 켜져 있으면 표시는 `서버 켜짐` 이다.
  - 계정 관리 아이콘은 `isAdmin(me) && (!me.desktop || me.desktop.lanOn)` 일 때만 보인다.
- ServerDialog
  - 제목 `서버`, 입력 `포트`(기본 3000), 버튼 `켜기`·`끄기`·`닫기`
  - 목록 제목 `접속 주소`, 각 주소에 `복사`(`copyText`)
  - API 오류는 그대로 보여 준다.
  - 위험 안내(그대로): `서버를 켜면 같은 네트워크의 누구나 로그인 화면에 접속할 수 있습니다. 암호와 세션, DDL 은 암호화되지 않은 HTTP 로 오갑니다. 믿을 수 있는 네트워크에서만 켜세요.`
  - 대화상자는 `hooks/useDialog.ts` 를 쓴다.
- UsersPage(`me.desktop` 일 때)
  - 역할 선택지에서 admin 을 뺀다.
  - LAN 이 꺼져 있으면 안내 `서버를 켜면 계정을 관리할 수 있습니다.` 를 보여 주고 목록을 부르지 않는다.
- 서버판(`desktop` 없음)의 화면은 바뀌지 않는다.

- [ ] **Step 1**: 실패하는 테스트를 쓴다.
  - 서버판: Topbar 에 로그아웃이 있고 `서버` 버튼이 없다.
  - 데스크톱
    - 로그아웃이 없고 `서버` 버튼이 있다.
    - 켜기를 누르면 `PUT { on: true, port: 3000 }` 이 나간다.
    - 409 문구가 보인다.
    - UsersPage 의 역할 선택지에 admin 이 없다.
    - `lanOn: false` 면 안내가 보인다.
- [ ] **Step 2**: 구현한다. 검증 명령 PASS.
- [ ] **Step 3: Commit**: `git commit -m "feat: 데스크톱 화면 — 서버 설정과 계정 관리 제한"`

### Task 4: Tauri 셸

**Files:**
- Create
  - `apps/desktop/package.json`: `@tdm/desktop`, private, devDependency `@tauri-apps/cli`, script `"tauri": "tauri"`
  - `apps/desktop/src-tauri/{Cargo.toml,build.rs,tauri.conf.json,Info.plist}`, `icons/`(`npx tauri icon apps/web/public/favicon.svg`)
  - `src/{main.rs,lib.rs,window.rs,tray.rs}`
- Modify: `.gitignore`(`apps/desktop/src-tauri/target`, `gen/`), `.dockerignore`(`apps/desktop`)
- 정찰: B1–B7, B9 의 tauri.conf 요점

**Interfaces:**
- `tauri.conf.json`
  - productName 과 identifier 는 Global Constraints 값이다. `version` 은 로컬에서 `0.0.0` 이고, CI 는 `--config` 로 넘긴다.
  - `app.windows: []`
  - `bundle.resources: { "../../web/dist/": "web/" }`. 서버 `WEB_DIST` 는 `resource_dir()/web` 이다.
  - `bundle.macOS: { signingIdentity: "-", minimumSystemVersion: "13.0" }`, `bundle.windows.nsis.installMode: "currentUser"`
- 시작 순서(setup)
  1. single-instance 플러그인을 맨 먼저 등록한다. 콜백은 창 열기다.
  2. 데이터 폴더(판정 D5)와 `logs/` 를 만든다. 로그는 2단계 로거의 출력 대상을 일 단위 파일(7개 보관)로 바꾼다.
  3. `open_db(<data>/tdm.db)` → `ensure_local_user` → `delete_all_sessions` 순서로 부른다.
  4. `desktop.json` 을 읽는다. 로컬 리스너는 판정 D4 로 정하고, 정한 `localPort` 를 저장한다.
  5. 토큰을 만들고 `Listener::DesktopLocal` 서버를 띄운 뒤 창을 연다.
- 창
  - `on_navigation`: `http://127.0.0.1:<로컬 포트>`·`about:`·`blob:` 만 true 다. 그 밖은 `open_url` 을 부르고 false 다.
  - `on_new_window`: `open_url` 을 부르고 `Deny` 다.
  - `disable_drag_drop_handler()` 를 붙이고, macOS 만 `on_download` 를 둔다(판정 D9).
  - 트레이·single-instance·Reopen 콜백에서 창을 만들 때는 따로 스레드나 task 에서 만든다(Windows deadlock, 정찰 R6).
- 수명
  - `CloseRequested` 는 막지 않는다.
  - `ExitRequested { code: None }` 에서 LAN 이 켜져 있으면 `prevent_exit()` 한다.
  - `Reopen` 이면 창을 연다.
  - `Exit` 면 LAN 을 멈추고 세션을 지운다.
- 트레이(`on_lan_change` 에서)
  - 켜면 id `lan`, 툴팁 `Database Diff — 서버 켜짐 (포트 <n>)` 로 만든다.
  - 메뉴는 `열기`·`서버 끄기`·`종료` 다. 끄면 `remove_tray_by_id("lan")` 한다.
  - `서버 끄기` 는 PUT off 와 같은 일을 하고, 창이 없으면 `app.exit(0)` 을 부른다(판정 D7).
- 순수 함수(테스트 대상)
  - `is_local_url(url: &Url, port: u16) -> bool`
  - `after_window_closed(lan_on: bool) -> Stay | Exit`
  - `after_tray_server_off(has_window: bool) -> Stay | Exit`

- [ ] **Step 1**: 순수 함수 테스트를 쓴다. 실패를 확인한다.
- [ ] **Step 2**: 구현한다. 데스크톱 crate 검증 명령이 PASS 여야 한다.
- [ ] **Step 3**: 로컬에서 실행해 확인하고 결과를 보고서에 적는다.
  - `npm run build` → `npx tauri build --bundles app` 를 돌리고, 만든 앱을 실행한다.
  - `lsof -nP -iTCP -sTCP:LISTEN -p <pid>` 에 `127.0.0.1` 만 있어야 한다.
  - 토큰 없는 curl 은 403, 다른 Host 도 403 이어야 한다.
  - 창이 그려지는지 본다(가능하면 스크린샷, 안 되면 미확인으로 적는다).
- [ ] **Step 4: Commit**: `git commit -m "feat: Tauri 데스크톱 앱"`

### Task 5: 빌드·릴리즈·문서

**Files:**
- Create: `.github/workflows/desktop.yml`
- Modify: `README.md`·`README.ko.md`(같은 내용, readme-rule). Tauri 배지와 데스크톱 절을 더한다.
- 정찰: B8, B9

**Interfaces:**
- `desktop.yml`
  - `workflow_dispatch` 로 실행한다. 권한은 `contents: read` 이고, release 잡만 `write` 다.
  - action 은 docker.yml 처럼 SHA 로 고정한다(upload-artifact v7.0.2, download-artifact v8.0.2 의 SHA 는 정찰 B1).
  - `web`(ubuntu): docker.yml test 잡의 Rust·wasm-bindgen 준비 → `npm ci` → `npm run build` → `apps/web/dist` 를 업로드한다.
  - `version`
    - main 이면 HEAD 에 있는 `^v\d+\.\d+\.\d+$` 태그를 쓴다. 없으면 `서버판 태그(vX.Y.Z)가 이 커밋에 있어야 합니다` 로 실패한다.
    - 다른 브랜치는 `0.0.0` 이다.
  - `build`: matrix 는 `macos-15`·`windows-latest` 다. `npx tauri build --bundles dmg|nsis --config '{"version":"<V>"}'` 를 돌리고, 결과를 `tdm-desktop-<V>-macos-arm64.dmg`·`tdm-desktop-<V>-windows-x64-setup.exe` 로 이름을 바꿔 올린다. 그 앞에 데스크톱 crate 의 test·clippy 를 돌린다.
  - `release`(main 만)
    - 이미 있는지 먼저 본다(`gh release view`).
    - 없으면 `gh release create desktop-v<V> --target $GITHUB_SHA --latest=false` 로 만든다.
    - 파일은 `gh release upload … --clobber` 로 올린다.
- README 데스크톱 절에 적을 것
  - 내려받기
  - 서명이 없을 때 넘기는 법
    - macOS: 설정 > 개인정보 보호 및 보안 > 그래도 열기, 또는 `xattr -dr com.apple.quarantine`
    - Windows: SmartScreen 의 추가 정보 > 실행. Smart App Control 이 켜진 PC 는 막힌다.
  - 서버 켜기의 위험(Task 3 안내문과 같은 뜻)
  - 방화벽 확인 창
  - 데이터 폴더 위치(두 OS)
  - 오프라인 PC 의 WebView2 설치

- [ ] **Step 1**: 워크플로를 쓴다. `actionlint` 가 있으면 돌리고, 없으면 YAML 파싱으로 확인한다.
- [ ] **Step 2**: 로컬 macOS 에서 `npx tauri build --bundles dmg` 를 돌리고, 크기를 보고서에 적는다. 그 dmg 로 실기 확인을 하고 결과를 적는다.
  - 서버 켜기·끄기를 했을 때 트레이가 생기고 없어지며, `lsof` 에 `0.0.0.0` 이 나타났다가 사라져야 한다.
  - 버전 삭제 확인 모달이 떠야 한다.
  - `.tdm` 내보내기와 DDL 내려받기가 다운로드 폴더에 저장되어야 한다.
  - 창을 닫았을 때의 동작과 단일 실행을 확인한다.
  - 사람 손이 필요한 항목은 미확인으로 남긴다.
- [ ] **Step 3: Commit**: `git commit -m "ci: 데스크톱판 수동 빌드·릴리즈와 문서"`
