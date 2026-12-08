# Database 내보내기·가져오기 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 고른 Database 들의 전체 이력을 `.tdm` 파일로 내보내고, 다른 인스턴스(운영 서버·데스크톱)에서 uid 기준으로 새로 만들기·이어 붙이기·덮어쓰기로 가져온다.

**Architecture:**
- **내보내기**: `VACUUM INTO` 사본에서 고르지 않은 Database 를 지운다. 매핑은 모두 논리 키 `(uid, Schema 이름, 버전 번호)` JSON 으로 바꿔 `transfer_refs` 에 담는다.
- **가져오기**: 파일을 검증하고 마이그레이션한 뒤, 대상 DB 의 한 트랜잭션 안에서 다음 순서로 처리한다.
  1. 버전·객체를 재매핑해 복사한다.
  2. 매핑 ref 를 논리 키로 풀어 붙인다.
- **미리보기**: 같은 코드를 실행한 뒤 롤백한다. 그래서 미리보기와 적용의 판정이 항상 같다.

**Tech Stack:** Node ≥22.13 `node:sqlite`, Fastify 5 + `@fastify/multipart`, zod 4, vitest, React 19 + TanStack Query, Testing Library.

**Spec:** `docs/superpowers/specs/2026-12-08-database-transfer-design.md`

## Global Constraints

- 새 의존성은 추가하지 않는다. 이미 있는 zod·fastify multipart·node:crypto 만 쓴다.
- 오류는 `AppError(status, 한국어 메시지, details?)` 로 낸다. 코드 주석도 한국어로 쓴다.
- uid 형식은 소문자 hex 32자다. SQL 은 `lower(hex(randomblob(16)))`, JS 는 `randomBytes(16).toString('hex')` 로 만든다.
- 파일 확장자는 `.tdm` 이다. `PRAGMA application_id = 0x54444d31`('TDM1'), 파일 형식 번호 `TRANSFER_FORMAT = 1`.
- 파일 이름
  - Database 하나: `{이름}-{YYYYMMDD-HHmm}.tdm`
  - Database 여러 개: `tdm-{n}db-{YYYYMMDD-HHmm}.tdm`
  - 시각은 서버 로컬 시각이다.
- 권한: 내보내기·미리보기·가져오기·링크 조회는 모두 `requireEditor`(admin·dba) 다. 본문을 읽기 전인 `onRequest` 에서 확인한다.
- 가져오기의 모든 쓰기는 대상 DB 의 `tx()` 한 번 안에서 한다. 한 Database 라도 rejected·needs-name 이면 전체를 롤백한다.
- 내보낸 파일에는 `sessions` 행이 없고, `users.password_hash` 는 모두 `''`, `role` 은 모두 `'viewer'` 다.
- 업로드 시각(`uploaded_at`)과 `version_no` 는 원래 값을 보존한다. 올린 사람은 같은 사용자 이름(대소문자 무시)의 계정이 있으면 그 계정, 없으면 가져온 사람이다.
- 스키마 버전이 v10 으로 오른다. 기존 테스트의 `user_version` 기대값 `9` 를 `10` 으로 바꾼다.

## Review Focus

1. 파일 part 앞이든 뒤든 `choices` 필드가 와도 동작해야 한다. 파일이 없으면 400 이다. → Task 7 `choices 가 파일 뒤에 와도…` 테스트.
2. 크기 한도를 넘은(잘린) 파일은 413 이어야 하고, 아무것도 가져오지 않아야 한다. → Task 7 `한도를 넘은 파일은 413` 테스트(`vi.mock` 으로 한도를 줄인다).
3. 루틴 이름이 대소문자만 다른 경우(`GetUser` 와 `getuser`)는 같은 객체로 붙어야 한다. ingest 의 `routineNameKey` 규칙이다. → Task 4 `루틴은 대소문자만 다른 이름을 같은 객체로` 테스트.
4. 거부되거나 실패한 가져오기 뒤에도 임시 파일이 남지 않아야 한다. → Task 7 `실패해도 임시 디렉터리를 지운다` 테스트.
5. 미리보기를 몇 번 불러도 대상 데이터가 바뀌지 않아야 한다. → Task 6 `dryRun 은 아무것도 남기지 않는다` 테스트.

---

### Task 1: Database uid (스키마 v10)

**Files:**
- Create: `apps/server/src/db/migrations/010_database_uid.sql`
- Modify: `apps/server/src/repos/catalog.ts` (`createDatabase`, `ensureDatabase`)
- Modify: `apps/server/test/db.test.ts:16,24`, `test/schema-v3.test.ts:69,81,270`, `test/routines.test.ts:37`, `test/backup.test.ts` (기대값 `9` → `10`)
- Test: `apps/server/test/database-uid.test.ts`

**Interfaces:**
- Produces: `export function newDatabaseUid(): string` (`catalog.ts`). 컬럼 `databases.uid TEXT NOT NULL` 과 `CREATE UNIQUE INDEX ux_databases_uid ON databases (uid)`.

