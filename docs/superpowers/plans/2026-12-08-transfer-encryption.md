# .tdm 파일 암호화 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 내보낸 `.tdm` 파일을 내보낼 때 정한 암호로 암호화해, 암호 없이는 다른 도구로 열어 볼 수 없게 한다.

**Architecture:**
- 서버에 암호화 모듈 하나(`services/transfer/crypto.ts`)를 두고, 경로(`routes/transfer.ts`)에서만 쓴다.
  - 내보내기: 평문 `.tdm` 을 만든 뒤 암호화해 내려 준다.
  - 가져오기: 받은 파일을 임시 디렉터리에서 복호화한 뒤, 지금의 `importBundle`(평문 경로)에 넘긴다.
- 서비스 계층(`exportDatabases`·`importBundle`·`openBundle`)은 바꾸지 않는다.
- 웹은 두 대화상자에 암호 칸을 더하고, 내보내기를 링크에서 POST 버튼으로 바꾼다.

**Tech Stack:** node:crypto (scrypt, AES-256-GCM), Fastify 5 + @fastify/multipart, zod 4, React 19 + TanStack Query, vitest + Testing Library.

**Spec:** docs/superpowers/specs/2026-12-08-transfer-encryption-design.md (보강 대상: docs/superpowers/specs/2026-12-08-database-transfer-design.md)

## Global Constraints

- 새 의존성은 추가하지 않는다. 암호화는 `node:crypto` 만 쓴다.
- 오류는 `AppError(status, 한국어 메시지, details?)` 로 낸다. 코드 주석도 한국어로 쓴다.
- 파일 형식
  - 바이트 배치: 머리 33바이트 = `TDME`(ASCII 4바이트) + 형식 번호 `1`(1바이트) + salt 16바이트 + IV 12바이트. 그 뒤 AES-256-GCM 암호문, 끝에 태그 16바이트.
  - AAD 는 머리 33바이트 전체다.
- 키
  - `scrypt(Buffer.from(passphrase, 'utf8'), salt, 32, { N: 2 ** 17, r: 8, p: 1, maxmem: 256 * 1024 * 1024 })` 를 비동기로 부른다. 암호가 ASCII 뿐이라 정규화는 하지 않는다.
  - 비용 값은 파일에서 읽지 않는다.
  - 키 생성은 프로세스마다 동시에 2개까지다. 넘치면 503 "다른 내보내기·가져오기를 처리하는 중입니다 — 잠시 뒤 다시 시도하세요" 다.
- 암호는 8자 이상 1024자 이하다(`String.length`).
  - 공백을 뺀 출력 가능 ASCII(`/^[\x21-\x7E]+$/`, 영문 대소문자·숫자·특수기호)만 쓴다. 사용자 결정이다.
  - 어기면 "암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다" 다.
- 오류 문구(모두 400)
  - "파일 암호를 입력하세요"
  - "암호화된 내보내기 파일(.tdm)이 아닙니다"
  - "이 앱이 모르는 파일 암호화 형식입니다 — 앱을 새 버전으로 올리세요"
  - "암호가 틀렸거나 파일이 손상되었습니다"
- 암호를 URL·로그·응답에 넣지 않는다. `GET /api/databases/export` 는 없앤다.
- 권한은 기존대로 `requireEditor`(onRequest) 이고, 변경 요청은 CSRF 헤더 `X-Requested-With: tdm` 이 필요하다.
- 안내 문구: "암호는 파일과 다른 경로로 전달하세요. 잊으면 이 파일은 열 수 없습니다."

## Review Focus

각 항목의 테스트는 맡은 Task 에 넣었다.