- [ ] **Step 1: Write the failing tests** (`database-uid.test.ts`)
  - `마이그레이션 010 이 기존 Database 에 서로 다른 uid 를 채운다`
    - `migrate(db, 9)` 뒤 databases 2행을 INSERT 한다.
    - `migrate(db)` 를 돌린다.
    - 두 uid 가 `/^[0-9a-f]{32}$/` 이고 서로 다른지 확인한다.
  - `createDatabase·ensureDatabase 는 uid 를 만든다`: 두 행의 uid 가 정규식을 만족하고 서로 다른지 확인한다.
  - `uid 는 UNIQUE 다`: 같은 uid 로 UPDATE 하면 throw 한다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- database-uid`. Expected: FAIL (`no such column: uid`).
- [ ] **Step 3: Implement**
  - SQL 은 `ALTER TABLE databases ADD COLUMN uid TEXT NOT NULL DEFAULT ''` → `UPDATE databases SET uid = lower(hex(randomblob(16)))` → UNIQUE INDEX 순서다. `ADD COLUMN` 에는 UNIQUE 를 붙일 수 없어서 인덱스로 만든다.
  - 두 INSERT 에 `uid` 를 `newDatabaseUid()` 로 넣는다.
  - 기존 테스트의 기대값 9 를 10 으로 바꾼다.
- [ ] **Step 4: Run all server tests**: `npm test -w @tdm/server`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: Database 에 고유 uid 를 둔다 (스키마 v10)"`

---

### Task 2: 매핑 논리 ref 수집과 내보내기

**Files:**
- Create: `apps/server/src/services/transfer/format.ts`, `apps/server/src/services/transfer/refs.ts` (수집 부분), `apps/server/src/services/transfer/export.ts`
- Test: `apps/server/test/transfer-export.test.ts`

**Interfaces:**
- Produces (`format.ts`):
  ```ts
  export const TRANSFER_APP_ID = 0x54444d31;
  export const TRANSFER_FORMAT = 1;
  export interface SchemaKey { dbUid: string; dbName: string; schemaName: string }
  export interface VersionKey extends SchemaKey { versionNo: number }
  export interface RenameRow { kind: 'table' | 'column' | 'index'; tableName: string | null; oldName: string; newName: string; createdBy: string }
  export interface MigrationRevision { revision: number; filename: string; ruleCount: number; note: string | null; uploadedBy: string; uploadedAt: string; source: string }
  export type MappingRef =
    | { kind: 'rename_set'; base: VersionKey; target: VersionKey; mappings: RenameRow[] }
    | { kind: 'migration_pair'; from: SchemaKey; to: SchemaKey; nextRevision: number; revisions: MigrationRevision[] };
  export const MappingRefSchema: z.ZodType<MappingRef>; // 받은 파일 검증용
  // 앱 DB 테이블 분류 (표류 방지 테스트가 sqlite_schema 와 대조한다)
  export const COPIED_TABLES: readonly string[];   // databases, schemas, schema_versions, schema_version_sources, schema_version_evidence, schema_version_derivations, objects, object_revisions, version_objects
  export const REF_TABLES: readonly string[];      // rename_mappings, rename_mapping_sets, migration_mappings, migration_mapping_sources, migration_pairs
  export const EXCLUDED_TABLES: readonly string[]; // users, sessions
  ```
- Produces (`refs.ts`): `export function collectMappingRefs(db: Db, databaseIds: readonly number[]): MappingRef[]`. 한쪽이라도 `databaseIds` 에 속한 매핑을 모두 담는다.
  - rename: `(base, target)` 쌍으로 묶는다. 대상은 `rename_mapping_sets` 의 쌍과 `rename_mappings` 의 쌍을 합친 것이다.
  - migration: `(from, to)` 쌍으로 묶는다. 대상은 `migration_pairs` 의 쌍과 `migration_mappings` 의 쌍을 합친 것이다. `nextRevision` 은 pair 행의 값이고, pair 행이 없으면 `max(revision)+1` 이다.
- Produces (`export.ts`): `export function exportDatabases(db: Db, databaseIds: readonly number[], now?: Date): { filename: string; data: Buffer }`