1. 한글이나 공백을 입력하면 화면은 버튼을 켜지 않고 안내를 보여야 하며, 서버도 같은 규칙으로 거부해야 한다 → Task 1 `PassphraseSchema 는 …한글·공백…을 거부한다`, Task 3 `한글이 든 암호는 …`
2. 파일을 고른 뒤에 암호를 입력하거나, 미리보기 뒤에 암호를 바꾸면 다시 미리보기해야 한다. 적용은 미리보기와 같은 암호로만 해야 한다 → Task 4 `암호를 바꾸면 다시 미리보기하고 그 전에는 가져오기가 꺼진다`
3. 틀린 암호가 해독된 조각을 디스크에 남기면 안 된다 → Task 1 `틀린 암호는 … 출력 파일이 남지 않는다`, Task 2 `미리보기에 틀린 암호를 주면 400 … 임시 디렉터리를 지운다`
4. 잘리거나 머리가 조작된 파일은 서버를 멈추지 않고 분명한 400 이어야 한다 → Task 1 변조·잘림·형식 번호 테스트
5. multipart 에서 암호 필드가 파일 뒤에 와도 동작해야 한다 → Task 2 `암호 필드가 파일 뒤에 와도 동작한다`

---

### Task 1: 서버 — 파일 암호화 모듈

**Files:**
- Create: `apps/server/src/services/transfer/crypto.ts`
- Test: `apps/server/test/transfer-crypto.test.ts`

**Interfaces:**
- Produces
  - `export const PassphraseSchema` — zod string, `min(8, '암호는 8자 이상이어야 합니다')`, `max(1024, '암호는 1024자 이하여야 합니다')`, `regex(/^[\x21-\x7E]+$/, '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다')`.
  - `export async function encryptBundle(plain: Buffer, passphrase: string): Promise<Buffer>`
  - `export async function decryptBundleFile(src: string, dest: string, passphrase: string): Promise<void>`
    - 실패하면 Global Constraints 의 문구로 `AppError(400)` 를 던진다.
    - 실패하면 `dest` 가 남지 않는다.
    - 업로드 전체를 메모리에 올리지 않는다(머리와 태그를 먼저 읽고, 본문은 스트림으로 복호화).

- [ ] **Step 1: Write the failing tests** (`transfer-crypto.test.ts`, 임시 디렉터리에 파일을 쓴다)
  - `암호화한 파일은 같은 암호로 원래 바이트가 된다`
    - 평문 = `SQLite format 3\0` + 임의 바이트 10KB(Ruling E1: 평문 머리가 암호문에 드러나지 않는지 실제로 검증), 암호 = `'Ops-Migrate#2026'`.
    - 암호문 앞 4바이트는 `TDME` 이고, 5번째 바이트는 `1` 이다.
    - 암호문에 `SQLite format 3` 이 없다.
    - 복호화 결과는 평문과 같다.
  - `같은 입력도 매번 다른 암호문이 된다` — 같은 평문과 암호로 두 번 암호화하면 결과가 다르다.
  - `틀린 암호는 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 출력 파일이 남지 않는다` — `existsSync(dest) === false`.
  - `머리·본문·태그의 바이트 하나만 바뀌어도 거부한다`
    - 다음 위치의 바이트를 하나씩 바꿔 각각 '암호가 틀렸거나…' 인지 본다: 6번째(salt), 34번째(본문 첫 바이트), 마지막(태그).
    - 5번째(형식 번호)를 `2` 로 바꾸면 '이 앱이 모르는 파일 암호화 형식입니다 — …' 이다.
  - `TDME 로 시작하지 않거나 너무 짧은 파일은 '암호화된 내보내기 파일(.tdm)이 아닙니다'`
    - `SQLite format 3\0` 로 시작하는 파일과, `TDME` + 형식 번호 `1` 로 시작하는 48바이트 파일이 모두 이 문구다.
    - 48바이트는 머리 33바이트 + 태그 16바이트(49바이트)보다 짧다.
  - `PassphraseSchema 는 8자 미만·1024자 초과·한글·공백을 거부한다`
    - 7자·1025자는 실패, 8자·1024자는 통과.
    - `'한글암호12345678'`·`'with space1'` 는 실패.
    - `` 'Aa1!@#$%^&*()-_=+[]{};:\'",.<>/?\\|`~' `` 는 통과.
  - `키 생성은 동시에 2개까지이고 넘치면 503 으로 거절한다` (Ruling E2) — 동시에 3개를 시작하면 하나가 503 이고 나머지는 성공한다. 끝난 뒤에는 다시 받는다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-crypto`. Expected: FAIL (module missing)
- [ ] **Step 3: Implement** `crypto.ts`
  - 상수(`TDME`, 형식 번호, 머리·salt·IV·태그 길이, scrypt 값)는 파일 위에 이름을 붙여 둔다.
  - 복호화 순서
    1. 크기를 확인한다.
    2. 머리 33바이트와 끝 16바이트를 `fs` 로 읽는다.
    3. 표시와 형식 번호를 검사한다.
    4. 키를 만든다.
    5. `createDecipheriv` 에 `setAAD(머리)`·`setAuthTag(태그)` 를 하고, 본문 구간을 `createReadStream({ start, end })` 로 `dest` 에 흘린다.
    6. `final()` 이 실패하면 `dest` 를 지우고 '암호가 틀렸거나…' 를 던진다.
- [ ] **Step 4: Run** `npm test -w @tdm/server -- transfer-crypto && npm run typecheck -w @tdm/server`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: .tdm 파일 암호화 모듈"`