- [ ] **Step 1: Write the failing tests** (`transfer-export.test.ts`). 픽스처는 `ingest` 와 `dmsFixture`, 그리고 기존 rename·migration repo 함수로 만든다.
  - `고른 Database 만 담고 application_id·형식 번호를 넣는다`
    - DB A·B·C 를 만들고 A·B 를 내보낸다.
    - 파일을 `DatabaseSync` 로 열어 확인한다: `PRAGMA application_id` = `0x54444d31`, `transfer_meta` 의 `format` = `'1'`, `databases` 이름 = `['A','B']`, uid 가 원본과 같다.
  - `세션과 비밀번호 해시를 담지 않는다`: `sessions` 0행, 모든 `password_hash === ''`, `role === 'viewer'`, 버전 업로더가 아닌 사용자는 없다.
  - `다른 Database 로 가는 DMS 매핑은 논리 키 ref 로 담는다`
    - As-Is(DB A)→To-Be(DB C) 매핑을 만들고 C 만 내보낸다.
    - `transfer_refs` 에 다음 ref 가 하나 있다: `{kind:'migration_pair', from:{dbUid:A.uid, dbName:'A', schemaName}, to:{dbUid:C.uid,…}, revisions:[{revision:1, source:<원문>, uploadedBy:'admin', …}]}`.
    - 파일의 `migration_mappings` 는 0행이다.
  - `rename 매핑은 버전 쌍별 rename_set ref 로 담는다`: 빈 매핑으로 저장한 쌍도 `mappings: []` 로 들어간다.
  - `파일 이름`: 하나면 `A-20261208-0930.tdm`, 둘이면 `tdm-2db-20261208-0930.tdm` 이다(`now` 를 주입한다).
  - `없는 Database id 는 404`
  - `테이블 분류가 앱 DB 테이블 전체와 같다` (표류 방지)
    - `openDb(':memory:')` 의 `sqlite_schema` 에서 `type='table' AND name NOT LIKE 'sqlite_%'` 를 정렬해 읽는다.
    - 이 목록이 `[...COPIED_TABLES, ...REF_TABLES, ...EXCLUDED_TABLES].sort()` 와 같은지 확인한다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-export`. Expected: FAIL (모듈 없음)
- [ ] **Step 3: Implement**
  - `collectMappingRefs` 는 SQL 로 논리 키를 조인해 만든다. 사용자는 username 으로 바꾼다.
  - `exportDatabases` 순서
    1. `getDatabase` 로 존재를 확인한다.
    2. `refs = collectMappingRefs` 를 만든다.
    3. `mkdtempSync(join(tmpdir(),'tdm-transfer-'))` 에 `VACUUM INTO` 한다.
    4. 사본을 `foreign_keys=ON` 으로 열고 한 트랜잭션 안에서 처리한다: REF_TABLES 전체 삭제 → 고르지 않은 databases 삭제 → sessions 삭제 → 업로더가 아닌 users 삭제 → users 해시·역할 갱신 → `transfer_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)`·`transfer_refs(id INTEGER PRIMARY KEY, payload TEXT NOT NULL)` 를 만들고 채운다.
    5. `PRAGMA application_id` 를 설정하고 `VACUUM` 한다.
    6. 파일을 `readFileSync` 로 읽는다.
    7. `finally` 에서 임시 디렉터리를 지운다.
  - `transfer_meta` 에는 `format`, `exportedAt` 을 넣는다.
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: Database 내보내기 파일(.tdm)을 만든다"`

---

### Task 3: 받은 파일 열기·검증

**Files:**
- Create: `apps/server/src/services/transfer/bundle.ts`
- Test: `apps/server/test/transfer-bundle.test.ts`

**Interfaces:**
- Consumes: `TRANSFER_APP_ID`, `TRANSFER_FORMAT`, `MappingRefSchema` (Task 2), `migrate` (`db/connection.ts`)
- Produces:
  ```ts
  export interface Bundle { db: Db; refs: MappingRef[] }
  export function openBundle(path: string): Bundle // 실패 시 AppError(400, …); 호출자가 bundle.db.close()
  ```

- [ ] **Step 1: Write the failing tests**
  - `내보낸 파일을 열고 ref 를 읽는다`: Task 2 의 `exportDatabases` 결과를 임시 파일로 쓴 뒤 `openBundle` 로 연다. `refs.length`, `databases` 행 수가 맞는지 확인한다.
  - `application_id 가 다른 SQLite 파일은 거부한다`: `openDb` 로 만든 앱 DB 파일 → `toThrow('내보내기 파일(.tdm)이 아닙니다')`
  - `SQLite 가 아닌 파일은 거부한다`: `'hello'` → 같은 메시지
  - `앱보다 새 버전 파일은 거부한다`: 내보낸 파일의 `user_version` 을 99 로 바꾼다 → `toThrow('앱을 새 버전으로 올리세요')`
  - `형식 번호가 다르면 거부한다`: `transfer_meta.format='2'` → `toThrow('지원하지 않는 내보내기 형식')`
  - `ref JSON 이 스키마와 다르면 거부한다`: payload `'{"kind":"x"}'` → `toThrow('내보내기 파일의 매핑 정보가 올바르지 않습니다')`
  - `Database 가 없으면 거부한다`
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-bundle`. Expected: FAIL
- [ ] **Step 3: Implement `openBundle`**
  1. `new DatabaseSync(path)` 로 연다. 열기·`PRAGMA` 가 SQLite 오류를 내면 "내보내기 파일(.tdm)이 아닙니다" 로 바꾼다.
  2. `PRAGMA trusted_schema = OFF` 를 설정하고, 지원하면 `db.enableDefensive?.(true)` 를 켠다.
  3. `application_id` 를 확인한다.
  4. `integrity_check` 결과가 `ok` 인지 확인한다.
  5. `user_version` 이 앱의 최신 마이그레이션 번호보다 크면 "이 파일은 더 새 버전의 앱에서 내보냈습니다 — 앱을 새 버전으로 올리세요" 로 거부한다.
  6. `PRAGMA foreign_keys=ON` 을 켜고 `migrate(db)` 를 실행한다. 형식 번호를 확인한다.
  7. `foreign_key_check` 가 비어 있는지 확인한다.
  8. ref 들을 zod 로 파싱한다.
  9. 실패하면 닫고 던진다.
  - `backfillEvidence` 는 호출하지 않는다. 대상에 붙인 뒤 Task 6 에서 처리한다.
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 가져올 .tdm 파일을 검증하고 연다"`