---

### Task 2: 서버 — 내보내기·가져오기 경로에 암호 적용

**Files:**
- Modify: `apps/server/src/routes/transfer.ts`, `apps/server/README.md` (`## API summary` 의 내보내기·가져오기 행)
- Test: `apps/server/test/transfer-routes.test.ts`

**Interfaces:**
- Consumes: Task 1 `PassphraseSchema`, `encryptBundle`, `decryptBundleFile`
- Produces (웹이 쓴다)
  - `POST /api/databases/export`
    - 본문(JSON): `{ ids: number[], passphrase: string }`. `ids` 는 1~100개의 양의 정수다.
    - 응답: `application/octet-stream`, `content-disposition: attachment(filename)`. 파일 이름은 `exportDatabases` 그대로다.
  - `POST /api/databases/import/preview`, `POST /api/databases/import`
    - multipart 필드는 `files`(1개), `choices`(JSON 문자열), `passphrase`(텍스트)다. 순서는 상관없다.
    - 필드 한도를 2로 올린다.
  - `GET /api/databases/export` 는 없다.

- [ ] **Step 1: Write the failing tests** (기존 테스트를 고치고 새로 더한다)
  - 기존 도우미를 바꾼다.
    - `exportBytes` 는 CSRF 헤더를 붙여 `POST /api/databases/export` 에 `{ ids, passphrase: PASS }` 를 보낸다.
    - `upload` 는 기본으로 `passphrase: PASS` 필드를 보낸다.
    - 기존 테스트(왕복, ids 400, 권한, choices 순서, 파일 2개, 파일명, 413, 409, 캐시, links)는 같은 뜻으로 계속 통과해야 한다.
  - 권한 테스트(`익명은 401 …`)
    - 내보내기 경로를 POST 로 바꾼다.
    - CSRF 헤더 없는 내보내기 POST 가 403 인지 확인한다.
  - `GET 내보내기는 없다` — `GET /api/databases/export?ids=1` 이 404 다.
  - `내보내기는 암호가 없거나 8자 미만이면 400 이고, 결과는 TDME 로 시작한다`
  - `미리보기에 틀린 암호를 주면 400 '암호가 틀렸거나 파일이 손상되었습니다' 이고 임시 디렉터리를 지운다` — `importTmp()` 가 전후로 같다.
  - `암호 필드가 없으면 400 '파일 암호를 입력하세요'`
  - `평문 SQLite 파일을 올리면 400 '암호화된 내보내기 파일(.tdm)이 아닙니다'`
    - 평문은 서비스 `exportDatabases(ctx.db, [id]).data` 로 만든다.
  - `암호 필드가 파일 뒤에 와도 동작한다` — `fileFirst({ passphrase: PASS }, enc)` 로 미리보기가 200 이다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-routes`. Expected: FAIL
- [ ] **Step 3: Implement**
  - 내보내기 경로를 `app.post` 로 바꾸고, 본문을 zod 로 검사한다.
    - `ids` 는 기존 `ExportQuery` 의 정수 범위와 같다.
    - 암호는 `PassphraseSchema` 로 검사한다.
  - `exportDatabases` 결과를 `encryptBundle` 로 감싼다.
  - `receive()` 를 고친다.
    - `passphrase` 필드를 모은다.
    - 업로드 파일 이름은 `upload.enc` 로 한다.
  - 가져오기 처리 순서
    1. 파일이 없으면 400(기존 문구)이다.
    2. 암호가 없거나 빈 문자열이면 400 '파일 암호를 입력하세요' 이다.
    3. 같은 임시 디렉터리의 `upload.tdm` 으로 `decryptBundleFile` 한다.
    4. 그 경로로 `importBundle` 한다.
  - `apps/server/README.md` 를 고친다.
    - 내보내기 행: `POST /databases/export` (JSON: `ids`, `passphrase`).
    - 가져오기 두 행: multipart 필드에 `passphrase` 를 더한다.
- [ ] **Step 4: Run** `npm test -w @tdm/server && npm run typecheck -w @tdm/server`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 내보내기·가져오기에 파일 암호 적용"`