---

### Task 4: Database 병합 (버전·객체·리비전 복사, 이어 붙이기 판정)

**Files:**
- Create: `apps/server/src/services/transfer/merge.ts`
- Modify: `apps/server/src/services/ingest.ts` (`routineObjectIds` 를 export)
- Test: `apps/server/test/transfer-merge.test.ts`

**Interfaces:**
- Consumes: `Bundle` (Task 3), `routineObjectIds(db, schemaId)` (ingest), `routineNameKey` (`@tdm/core`)
- Produces:
  ```ts
  export interface SchemaMergeReport { schemaName: string; status: 'created' | 'appended' | 'up-to-date' | 'rejected'; addedVersions: number[]; reason?: string }
  export function checkDatabase(target: Db, bundle: Db, ids: { bundleDbId: number; targetDbId: number }): SchemaMergeReport[] // 쓰기 없음
  export function mergeDatabase(target: Db, bundle: Db, ids: { bundleDbId: number; targetDbId: number }, userIdFor: (username: string) => number): SchemaMergeReport[]
  ```
  - `mergeDatabase` 는 먼저 `checkDatabase` 를 실행한다. 하나라도 rejected 면 쓰지 않고 그 보고를 돌려준다.
  - 트랜잭션은 호출자(Task 6)가 연다.

판정 규칙 (Schema 마다, Schema 는 이름으로 짝짓기):
- T: 대상 버전 `(version_no, source_sha256, model_hash)` 를 version_no 순으로 늘어놓은 목록.
- B: 파일 쪽 같은 목록.
- 대상에 Schema 가 없으면 `created` 다.
- T 가 B 의 앞부분이 아니면 rejected 다. 사유: `` `{schema}` 의 v{n} 부터 이력이 갈라졌습니다 — 덮어쓰기로 가져오세요 ``.
- B 가 T 보다 길고 `B[T.length].version_no < 대상 next_version_no` 이면 rejected 다. 사유: `` `{schema}` 에서 지운 버전 v{n} 을 되살리지 않습니다 — 덮어쓰기로 가져오세요 ``.
- B 와 T 의 길이가 같으면 `up-to-date` 다.

복사 규칙:
- 버전은 같은 `version_no` 로 넣는다. `uploaded_by = userIdFor(파일 업로더 username)` 이고, 원문·증거(모든 컬럼)·파생도 함께 넣는다.
- 파생의 `base_version_id` 는 파일 기준 버전의 `(Schema 이름, version_no)` 로 대상 같은 Database 에서 찾는다. 없으면 NULL 이다.
- Schema 의 `next_version_no` 는 양쪽 중 큰 값이다.
- 객체는 `(kind, name)` 으로 짝짓고, 루틴은 `routineNameKey` 로 짝짓는다.
- 리비전은 `bundleRevisionId → targetRevisionId` 메모를 둔다.
  - 이번에 새로 만든 객체: 파일의 `revision_no` 와 객체 `next_revision_no` 를 그대로 쓴다.
  - 기존 객체: ingest 와 같이 대상의 마지막 리비전과 `content_hash` 가 같으면 재사용하고, 다르면 `next_revision_no` 로 새 리비전을 만든다. 설계 문서의 "기존 리비전과 같으면" 보다 좁은 규칙이다. A→B→A 이력을 원본처럼 보존하려는 것이다.

- [ ] **Step 1: Write the failing tests**
  - 픽스처: 원본 DB 에 `ingest` 로 버전을 쌓고, `exportDatabases` → `openBundle` 로 파일 DB 를 연다.
  - `빈 대상에 Schema 를 통째로 만든다`
    - 원본 v1·v2 를 대상에 merge 한 뒤, 대상 `listVersions` 의 `versionNo`·`uploadedAt`·`sourceSha256` 이 원본과 같은지 확인한다.
    - 각 버전 `loadVersion` 의 객체 모델이 원본과 같은지, `report[0].status === 'created'` 인지 확인한다.
  - `앞부분이 같으면 새 버전만 붙인다`: 대상 v1·v2, 파일 v1~v4 → `addedVersions: [3,4]`, `status: 'appended'`. 대상의 바뀌지 않은 객체는 기존 리비전 id 를 그대로 쓴다.
  - `같으면 up-to-date`
  - `대상에만 있는 버전이 있으면 거부하고 아무것도 쓰지 않는다`: 대상 v1·v2·v3(다른 원문), 파일 v1·v2·v4 → `rejected`, 사유에 `v3 부터 이력이 갈라졌습니다` 가 들어가고 대상 버전 수가 그대로다.
  - `대상에서 맨 뒤 버전을 지웠으면 거부한다`: 대상에서 v3 를 `deleteVersion` 하고(next=4) 파일 v1~v3 → 사유에 `지운 버전 v3 을 되살리지 않습니다` 가 들어간다.
  - `루틴은 대소문자만 다른 이름을 같은 객체로 붙인다`: 대상 `GetUser`, 파일 `getuser` → 대상 routine 객체가 1개다.
  - `A→B→A 이력의 리비전을 원본처럼 보존한다`: 객체 리비전 번호 목록이 원본과 같다.
  - `업로더는 같은 이름 계정, 없으면 가져온 사람`: `userIdFor` 스텁이 받은 username 을 확인한다.
  - `파생 버전의 기준 버전을 다시 잇는다`: ALTER 적용으로 만든 v2 의 derivation `base_version_id` 가 대상 v1 id 다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-merge`. Expected: FAIL
- [ ] **Step 3: Implement** `checkDatabase`, `mergeDatabase` (위 규칙대로)
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 가져온 Database 의 버전·객체를 이어 붙인다"`