---

### Task 3: 웹 — 내보내기 대화상자 암호

**Files:**
- Modify: `apps/web/src/api/client.ts`, `apps/web/src/lib/download.ts`, `apps/web/src/features/transfer/ExportDialog.tsx`
- Create: `apps/web/src/features/transfer/passphrase.ts`
- Test: `apps/web/test/export-dialog.test.tsx`

**Interfaces:**
- Consumes: Task 2 `POST /api/databases/export`
- Produces
  - `apps/web/src/features/transfer/passphrase.ts`
    - `export const MIN_PASSPHRASE_LENGTH = 8`
    - `export const MAX_PASSPHRASE_LENGTH = 1024`
    - `export const PASSPHRASE_NOTICE = '암호는 파일과 다른 경로로 전달하세요. 잊으면 이 파일은 열 수 없습니다.'`
    - `export const PASSPHRASE_PATTERN = /^[\x21-\x7E]+$/`
    - `export const PASSPHRASE_CHARSET_HINT = '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다'`
  - `client.ts`: `export async function apiDownload(path: string, json: unknown): Promise<{ blob: Blob; filename: string }>`
    - POST 와 CSRF 헤더를 쓰고, 오류는 `api()` 와 같은 `ApiError` 로 낸다. 오류 처리는 공용 함수로 뽑는다.
    - 파일 이름은 `content-disposition` 의 `filename*=UTF-8''…` 를 먼저 읽고, 없으면 `filename="…"` 를 쓴다.
  - `download.ts`: `export function downloadBlob(filename: string, blob: Blob): void`. `downloadText` 는 이 함수를 쓴다.
  - `ExportDialog` 의 `exportUrl` export 는 없앤다.

- [ ] **Step 1: Write the failing tests** (기존 테스트를 버튼 기준으로 고치고 더한다)
  - `암호가 8자 이상이고 확인이 같아야 내보내기가 켜진다`
    - 처음 상태는 비활성이다.
    - 7자를 입력하면 비활성이고 '암호는 8자 이상이어야 합니다' 가 보인다.
    - 8자를 입력하고 확인이 다르면 비활성이고 '암호가 서로 다릅니다' 가 보인다.
    - 확인까지 같으면 활성이다.
    - Database 를 모두 해제하면 다시 비활성이다.
  - `한글이 든 암호는 안내를 보이고 내보내기를 켜지 않는다` — `'한글암호12345678'` 을 두 칸에 넣으면 `PASSPHRASE_CHARSET_HINT` 가 보이고 비활성이다.
  - `안내 문구를 보여 준다` — `PASSPHRASE_NOTICE` 가 보인다.
  - `내보내기는 ids 와 암호를 POST 본문으로 보내고 서버 파일명으로 저장한 뒤 닫는다`
    - 요청: `POST /api/databases/export`, `X-Requested-With: tdm`, 본문 `{"ids":[1],"passphrase":"…"}`.
    - `downloadBlob` 이 `'고객 DB-20261208-1200.tdm'` 으로 불린다. 이 이름은 응답 헤더 `filename*=UTF-8''%EA%B3%A0…` 에서 온다.
    - `onClose` 가 불린다.
  - `내보내기 실패는 alert 로 보이고 대화상자를 닫지 않는다` — 서버 400 의 `error` 문구가 `role="alert"` 로 보인다.
  - 기존 `Tab 순환` 테스트는 링크 대신 버튼을 마지막 요소로 확인하도록 고친다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/web -- export-dialog`. Expected: FAIL
- [ ] **Step 3: Implement**
  - 입력칸 `암호`·`암호 확인`: `type="password"`, `autoComplete="new-password"`, `maxLength={MAX_PASSPHRASE_LENGTH}`.
  - 버튼 `내보내기 ({n}개)` 는 요청 중에도 비활성이다.
  - 암호는 컴포넌트 상태에만 둔다.
- [ ] **Step 4: Run** `npm test -w @tdm/web && npm run typecheck -w @tdm/web`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 내보내기 대화상자 파일 암호"`