---

### Task 5: 매핑 ref 적용

**Files:**
- Modify: `apps/server/src/services/transfer/refs.ts` (적용 부분)
- Test: `apps/server/test/transfer-refs.test.ts`

**Interfaces:**
- Consumes: `MappingRef`, `collectMappingRefs` (Task 2)
- Produces:
  ```ts
  export interface RefReport { added: number; dropped: string[]; warnings: string[]; rejections: string[] }
  export function applyMappingRefs(db: Db, refs: readonly MappingRef[], userIdFor: (username: string) => number): RefReport
  ```
  - 키 풀기: `dbUid` → `databases.id`, 이어서 Schema 이름, 이어서 `version_no`.

규칙:
- 어느 쪽이든 키를 풀 수 없으면 dropped 에 넣는다.
  - rename: `` `{dbName} › {schema} v{n}` ↔ `…` rename 매핑 ``
  - migration: `` `{dbName} › {schema}` → `…` DMS 매핑 ``
- rename_set
  - 대상에 그 쌍의 set 이 없으면 set 과 매핑을 넣는다.
  - set 이 있고 매핑 목록(`kind,tableName,oldName,newName` 정렬 비교)이 같으면 건너뛴다.
  - 다르면 warnings 에 넣고 대상을 유지한다: `` `…` 의 rename 매핑이 서로 달라 이 서버의 것을 유지했습니다 ``.
- migration_pair
  - 대상 리비전 `(revision, sha256(source))` 목록이 파일 목록의 앞부분이 아니면 rejections 에 넣는다.
  - 앞부분 뒤 첫 revision 이 대상 `next_revision` 보다 작아도 rejections 에 넣는다.
  - 문제가 없으면 나머지를 같은 revision 번호로 넣고(`migration_mapping_sources` 포함), pair 행의 `next_revision` 을 양쪽 중 큰 값으로 upsert 한다.
  - rejections 가 있으면 그 ref 는 쓰지 않는다.

- [ ] **Step 1: Write the failing tests**
  - `같은 파일 안 Database 끼리의 DMS 매핑이 이어진다`: A·B 를 함께 내보낸다 → 빈 대상에 merge 두 번 → apply 하면 대상 migration 리비전 1개, 원문이 같다.
  - `하나만 가져와도 대상에 상대가 있으면 다시 잇는다`: C 만 내보내 A 가 있는 대상으로 → `added: 1`
  - `상대가 없으면 매핑만 빠진다`: `dropped` 에 `DMS 매핑` 문구가 있고 rejections 는 비어 있다.
  - `rename 매핑: 대상에 set 이 없을 때만 받는다`: 대상에 v4→v5 set 이 없으면 추가하고, 다른 내용의 set 이 있으면 warnings 1개와 함께 대상 내용을 유지한다.
  - `DMS 이력이 갈라지면 거부한다`: 대상 r1(원문 X), 파일 r1(원문 Y) → rejections 1개
  - `DMS 리비전도 지운 번호를 되살리지 않는다`
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-refs`. Expected: FAIL
- [ ] **Step 3: Implement `applyMappingRefs`**
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 가져온 rename·DMS 매핑을 uid 로 다시 잇는다"`

---

### Task 6: 가져오기 오케스트레이션 (모드·이름 충돌·덮어쓰기·미리보기)

**Files:**
- Create: `apps/server/src/services/transfer/import.ts`
- Test: `apps/server/test/transfer-import.test.ts`

**Interfaces:**
- Consumes: `openBundle` (T3), `checkDatabase`/`mergeDatabase` (T4), `collectMappingRefs`/`applyMappingRefs` (T2·T5), `deleteDatabase` (catalog), `backfillEvidence`
- Produces:
  ```ts
  export type ImportMode = 'create' | 'append' | 'overwrite';
  export interface ImportChoice { mode: ImportMode; name?: string; confirmName?: string }
  export const ImportChoicesSchema: z.ZodType<Record<string, ImportChoice>>; // 키: uid
  export interface DatabaseImportReport {
    uid: string; name: string; targetName: string | null; mode: ImportMode;
    status: 'ok' | 'up-to-date' | 'rejected' | 'needs-name';
    schemas: SchemaMergeReport[]; removed?: { schemas: number; versions: number }; reason?: string;
  }
  export interface ImportReport { databases: DatabaseImportReport[]; dropped: string[]; warnings: string[]; applied: boolean }
  export function importBundle(db: Db, bundlePath: string, opts: { choices: Record<string, ImportChoice>; importerId: number; dryRun: boolean }): ImportReport
  ```

규칙:
- 기본 모드: 대상에 같은 uid 가 있으면 `append`, 없으면 `create` 다.
- 모드와 대상이 맞지 않으면 AppError 400 이다: `append`/`overwrite` 인데 uid 가 없거나, `create` 인데 uid 가 있는 경우.
- create
  - 파일 이름(또는 `choice.name`)이 다른 uid 의 Database 와 겹치면 `needs-name` 이다. 사유: `` 같은 이름의 다른 Database `X` 가 있습니다 — 새 이름을 입력하세요 ``.
  - 겹치지 않으면 uid·name·description·created_at 을 보존해 행을 만들고 merge 한다.
- append: 대상 이름을 유지한다. 이름이 다르면 warnings 에 `` 파일의 `X` 를 이 서버의 `Y` 에 이어 붙였습니다 `` 를 넣는다.
- overwrite
  1. `removed` 를 센다.
  2. 대상 Database 와 다른 Database 를 잇는 ref 만 걸러 둔다. `collectMappingRefs(db,[id])` 중 한쪽 dbUid 가 다른 것이다.
  3. dryRun 이 아니면 `confirmName` 을 확인한다. 다르면 rejected(`확인용 이름이 일치하지 않습니다`) 다.
  4. `deleteDatabase` 로 지운 뒤 create 경로로 만든다.
  5. 파일 ref 를 적용한 다음, 걸러 둔 ref 를 적용한다.
- 처리 흐름
  1. 전체를 `tx(db, …)` 안에서 실행한다.
  2. Database 들을 merge 한 뒤 파일 ref → overwrite 보존 ref 순서로 `applyMappingRefs` 를 실행한다.
  3. rejections 는 rejected 로 반영한다. 어느 Database 에 속하는지 정할 수 없으면 report 의 첫 관련 Database 에 붙인다.
  4. 같은 트랜잭션 안에서 `backfillEvidence(db)` 를 실행한다.
  5. dryRun 이거나 rejected·needs-name 이 하나라도 있으면 내부 sentinel 오류를 던져 롤백한다.
  6. dryRun 이면 `applied:false` 인 보고를 돌려준다.
  7. 적용인데 거부가 있으면 `AppError(409, '가져오지 못했습니다 — 미리보기에서 사유를 확인하세요', report)` 를 던진다.
- bundle DB 는 `finally` 에서 닫는다.

- [ ] **Step 1: Write the failing tests**
  - `왕복: 빈 대상으로 가져오면 버전·객체·매핑·증거·파생·uid 가 같다`: 원본과 대상의 `getTree`, `listVersions`, 매핑 수를 id 를 빼고 비교한다.
  - `이름이 같고 uid 가 다르면 needs-name, 새 이름을 주면 만든다`
  - `이름이 달라도 uid 가 같으면 이어 붙이고 경고한다`
  - `덮어쓰기: 확인 이름이 틀리면 거부, 맞으면 교체`: 대상에만 있던 v3 가 사라지고 파일 내용이 된다.
  - `덮어쓰기는 다른 Database 에 걸린 DMS 매핑을 보존한다`: 대상 A→C 매핑이 있는 상태에서 C 를 덮어쓰면 적용 후에도 A→C 리비전이 남는다.
  - `여러 Database 중 하나가 거부되면 아무것도 바뀌지 않는다`: 적용하면 409 가 나고, 대상 `getTree` 가 그대로다.
  - `dryRun 은 아무것도 남기지 않는다`: 미리보기를 두 번 불러도 대상 `getTree`·버전 수가 같고, `applied === false`, 보고가 같다.
  - `append 를 골랐는데 대상에 uid 가 없으면 400`
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-import`. Expected: FAIL
- [ ] **Step 3: Implement `importBundle`**
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: 가져오기 모드(새로 만들기·이어 붙이기·덮어쓰기)와 미리보기"`

---

### Task 7: API 라우트

**Files:**
- Create: `apps/server/src/routes/transfer.ts`
- Modify: `apps/server/src/app.ts` (`ROUTES` 에 `['/api', transferRoutes]` 추가), `apps/server/src/limits.ts`, `apps/server/src/repos/catalog.ts` (`databaseLinks`)
- Test: `apps/server/test/transfer-routes.test.ts`

**Interfaces:**
- Consumes: `exportDatabases` (T2), `importBundle`·`ImportChoicesSchema`·`ImportReport` (T6), `attachment` (`http.ts`), `requireEditor`
- Produces:
  - `limits.ts`: `export const MAX_TRANSFER_BYTES = 512 * 1024 * 1024; export const TRANSFER_BODY_LIMIT = MAX_TRANSFER_BYTES + 1024 * 1024;`
  - `catalog.ts`: `export function databaseLinks(db: Db): [number, number][]`. rename·migration 매핑으로 이어진 서로 다른 Database id 쌍이고, `a < b` 로 중복을 없앤다.
  - `GET /api/databases/export?ids=1,2` → `application/octet-stream` + `Content-Disposition: attachment(filename)`
  - `GET /api/databases/links` → `[number, number][]`
  - `POST /api/databases/import/preview` (multipart: file part 1개 + 선택 필드 `choices` JSON) → `ImportReport`
  - `POST /api/databases/import` (같은 본문) → `ImportReport`(`applied:true`), 거부 시 409 + `details: ImportReport`