---

### Task 4: 웹 — 가져오기 대화상자 암호와 문서

**Files:**
- Modify: `apps/web/src/api/hooks.ts` (`ImportInput` 에 `passphrase: string`, FormData 에 `passphrase`), `apps/web/src/features/transfer/ImportDialog.tsx`, `README.md`, `README.ko.md`
- Test: `apps/web/test/import-dialog.test.tsx`

**Interfaces:**
- Consumes
  - Task 2 의 multipart `passphrase` 필드
  - Task 3 `MIN_PASSPHRASE_LENGTH`·`MAX_PASSPHRASE_LENGTH`·`PASSPHRASE_PATTERN`·`PASSPHRASE_CHARSET_HINT`
- Produces: 없음(마지막 Task)

- [ ] **Step 1: Write the failing tests** (기존 테스트는 암호를 먼저 입력하도록 고친다)
  - `파일과 규칙에 맞는 암호가 있어야 미리보기를 보낸다`
    - 파일만 고르면 미리보기 요청이 없고 '파일 암호를 입력하세요 (8자 이상)' 이 보인다.
    - 한글이 든 암호는 `PASSPHRASE_CHARSET_HINT` 를 보이고 미리보기를 보내지 않는다.
    - 암호를 입력하고 칸을 벗어나면 미리보기가 한 번 간다.
    - 그 FormData 의 `passphrase` 가 입력값이다.
  - `암호를 바꾸면 다시 미리보기하고 그 전에는 가져오기가 꺼진다`
    - 미리보기 뒤 암호를 고치는 동안 `가져오기` 는 비활성이다.
    - 칸을 벗어나면 미리보기가 다시 간다.
    - 적용 FormData 의 `passphrase` 는 마지막으로 미리보기한 암호다.
  - `틀린 암호는 alert 로 보인다` — 미리보기 400 '암호가 틀렸거나 파일이 손상되었습니다' 가 `role="alert"` 로 보이고 `가져오기` 는 비활성이다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/web -- import-dialog`. Expected: FAIL
- [ ] **Step 3: Implement**
  - 입력칸 `파일 암호`: `type="password"`, `autoComplete="off"`.
  - 미리보기를 보낸 암호를 기억한다. `canApply` 에 "지금 암호 === 미리보기한 암호" 를 더한다.
  - README.md·README.ko.md 의 내보내기·가져오기 절을 고친다.
    - 내보내기에서 암호(8자 이상, 확인 입력)를 정한다.
    - 암호는 파일과 다른 경로로 전달하고, 잊으면 열 수 없다.
    - 파일은 AES-256-GCM 으로 암호화된다(키는 scrypt).
    - 가져오기에서 `파일 암호` 를 입력하고, 틀리면 오류다.
    - 파일 검사는 암호를 푼 뒤에 한다.
    - readme-rule(`~/.kiro/skills/readme-rule/SKILL.md`)을 따른다. 두 언어의 내용이 같아야 한다.
- [ ] **Step 4: Run** `npm run typecheck && npm test` (저장소 루트). Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 가져오기 대화상자 파일 암호와 안내"`