- [ ] **Step 1: Write the failing tests** (`loggedInApp`, `multipart` 헬퍼 사용. 파일 field 이름은 헬퍼대로 `files`)
  - `export → import 왕복 (HTTP)`: export 응답 body 를 새 `loggedInApp` 에 preview 하면 `databases[0].mode === 'create'` 이고, import 하면 `applied: true` 이며 tree 에 보인다.
  - `ids 가 비었거나 숫자가 아니면 400`
  - `viewer 는 네 경로 모두 403, 익명은 401`
  - `choices 가 파일 뒤에 와도 동작하고, 파일이 없으면 400`: 메시지 `가져올 파일(.tdm)을 올리세요`
  - `한도를 넘은 파일은 413 이고 아무것도 가져오지 않는다`: `vi.mock('../src/limits', …)` 로 `MAX_TRANSFER_BYTES = 1024` → 413, 메시지 `파일이 너무 큽니다`
  - `실패해도 임시 디렉터리를 지운다`: 거부되는 import 전후로 `readdirSync(tmpdir()).filter(n => n.startsWith('tdm-transfer-'))` 개수가 같다.
  - `가져오면 diff 캐시를 비운다`: `ctx.cache.clear` 를 spy 한다. `buildApp` 이 만든 cache 에 접근하기 어려우면 대신 가져오기 전후 같은 diff 요청 결과가 새 버전을 반영하는지 확인한다.
  - `links 는 Database 를 넘는 매핑 쌍을 돌려준다`
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/server -- transfer-routes`. Expected: FAIL
- [ ] **Step 3: Implement**
  - `req.parts({ limits: { fileSize: MAX_TRANSFER_BYTES, files: 1 } })` 를 돈다.
    - file part: `mkdtemp('tdm-transfer-')` 안의 `upload.tdm` 으로 `pipeline(part.file, createWriteStream)` 한다. 끝난 뒤 `part.file.truncated` 이면 413 이다.
    - `choices` field: JSON → `ImportChoicesSchema` 로 파싱한다.
  - 라우트 `bodyLimit: TRANSFER_BODY_LIMIT`. `finally` 에서 임시 디렉터리를 `rmSync` 한다.
  - 적용에 성공하면 `ctx.cache.clear()` 를 호출한다. `importerId = req.user!.id`.
- [ ] **Step 4: Run all server tests and typecheck**: `npm test -w @tdm/server && npm run typecheck -w @tdm/server`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: Database 내보내기·가져오기 API"`

---

### Task 8: 웹 — 내보내기 대화상자

**Files:**
- Create: `apps/web/src/features/transfer/ExportDialog.tsx`, `apps/web/src/features/transfer/transfer.module.css`
- Modify: `apps/web/src/api/hooks.ts` (`useDatabaseLinks`, `queryKeys.databaseLinks`), `apps/web/src/pages/HomePage.tsx` (행마다 "내보내기" 버튼)
- Test: `apps/web/test/export-dialog.test.tsx`

**Interfaces:**
- Produces:
  - `export const exportUrl = (ids: readonly number[]): string => `/api/databases/export?ids=${ids.join(',')}``
  - `export function ExportDialog(props: { initialIds: number[]; onClose: () => void })`
  - `useDatabaseLinks(): UseQueryResult<[number, number][]>`

동작:
- `role="dialog"`, 제목은 `Database 내보내기` 다.
- Database 마다 체크박스(label = 이름)를 두고, `initialIds` 는 체크된 상태로 연다.
- 체크된 Database 와 이어졌지만 체크되지 않은 Database 마다 안내 줄을 둔다: `` `Y` 와 매핑이 있습니다 `` + 버튼 `함께 내보내기`.
- 다운로드는 `<a href={exportUrl(ids)} download>내보내기 ({n}개)</a>` 로 한다. 0개면 비활성(`aria-disabled`, href 없음)이다.
- 기존 `useDialogFocus`, `useBackdropClose` 를 쓴다.

- [ ] **Step 1: Write the failing test**: `mockApi({'/api/tree': [A,B,C], '/api/databases/links': [[1,3]]})` 로 `initialIds=[1]` 을 렌더한다.
  - `C 와 매핑이 있습니다` 안내가 보인다.
  - `함께 내보내기` 를 클릭하면 링크 href 가 `/api/databases/export?ids=1,3` 이고 텍스트가 `내보내기 (2개)` 다.
  - 모두 해제하면 href 가 없다.
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/web -- export-dialog`. Expected: FAIL
- [ ] **Step 3: Implement** ExportDialog 를 만들고, HomePage `DatabaseList` 행에 `내보내기` 버튼(`aria-label={`${name} 내보내기`}`)을 추가한다.
- [ ] **Step 4: Run tests**: Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: Database 내보내기 대화상자"`

---

### Task 9: 웹 — 가져오기 대화상자

**Files:**
- Create: `apps/web/src/features/transfer/ImportDialog.tsx`
- Modify: `apps/web/src/api/types.ts` (서버 `ImportReport`·`DatabaseImportReport`·`SchemaMergeReport`·`ImportChoice` 와 같은 모양), `apps/web/src/api/hooks.ts` (`useImportPreview`, `useImportDatabases`), `apps/web/src/pages/HomePage.tsx` (목록 위 `Database 가져오기` 버튼)
- Test: `apps/web/test/import-dialog.test.tsx`

**Interfaces:**
- Produces:
  - `useImportPreview(): UseMutationResult<ImportReport, ApiError, { file: File; choices: Record<string, ImportChoice> }>` → `POST /databases/import/preview` (FormData: `files`, `choices`)
  - `useImportDatabases()`: 같은 입력으로 `POST /databases/import` 를 보내고, 성공하면 `queryKeys.tree` 를 무효화한다.
  - `export function ImportDialog(props: { onClose: () => void })`

동작:
- 파일 input(label `파일 선택`, `accept=".tdm"`)으로 파일을 고르면 빈 choices 로 미리보기를 보낸다.
- Database 마다 `role="group" aria-label={name}` 으로 보여 준다.
  - `targetName` 이 있으면 라디오 `이어 붙이기`(기본)·`덮어쓰기` 를 둔다. 바꾸면 choices 를 고쳐 미리보기를 다시 보낸다.
  - 이어 붙이기 요약: Schema 마다 `{schema}: v3, v4 추가` / `최신` / `새 Schema`.
  - 덮어쓰기: `Schema {n}개 · 버전 {m}개가 지워집니다` + input(label `확인할 이름`).
  - `needs-name`: input(label `새 이름`) 이다. 입력이 끝나면(blur) choices 에 `{mode:'create', name}` 을 넣고 미리보기를 다시 보낸다.
  - rejected: `reason` 을 `role="alert"` 로 보여 준다.
- `dropped`·`warnings` 는 목록으로 보여 준다(`빠지는 매핑`, `경고`).
- 버튼 `가져오기` 는 다음 경우 비활성이다: rejected·needs-name 이 있을 때, 덮어쓰기 확인 이름이 `targetName` 과 다를 때, 모두 up-to-date 일 때.
- 적용에 성공하면 `가져왔습니다` 와 Database 별 결과를 보여 주고, 버튼을 `닫기` 로 바꾼다.

- [ ] **Step 1: Write the failing tests**
  - `미리보기 요약을 보여 주고 가져온다`: preview mock 은 `{databases:[{uid:'u1',name:'shop',targetName:'shop',mode:'append',status:'ok',schemas:[{schemaName:'app',status:'appended',addedVersions:[3,4]}]}],dropped:['`a › s` → `shop › app` DMS 매핑'],warnings:[],applied:false}` 이다.
    - `app: v3, v4 추가` 와 dropped 문구가 보인다.
    - `가져오기` 를 클릭하면 `/api/databases/import` FormData 의 `choices` 가 `{}` 다.
    - `가져왔습니다` 가 보인다.
  - `덮어쓰기는 이름을 맞게 입력해야 켜진다`: 라디오를 바꾸면 preview 가 두 번째로 호출되고 choices 는 `{"u1":{"mode":"overwrite"}}` 다. 확인 이름이 틀리면 버튼이 비활성, 맞으면 활성이다. 적용 FormData 의 choices 에 `confirmName:'shop'` 이 들어간다.
  - `거부 사유를 alert 로 보이고 가져오기를 막는다`
  - `이름이 겹치면 새 이름을 받는다`: needs-name → `새 이름` 입력 후 blur → choices `{"u1":{"mode":"create","name":"shop-2"}}`
- [ ] **Step 2: Run and verify fail**: `npm test -w @tdm/web -- import-dialog`. Expected: FAIL
- [ ] **Step 3: Implement** ImportDialog·hooks·types 를 만들고, HomePage 에 `Database 가져오기` 버튼을 추가한다.
- [ ] **Step 4: Run web tests and typecheck**: `npm test -w @tdm/web && npm run typecheck -w @tdm/web`. Expected: PASS
- [ ] **Step 5: Commit**: `git commit -m "feat: Database 가져오기 대화상자"`

---

### Task 10: 문서

**Files:**
- Modify: `README.ko.md`, `README.md` (`## ALTER 적용` 뒤에 `## 내보내기·가져오기` / `## Export and import` 절을 넣고, `## 권한` 표에 행을 추가한다), `apps/server/README.md` (API 목록이 있으면 4개 경로를 추가한다)

- [ ] **Step 1: 문서를 쓴다**
  - 넣을 내용: 흐름(운영 서버 → 데스크톱 → 운영 서버), uid 로 같은 DB 를 알아보는 방식, 세 모드와 거부 조건, 매핑을 다시 잇는 방식과 빠지는 경우, 계정·비밀번호가 담기지 않는다는 점, 스키마 v10 이라 양쪽을 같은 버전 이상으로 맞춰야 한다는 점.
  - 권한 표 `업로드, ALTER 적용, …` 행 다음에 `Database 내보내기·가져오기 | O | O | —` 를 넣는다.
- [ ] **Step 2: 전체 검증**: `npm run typecheck && npm test`. Expected: PASS
- [ ] **Step 3: Commit**: `git commit -m "docs: Database 내보내기·가져오기 안내"`
