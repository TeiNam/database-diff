# PostgreSQL 지원 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** td-export 의 PostgreSQL `.sql` 정의서를 버전으로 쌓고, MySQL 과 거의 같은 수준으로 비교·PostgreSQL DDL 생성을 한다.

**Architecture:** core 에 MySQL 모듈과 따로 `crates/tdm-core/src/pg/` 모듈 트리(lexer·model·print·parse·evidence·diff·ddl)를 둔다. 공용으로 쓰는 것은 `Statement`·`render_ddl`·`hold_all_statements`·`SchemaEvidence`·`Change<T>`·`RenameMapping`·`canonical_json` 뿐이다. 서버는 Database 의 `dialect` 열로 갈래를 나누고, MySQL 응답에는 새 키를 싣지 않는다. 웹은 응답의 `dialect` 가 `postgresql` 일 때만 PG 화면을 쓴다.

**Tech Stack:** Rust 2024 (tdm-core, tdm-server: axum·rusqlite), wasm-bindgen, TypeScript (packages/core, vitest), React 19 (apps/web), PostgreSQL 13·17·18, td-export 0.1.59.

**Spec:** `docs/superpowers/specs/2026-12-10-postgresql-support-design.md` (입력 형식: `docs/superpowers/specs/2026-12-10-td-export-pg-format.md`, 실제 출력: `testdata/pg/`)

## Global Constraints

- MySQL 경로의 응답 JSON·DDL·골든 자료는 바뀌지 않는다. MySQL 응답·모델·diff 에 `dialect` 키를 싣지 않는다(PG 일 때만 `"dialect": "postgresql"`).
- dialect 값은 `mysql`·`postgresql` 둘뿐이다. 만든 뒤 바꿀 수 없다.
- 받는 PG 파일은 td-export 0.1.54+ SQL 이다. 판별: 1행 `/* Database : `, 2–5행이 정확히 `SET client_encoding = 'UTF8';` `SET standard_conforming_strings = on;` `SET search_path = '';` `SET check_function_bodies = false;`.
- 끝 표시: 마지막 줄 `/* PostgreSQL database dump complete */` (td-export 브랜치 `feat/pg-dump-trailer`, 아직 릴리스 전). 실패 표시: `/* DDL 조회 실패 — 실행 로그의 경고를 확인하세요 */`.
- 끝 표시가 없으면 TARGET 증거는 `unknown` 이고, 부재 기반 파괴 문장(테이블·뷰·MV·함수·프로시저·시퀀스·타입·확장·컬럼·하위 파티션·인덱스·제약 삭제)은 수동 확인(`evidenceHold: true`)이 된다. 정의가 바뀌어 지우고 다시 만드는 문장은 부재 기반이 아니다.
- PG 이름은 대소문자를 구분한다. 생성 DDL 의 식별자는 늘 `"…"` 로 인용하고 스키마로 한정한다(`"sales"."orders"`). 문자열은 `'…'`(`''` 이스케이프).
- 함수·프로시저 객체 이름은 `이름(identity 인자 타입, ", " 로 이음)` 이다. 예: `fn_order_total(bigint)`, `sp_cancel_order(bigint, text)`. OUT 인자는 identity 에서 뺀다.
- Database 이름 제안: `{schema}({endpoint}[_{port}]@{database}).sql` → `{endpoint}[:{port}]/{database}`. `@` 가 없으면(`--source-label`) 괄호 안 값 그대로.
- 수동 확인 문장은 MySQL 과 같은 모양(`comment: true`, `-- [수동 확인 필요] <이유>` + 주석 처리한 SQL)이고 기존 도우미를 쓴다.
- 계획에 없는 드문 입력은 파싱 오류·수동 확인·"다시 내보내세요"로 거부한다. 측정·최적화는 최소로 한다.
- 코드 식별자는 영어, 주석은 한국어. 커밋은 `<type>: <한국어 설명>`, 서명(Co-Authored-By 등) 줄 없음. 커밋만 하고 push·PR 은 하지 않는다. `git stash` 금지.
- Rust: `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, 제품 코드에서 `unwrap()` 금지. 새 의존성을 더하지 않는다.
- 시험 컨테이너는 127.0.0.1 에만 포트를 열고 끝나면 지운다. 포트 8000, `kure-server`, `terraform-mcp`·`mcp-proxy` 컨테이너는 건드리지 않는다. 비밀번호 값은 출력하지 않는다.
- 하위 에이전트는 띄우지 않는다(구현자).

## Review Focus

1. 대소문자만 다른 이름(`"Orders"` 와 `orders`)이 PG 에서는 서로 다른 객체로 저장·비교되고, MySQL 의 소문자 키 규칙(루틴 키, rename 목적지 충돌 검사, 웹 루틴 키)이 PG 로 새지 않는다 → T4·T5·T9·T10 시험.
2. 이름이 같고 인자가 다른 함수 두 개가 저장·비교·DDL 에서 따로 다뤄진다 → T4·T5·T9 시험.
3. 끝 표시 없는 0.1.59 파일은 DROP 이 모두 수동 확인, 끝 표시 있는 파일은 실행 문장, 실패 표시·잘린 파일은 `incomplete` → T4·T6·T9 시험.
4. dialect 섞기: PG 파일을 MySQL Database 에 올리기(또는 반대), MySQL↔PG 비교, PG 버전에 ALTER·DMS → 모두 400 과 이유 → T8 시험.
5. `.tdm`: 옛 파일(user_version 10)은 mysql 로 가져오고, PG Database 를 내보내 다시 가져오면 dialect 와 PG 객체가 그대로이며, 같은 uid 를 다른 dialect 로 이어 붙이기·덮어쓰기는 거부 → T8·T9 시험.

## 실행 순서 (병렬 묶음)

사용자 지시("병렬로 처리할 수 있는건 여러 에이전트로")에 따라 파일이 겹치지 않는 작업은 따로 worktree(`.worktrees/pg-tN`, 브랜치 `pg/tN`)에서 동시에 하고, 통제자가 `feat/postgresql` 에 합친다.

| 묶음 | 작업 | 의존 |
|---|---|---|
| W1 | T1 ‖ T2 ‖ T3 | — (`pg/mod.rs`·`lib.rs` 충돌은 통제자가 푼다) |
| W2 | T4 ‖ T8 ‖ T10 | T4←T2·T3, T8·T10←T1 |
| W3 | T5 | T4 |
| W4 | T6 | T5 |
| W5 | T7 ‖ T9 | T6 (T9←T8) |
| W6 | T11 ‖ T12 | T7·T9 |
| W7 | T13, 최종 리뷰 | 전부 |

---

### Task 1: core — dialect 판별과 이름 제안

**Files:**
- Create: `crates/tdm-core/src/dialect.rs`, `crates/tdm-core/src/dialect/tests.rs`
- Modify: `crates/tdm-core/src/lib.rs`, `crates/tdm-core/src/suggest.rs` (+ 그 시험), `packages/core/src/suggest.ts`, `packages/core/test/suggest.test.ts`(있는 파일에 더하거나 새로)

**Interfaces:**
- Produces:
  - `pub enum Dialect { Mysql, Postgresql }` — serde `"mysql"`·`"postgresql"`, `pub fn as_str(self) -> &'static str`.
  - `pub enum DumpKind { Mysql, Postgresql, PgLegacy, PgCrossSchema, PgMarkdown }`, `pub fn sniff_dump(filename: &str, text: &str) -> DumpKind`.
  - `pub fn rejection(kind: DumpKind) -> Option<&'static str>` — 서버 400 문구(아래 그대로). `Mysql`·`Postgresql` 은 `None`.
  - `TargetSuggestion` 에 `dialect: Option<Dialect>` (`skip_serializing_if`), TS `dialect?: 'postgresql'`. `sniff_dump` 가 `Mysql` 이 아닐 때만 `Some(Postgresql)`.
- 문구:
  - PgLegacy: `td-export 0.1.53 이하에서 내보낸 PostgreSQL 정의서입니다. td-export 0.1.54 이상으로 다시 내보내 올리세요`
  - PgCrossSchema: `다른 스키마를 참조하는 FK 파일(.cross-schema-fk.sql)은 올리지 않습니다. 스키마 파일만 올리세요 (다른 스키마 FK 는 비교하지 않습니다)`
  - PgMarkdown: `PostgreSQL 은 SQL 정의서(.sql)만 받습니다. Markdown 정의서에는 CHECK·타입·시퀀스·함수·파티션이 없어 DDL 을 만들 수 없습니다`

판별 규칙: `Postgresql` = Global Constraints 의 헤더. `PgLegacy` = 2행이 `SET client_encoding = 'UTF8';` 인데 `Postgresql` 이 아님. `PgCrossSchema` = 1행이 `/* Cross-schema : ` 또는 `/* Cross-schema Foreign Keys` 로 시작. `PgMarkdown` = 확장자 `.md` 이고 (파일 이름의 마지막 `(…)` 안에 `@` 가 있음, 또는 형식 명세 §5 의 테이블 정보 행 가운데 `BASE TABLE` 행이 하나 이상이고 그 행들의 Engine 칸이 모두 비었음). 그 밖은 `Mysql`. 줄 끝 `\r\n` 과 UTF-8 BOM 은 무시한다.

- [ ] **Step 1: 실패하는 시험** — `dialect/tests.rs`:
  - `sniffs_every_pg_fixture`: `testdata/pg/td-export-0.1.59/pg{13,17,18}/v{1,2}/` 의 `*.sql`(cross-schema 제외) → `Postgresql`, `*.cross-schema-fk.sql` → `PgCrossSchema`, `*.md` → `PgMarkdown`.
  - `mysql_fixtures_stay_mysql`: `packages/core/test/fixtures/td-export-0152/` 의 sql·md 전부 → `Mysql`.
  - `legacy_pg_header_is_rejected`: `"/* Database : s */\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\nSET search_path = '';\nCREATE SCHEMA IF NOT EXISTS \"s\";\n"` → `PgLegacy`, `rejection(PgLegacy)` 가 위 문구.
  - `pg_markdown_without_at_is_detected_by_engine_cells`: pg17 v1 `public(...).md` 내용을 파일 이름 `public(prod-main).md` 로 → `PgMarkdown`.
  - `suggest.rs` 시험: `sales(127.0.0.1_55418@shop).sql` + pg18 v2 sales 내용 → `{format: sql, databaseName: "127.0.0.1:55418/shop", schemaName: "sales", dialect: postgresql}`; `public(db.local@app).sql` + PG 헤더 → `"db.local/app"`; `public(prod-main).sql` + PG 헤더 → `"prod-main"`. 기존 MySQL suggest 시험은 고치지 않고 통과한다(직렬화에 `dialect` 키 없음).
- [ ] **Step 2:** `cargo test -p tdm-core dialect suggest` → 컴파일 실패 확인.
- [ ] **Step 3:** 구현. `suggest.rs` 의 기존 `WITH_ENDPOINT`·`ENDPOINT_PORT`·`database_of` 를 PG 에서도 쓰되 `@db` 를 먼저 떼어 `{host[:port]}/{db}` 로 만든다.
- [ ] **Step 4:** `cargo test -p tdm-core` 전체, `npm --prefix packages/core run build:wasm && npm --prefix packages/core test -- suggest` 통과.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 정의서를 알아보고 Database 이름을 제안한다`

### Task 2: core — PG lexer·문장 나누기

**Files:**
- Create: `crates/tdm-core/src/pg/mod.rs` (`pub mod lexer;`), `crates/tdm-core/src/pg/lexer.rs`, `crates/tdm-core/src/pg/lexer/tests.rs`
- Modify: `crates/tdm-core/src/lib.rs` (`pub mod pg;`)

**Interfaces (Produces):**
- `pub enum ItemKind { Comment, Statement }`, `pub struct ScanItem { pub kind: ItemKind, pub text: String, pub line: usize }` — `line` 은 첫 글자의 1-기준 줄.
- `pub struct Scan { pub items: Vec<ScanItem>, pub unterminated: bool, pub cut: bool }`, `pub fn scan(text: &str) -> Scan`.
  - Statement `text` 는 첫 글자부터 끝 `;` 까지(포함) 원문 그대로. 문장 사이의 최상위 주석(`/* … */` 중첩 포함, `-- …` 줄 끝 전까지)은 Comment 항목. 문장 안의 주석은 문장 text 에 남는다.
  - `cut`: 마지막 문장이 `;` 없이 끝남(그 조각도 Statement 로 낸다). `unterminated`: 문자열·인용 식별자·달러 인용·블록 주석 안에서 끝남.
- `pub enum TokenKind { Word, QuotedIdent, String, DollarString, Number, Punct, Operator, Comment, Space }`, `pub struct Token { pub kind: TokenKind, pub start: usize, pub end: usize }`, `pub fn tokens(s: &str) -> Vec<Token>` (바이트 위치).
- `pub fn split_top_level(s: &str) -> Vec<String>` — 괄호 깊이 0 의 `,` 로 나누고 trim.
- `pub fn find_top_level_keyword(s: &str, keyword: &str) -> Option<usize>` — 깊이 0, 인용 밖, 대소문자 무시, 단어 경계.
- `pub fn read_ident(s: &str) -> Option<(String, usize)>` — 앞의 식별자 하나(`"a""b"` → `a"b`, 따옴표 없는 것은 소문자), 소비한 바이트.
- `pub fn read_qualified(s: &str) -> Option<(Option<String>, String, usize)>` — `[schema.]name`.
- `pub fn quote_ident(s: &str) -> String` (늘 `"…"`, `"` 두 번), `pub fn quote_literal(s: &str) -> String` (`'…'`, `'` 두 번), `pub fn unquote_literal(s: &str) -> Option<String>` (`'…'`·`E'…'`).
- 달러 인용 태그는 `$$` 또는 `$tag$`(`[A-Za-z_][A-Za-z0-9_]*`). `$1` 은 달러 인용이 아니다. `E'…'` 안의 `\'`·`\\` 를 안다. `standard_conforming_strings = on` 이므로 일반 `'…'` 의 `\` 는 보통 글자다.

- [ ] **Step 1: 실패하는 시험** — `semicolon_inside_dollar_quote_does_not_split` (`CREATE FUNCTION f() … AS $function$ BEGIN x; END; $function$;` → 문장 1개), `splits_statements_and_top_level_comments` (`/* A */\nCREATE TABLE t (x int);\n\n/* B */\nSELECT 1;` → Comment, Statement, Comment, Statement 와 각 줄 번호 1·2·4·5), `nested_block_comments` (`/* a /* b */ c */ SELECT 1;` → 주석 1개), `e_string_backslash_quote` (`SELECT E'a\'b;c';` → 문장 1개), `doubled_quotes` (`'a''b;'`, `"x""y;"`), `reports_cut` (`SELECT 1;\nCREATE TABLE t (` → cut=true, 문장 2개), `reports_unterminated` (`SELECT 'abc` → unterminated=true), `split_top_level_respects_nesting` (`a int, b numeric(12,2), CHECK ((x, y) > (1, 2)), c text DEFAULT 'a,b'` → 4개), `read_qualified_quoted` (`"Sales"."Order ""X"""` → (Some("Sales"), `Order "X"`)), `scans_all_pg_fixtures`: `testdata/pg/**/*.sql` 전부 cut=false·unterminated=false 이고 Statement 는 모두 `;` 로 끝난다.
- [ ] **Step 2:** `cargo test -p tdm-core pg::lexer` → 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** 통과 확인, `cargo clippy -p tdm-core --all-targets -- -D warnings`.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 덤프용 lexer 와 문장 나누기를 더한다`

### Task 3: core — PG 모델·객체 키·출력기

**Files:**
- Create: `crates/tdm-core/src/pg/model.rs`, `crates/tdm-core/src/pg/key.rs`, `crates/tdm-core/src/pg/print.rs`, `crates/tdm-core/src/pg/print/tests.rs`
- Modify: `crates/tdm-core/src/pg/mod.rs`, `crates/tdm-core/src/lib.rs` (T2 와 같은 줄 — 합칠 때 통제자가 푼다)

**Interfaces (Produces)** — serde `rename_all = "camelCase"`, `Option` 은 `None` 이면 생략, `bool` 중 `default` 표시가 있는 것은 `false` 면 생략, `kind` 는 정해진 글자만 받는다(MySQL `model.rs` 의 kind 처리와 같은 방식):
- `PgSchemaModel { dialect: "postgresql", name, extensions: Vec<PgExtension>, types: Vec<PgType>, sequences: Vec<PgSequence>, routines: Vec<PgRoutine>, tables: Vec<PgTable>, views: Vec<PgView>, evidence: Option<SchemaEvidence> }` (`SchemaEvidence`·`Fidelity` 는 `crate::model` 것).
- `PgTable { kind: "table", name, relkind: ordinary|partitioned|foreign, columns, constraints, indexes, partitionBy?, partitions, server?, options?, comment?, fidelity, parseError?, rawDdl? }`
  - `indexes` 는 하위 파티션 것까지 블록에 나온 순서 그대로 한 목록이다(td-export 가 OID 순으로 섞어 낸다). `PgIndex { name, table, def }` — `table` 은 `ON` 대상(자기 또는 하위 파티션)의 이름, `def` 는 `pg_get_indexdef` 원문(`;` 없음).
  - `partitions: Vec<PgPartition { name, of, bound, partitionBy?, server?, options?, columnOptions: Vec<{column, options}>, constraints: Vec<PgConstraint>, comment? }>` — `of` 는 바로 위 부모 이름, `bound` 는 `FOR VALUES …` 또는 `DEFAULT`.
- `PgColumn { name, type, collation?, notNull, notNullName?, notNullNoInherit (default), identity?, generated?, default?, defaultDeferred (default), comment?, fdwOptions? }` — `notNullName` 은 원문에 `CONSTRAINT "n" NOT NULL` 이 있을 때만, `defaultDeferred` 는 기본값이 `/* Foreign Keys */` 의 `ALTER TABLE … ALTER COLUMN … SET DEFAULT` 에서 왔을 때.
- `PgIdentity { always: bool, sequenceName?, options? }` — `sequenceName` 은 원문의 `"s"."q"`, `options` 는 `START WITH … CACHE n[ CYCLE]` 원문.
- `PgGenerated { expr, stored: bool }` — `expr` 는 `GENERATED ALWAYS AS (` 와 짝 `)` 사이 원문.
- `PgConstraint { name, kind: primary|unique|check|exclude|foreign|notnull, def, deferred (default) }` — `def` 는 `CONSTRAINT "n" ` 뒤 원문(`NOT VALID` 포함), `deferred` 는 Foreign Keys 섹션에서 온 것.
- `PgView { kind: "view"|"materialized_view", name, options?, checkOption?, body, indexes: Vec<PgIndex>, comment?, columnComments: Vec<{column, comment}>, fidelity, parseError?, rawDdl? }`
- `PgRoutine { kind: "function"|"procedure", name, fname, args, returns?, def, afterTables (default), fidelity, parseError?, rawDdl? }` — `name` 은 Global Constraints 의 `이름(인자 타입)`, `args` 는 괄호 안 원문, `def` 는 `pg_get_functiondef` 원문(끝 `;` 없음), `afterTables` 는 `/* Functions using table row types */` 섹션에서 왔을 때.
- `PgSequence { kind: "sequence", name, dataType?, start, increment, min, max, cache, cycle, ownedBy?: {table, column}, fidelity, parseError?, rawDdl? }` (수는 원문 글자 그대로 `String`)
- `PgType { kind: "type", name, typeKind: enum|domain|composite|range, labels?, def, extra: Vec<String>, fidelity, parseError?, rawDdl? }` — `labels` 는 enum 만, `def` 는 CREATE 문 원문(`;` 없음), `extra` 는 뒤따르는 `ALTER DOMAIN … NOT VALID` 등.
- `PgExtension { kind: "extension", name, schema, fidelity }`
- `key.rs`: `pub fn object_key(kind: &str, name: &str) -> String` = `"{kind}:{name}"` (대소문자 그대로), `pub fn routine_name(fname: &str, identity_args: &[String]) -> String`.
- `print.rs`:
  - `pub fn print_table_blocks(schema: &str, t: &PgTable, sequences: &[PgSequence]) -> (String, Vec<String>)` — (블록 본문: 문장을 `\n` 으로 이은 것, Foreign Keys 섹션 문장들). td-export 순서(형식 명세 §2.4·§2.6)를 그대로 낸다. `OWNED BY` 줄은 `ownedBy.table == t.name` 인 시퀀스를 컬럼 순서로.
  - `pub fn print_view(schema: &str, v: &PgView) -> String`, `print_routine(r) -> String`(= `def` + `;`), `print_sequence(schema, s)`, `print_type(t)`, `print_extension(e)`.
  - `pub fn print_object(model: &PgSchemaModel, kind: &str, name: &str) -> Option<String>` (테이블은 본문 + `\n` + Foreign Keys 문장들), `pub fn print_model(model: &PgSchemaModel) -> IndexMap<String, String>` (`object_key` → 글).

- [ ] **Step 1: 실패하는 시험** — `print/tests.rs` 에서 손으로 만든 모델을 출력해 fixture 원문과 바이트 비교한다(원문은 `include_str!` 한 파일에서 블록을 잘라 쓴다): `prints_partitioned_table_block` (pg18 v2 sales `order_events` 블록 전체), `prints_table_with_owned_sequence_and_comments` (`orders`), `prints_generated_and_identity_columns` (`order_items`, `shipments`), `prints_materialized_view_with_index` (`mv_daily_sales`), `prints_view` (`v_order_summary`), `prints_sequence_enum_domain_routines` (Extensions 섹션의 각 문장), `prints_foreign_key_statements` (Foreign Keys 섹션의 `payments` 두 줄 → `print_table_blocks` 의 두 번째 값), `object_key_is_case_sensitive` (`object_key("table","Orders") != object_key("table","orders")`), `model_json_omits_defaults` (`notNullNoInherit:false` 등이 직렬화에 없음, `dialect` 은 `"postgresql"`).
- [ ] **Step 2:** `cargo test -p tdm-core pg::print` → 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** 통과·clippy.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 스키마 모델과 출력기를 더한다`

### Task 4: core — PG 파서와 완전성 판정

**Files:**
- Create: `crates/tdm-core/src/pg/parse.rs`, `crates/tdm-core/src/pg/parse/` (필요한 만큼 나눈다: `relation.rs`, `objects.rs`, `deferred.rs`, `tests.rs`), `crates/tdm-core/src/pg/evidence.rs`
- Modify: `crates/tdm-core/src/parse_dump.rs` (`ParseWarningKind` 에 `Sequence`·`Type`·`Extension` — serde 소문자), `crates/tdm-core/src/pg/mod.rs`

**Interfaces:**
- Consumes: T2 `scan`·`tokens`·`split_top_level`·`read_qualified`·`unquote_literal`, T3 모델·`print_*`·`routine_name`.
- Produces:
  - `pub struct PgParsedDump { pub model: PgSchemaModel, pub warnings: Vec<ParseWarning> }` (`ParseWarning`·`ParseWarningCode` 는 MySQL 것), `pub fn parse_pg_dump(text: &str) -> PgParsedDump` (실패 없음 — 문제는 경고·`parseError` 로).
  - `pub fn pg_target_evidence(model: &PgSchemaModel) -> SchemaEvidence` — MySQL `target_evidence` 와 같은 규칙(식별 불가 파싱 실패 → incomplete, 객체 0개 → incomplete, 그 밖은 저장된 증거, 없으면 unknown).
  - `pub const PG_NO_TRAILER: &str = "td-export 0.1.59 이하의 PostgreSQL 정의서에는 끝 표시가 없어 끝까지 내보냈는지 확인할 수 없습니다 — 끝 표시(/* PostgreSQL database dump complete */)를 쓰는 td-export 로 다시 내보내면 DROP 문장을 SQL 로 냅니다";`
- 문장 갈래(머리 키워드): 헤더 `SET` 4줄, `CREATE SCHEMA IF NOT EXISTS`, `CREATE EXTENSION`, `CREATE SEQUENCE`, `CREATE TYPE`, `CREATE DOMAIN`, `ALTER DOMAIN`, `CREATE OR REPLACE FUNCTION|PROCEDURE`, `CREATE [FOREIGN ]TABLE … (` / `… PARTITION OF …`, `ALTER FOREIGN TABLE … ALTER COLUMN … OPTIONS`, `ALTER TABLE … ADD CONSTRAINT`, `ALTER TABLE … ALTER COLUMN … SET DEFAULT`, `CREATE [UNIQUE ]INDEX`, `ALTER SEQUENCE … OWNED BY`, `COMMENT ON TABLE|COLUMN|VIEW|MATERIALIZED VIEW|FOREIGN TABLE`, `CREATE VIEW`, `CREATE MATERIALIZED VIEW`. 그 밖은 `NonSchema` 경고(그 줄).
- 객체마다 원문 블록과 출력기 결과를 바이트 비교해 다르면 `RoundTrip` 경고 + `rawDdl`(원문). 읽지 못하면 `ParseError` 경고 + `parseError`·`rawDdl`, 이름을 못 찾으면 `UNIDENTIFIED_NAME`.
- 증거(`evidence.rs`, 앞 규칙이 먼저): 비스키마 문장 → incomplete / unterminated·cut → incomplete(잘린 문장의 객체) / 실패 표시 → incomplete(`objects` = 그 `/* Table : x */` 의 x, preamble 실패면 빈 목록 + 사유) / 마지막 최상위 항목이 끝 표시 → complete / 그 밖 → unknown(`PG_NO_TRAILER`).

- [ ] **Step 1: 실패하는 시험** — `parse/tests.rs`:
  - `parses_all_fixtures_cleanly`: 13·17·18 × v1·v2 × public·sales 의 `.sql` → 경고 0개, `evidence.level == Unknown`, `reason == PG_NO_TRAILER`.
  - `pg18_v2_sales_object_counts`: tables 5 (`order_events, order_items, orders, payments, shipments`), views 2 (`mv_daily_sales` 는 kind `materialized_view`), routines 2 (`fn_order_total(bigint)`, `sp_cancel_order(bigint, text)`), sequences 2, types 2 (enum `order_status` labels 5개, domain `money_amount`), `order_events.partitions` 3개, `orders` 의 `uq_orders_order_no` 는 inline, `payments` 의 FK 2개는 `deferred`, `order_no_seq` 는 ownedBy 없음, `orders_order_id_seq.ownedBy == {orders, order_id}`.
  - `trailer_makes_complete`: fixture 끝에 `/* PostgreSQL database dump complete */\n` → Complete.
  - `failure_marker_makes_incomplete`: `/* Table : orders */` 블록 문장을 실패 표시로 바꿈 → Incomplete, `objects == ["orders"]`, 모델에 `orders` 없음.
  - `cut_file_is_incomplete`: 끝 문장 중간에서 자름 → Incomplete.
  - `non_schema_statement_warns`: `INSERT INTO "s"."t" VALUES (1);` 추가 → `NonSchema` 경고와 줄 번호.
  - `function_overloads_get_distinct_names`: `s.f(a integer)` 와 `s.f(a text)` → `f(integer)`, `f(text)`. `OUT` 인자는 이름에서 빠진다(`s.g(a integer, OUT b text)` → `g(integer)`).
  - `mixed_case_names_are_kept`: `CREATE TABLE "s"."Orders"` 와 `"s"."orders"` → 테이블 2개.
  - `pg18_not_null_name_and_deferred_default`: `"c" integer CONSTRAINT "x_c_nn" NOT NULL` → `notNullName == Some("x_c_nn")`; Foreign Keys 섹션 `ALTER TABLE "s"."t" ALTER COLUMN "c" SET DEFAULT nextval('o.q'::regclass);` → 그 컬럼 `default`·`defaultDeferred`.
- [ ] **Step 2:** 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** `cargo test -p tdm-core` 전체 통과(MySQL 시험 포함), clippy.
- [ ] **Step 5:** 커밋 `feat: td-export PostgreSQL 정의서 파서와 완전성 판정을 더한다`

### Task 5: core — PG diff

**Files:**
- Create: `crates/tdm-core/src/pg/diff.rs`, `crates/tdm-core/src/pg/diff/` (`tables.rs`, `objects.rs`, `rewrite.rs`, `tests.rs`)
- Modify: `crates/tdm-core/src/pg/mod.rs`

**Interfaces:**
- Consumes: T3 모델, T4 `parse_pg_dump`·`pg_target_evidence`, T2 `tokens`.
- Produces (serde camelCase):
  - `pub struct PgSchemaDiff { dialect: "postgresql", schema: String, tables: Vec<PgTableDiff>, views: Vec<Change<PgView>>, routines: Vec<Change<PgRoutine>>, sequences: Vec<Change<PgSequence>>, types: Vec<Change<PgType>>, extensions: Vec<Change<PgExtension>>, rename_candidates: Vec<RenameMapping>, ignored_renames: Vec<IgnoredRename>, target_evidence: SchemaEvidence }` (`schema` = TARGET 모델 이름)
  - `pub struct PgTableDiff { op: Op, name, old_name?, from?: PgTable, to?: PgTable, fields: Vec<String>, columns: Vec<Change<PgColumn>>, constraints: Vec<Change<PgConstraint>>, indexes: Vec<Change<PgIndex>>, partitions: Vec<Change<PgPartition>> }` — `fields` 는 테이블 수준(`comment`, `partitionBy`, `relkind`, `server`, `options`).
  - `pub fn diff_pg_schemas(base: &PgSchemaModel, target: &PgSchemaModel, renames: &[RenameMapping]) -> PgSchemaDiff`
  - `pub fn is_empty(diff: &PgSchemaDiff) -> bool` (모든 변경 목록이 빔)
  - `pub fn effective_not_null_name(table: &str, column: &PgColumn) -> Option<String>` — NOT NULL 이면 `notNullName` 또는 `{table}_{column}_not_null`.
- 규칙:
  - 짝짓기는 이름 그대로(대소문자 구분). rename 매핑(table·column·index)을 먼저 적용하고, 적용하지 못한 매핑은 MySQL 과 같은 문구로 `ignored_renames`.
  - 비교 전에 BASE 쪽 글을 rename 에 맞게 고친다(`rewrite.rs`, 토큰 단위): 그 테이블의 컬럼 rename → 제약 `def`·인덱스 `def`·`default`·`generated.expr`·`partitionBy` 안의 식별자 토큰, 테이블 rename → FK `REFERENCES {schema}.{old}(` 와 인덱스 `ON {schema}.{old} `.
  - 인덱스는 이름과 `ON` 대상을 뺀 서명(`UNIQUE` 여부 + `USING` 뒤 글)으로 비교한다. 같은 테이블에서 지운 것·더한 것의 서명이 같으면 `Op::Rename` 하나로 합친다. 제약도 `def` 가 같으면 같은 방식.
  - 컬럼 순서는 비교하지 않는다. 컬럼 `fields`: `type`, `collation`, `notNull`, `notNullName`(실효 이름이 다를 때만), `identity`, `generated`, `default`, `comment`, `fdwOptions`.
  - 뷰: `kind`·`options`·`checkOption`·`body`·`comment`·`columnComments`·`indexes`. 루틴: `def`. 시퀀스: `dataType`·`start`·`increment`·`min`·`max`·`cache`·`cycle`·`ownedBy`. 타입: enum 은 `labels`, 그 밖은 `def`·`extra`. 확장: `schema`.
  - `rename_candidates`: 지운 테이블과 더한 테이블의 (컬럼 이름, 타입) 목록이 같으면 table 후보. 바뀐 테이블에서 지운 컬럼 하나에 type·notNull·default 가 같은 더한 컬럼이 정확히 하나이고, 그 더한 컬럼도 그 지운 컬럼 하나와만 맞으면 column 후보.
  - 시퀀스 `ownedBy` 와 identity·기본값의 시퀀스 이름 비교에도 테이블·컬럼 rename 을 먼저 적용한다.
  - `target_evidence = pg_target_evidence(target)`.

- [ ] **Step 1: 실패하는 시험** — `diff/tests.rs` (fixture 는 `include_str!`):
  - `same_dump_diff_is_empty`: 모든 fixture 자기 자신 비교 → `is_empty`.
  - `pg17_and_pg18_v1_are_equal`: pg17 v1 public vs pg18 v1 public, sales 도 → `is_empty`.
  - `v1_to_v2_public_changes` (pg17, renames `[{table, from: wishlists, to: favorites}, {column, table: customers, from: full_name, to: display_name}]`): `customers` 의 테이블 `fields == [comment]`, columns = add `marketing_opt_in`, modify `phone`[type, comment], modify `country_code`[notNull], rename `full_name`→`display_name`; constraints = drop `chk_customers_birth_date` 만(`customers_full_name_check` 는 rewrite 로 같음); indexes = add `ix_customers_created_at`, drop `ix_customers_signup_date`; `products` = drop column `weight_grams`, `stock_qty`[type], `description`[notNull], add `chk_products_cost_nonneg`, drop `products_public_id_key`, index rename `ix_products_category_incl`→`ix_products_category_covering`; `categories` = `sort_order`[default], add `uq_categories_parent_name`; `favorites` = op rename, 그 밖 변경 없음; `legacy_notes` = drop; routines = modify `fn_product_display_name(character varying, character varying)`[def]; table·column 후보 없음(매핑으로 처리됨).
  - `v1_to_v2_sales_changes` (pg17): `orders.currency`[default], `payments` 제약 `payments_order_id_fkey` modify, `order_events` partitions add `order_events_2027_01`, `shipments` add, types `order_status` modify[labels], views `v_order_summary` modify[body].
  - `rename_candidates_without_mapping`: renames 없이 pg17 public v1→v2 → `rename_candidates == [{kind: table, from: wishlists, to: favorites}, {kind: column, table: customers, from: full_name, to: display_name}]` (`marketing_opt_in` 은 타입이 달라 후보가 아니다).
  - `mixed_case_tables_are_distinct`, `overloaded_functions_pair_by_signature` (BASE `f(integer)`·`f(text)`, TARGET `f(text)` 만 본문 변경 → drop `f(integer)`, modify `f(text)`).
  - `pg18_not_null_effective_name`: BASE `t.c` NOT NULL 이름 없음, TARGET 같은 컬럼 `notNullName: "t_c_not_null"`(기본 이름) → 차이 없음.
- [ ] **Step 2:** 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** 통과·clippy.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 스키마 비교를 더한다`

### Task 6: core — PG DDL 생성

**Files:**
- Create: `crates/tdm-core/src/pg/ddl.rs`, `crates/tdm-core/src/pg/ddl/` (`order.rs`, `table.rs`, `objects.rs`, `guard.rs`, `tests.rs`), `packages/core/test/fixtures/pg-scenarios/<name>/{base.sql,target.sql,expected.sql[,renames.json]}`
- Modify: `crates/tdm-core/src/ddl.rs` (`Kind` 에 `MaterializedView`·`Sequence`·`Type`·`Extension`, serde 글자 `materialized_view`·`sequence`·`type`·`extension`, `as_str` 도), `Kind` 를 빠짐없이 match 하는 공용 코드(`card_bundle.rs` 등 — 컴파일러가 알려 준다), `crates/tdm-core/src/pg/mod.rs`

**Interfaces:**
- Consumes: T5 `PgSchemaDiff`·`effective_not_null_name`, 공용 `Statement`·`StatementBody`·`Kind`·`Op`, `ddl_alter` 의 수동 확인 도우미, `completeness::UNVERIFIED_PREFIX`.
- Produces: `pub fn generate_pg_ddl(diff: &PgSchemaDiff) -> Vec<Statement>`. `sql` 은 끝 `;` 없이(공용 `render_ddl`/`statement_text` 가 붙인다), 문장 하나에 SQL 하나. 객체 이름(`object`)은 TARGET 이름(지우는 것은 BASE 이름). 하위 파티션·인덱스·제약·코멘트 문장의 `object`·`kind` 는 그 테이블(`table`).
- 순서·문장 규칙: 설계 §8.1·§8.2·§8.3 그대로. 덧붙임:
  - 함수·프로시저를 만들거나 바꾸는 문장의 `sql` 은 `SET check_function_bodies = false;\n{def}`.
  - 새 하위 파티션은 `CREATE TABLE "s"."c" PARTITION OF "s"."p" {bound}` 만 낸다. 부모 인덱스와 서명이 같은 하위 파티션 인덱스는 PG 가 자동으로 만들므로 문장을 내지 않는다.
  - 컬럼 타입 변경은 `ALTER TABLE … ALTER COLUMN "c" TYPE {type}` (USING 없음). typmod `(…)`·배열 `[]` 를 뺀 기본 타입 이름이 바뀌면 `notes` 에 `자동 형변환이 없으면 USING 식을 붙여야 합니다`. 기본값이 있으면 앞에 `ALTER COLUMN "c" DROP DEFAULT`, 뒤에 TARGET 기본값으로 `SET DEFAULT`.
  - 바뀌는 테이블을 정의 글에 `{schema}.{table}`(인용 여부 무관)로 담은 뷰·MV, 그리고 그 뷰·MV 를 담은 뷰·MV 는 지웠다가(의존 역순) 다시 만든다. MV 를 만들 때마다(새것·재생성) 인덱스·코멘트 뒤에 `REFRESH MATERIALIZED VIEW "s"."m"` 문장을 따로 낸다(`kind: materialized_view`, `op: modify`).
  - NOT NULL 이름(PG18): 양쪽 다 NOT NULL 이고 실효 이름이 다르며 한쪽 이상에 `notNullName` 이 있으면 `ALTER TABLE … RENAME CONSTRAINT "{base 실효}" TO "{target 실효}"`. 둘 다 없으면 문장을 내지 않는다.
  - 증거 가드(`guard.rs`): 부재 기반 파괴 문장(Global Constraints 목록)은 `target_evidence.level != Complete` 면 수동 확인 + `evidence_hold: Some(true)`, 사유 `{UNVERIFIED_PREFIX}: {target_evidence.reason}`. `target_evidence.objects` 에 든 객체의 문장도 같다.
  - 지우는 테이블·컬럼이 `ownedBy` 로 가진 시퀀스는 PG 가 함께 지우므로 `DROP SEQUENCE` 를 내지 않는다. 새로 만드는 테이블이 쓰는 시퀀스는 테이블보다 먼저 만들고 `OWNED BY` 는 테이블 뒤에 낸다.
  - 안전 검사(`guard.rs`, 증거 가드 다음): 실행 문장마다 `pg::lexer::scan` 으로 문장 1개(함수 문장의 `SET check_function_bodies = false;` 머리는 허용)·`unterminated == false`·따옴표/달러 인용/주석 밖 `\` 없음을 확인하고, 어기면 수동 확인(사유 `안전하게 실행할 수 없는 글이 들어 있습니다`). 지우고 다시 만드는 묶음(뷰·MV 재생성, 제약·인덱스 교체, 함수 DROP+CREATE, 생성 컬럼 재생성)은 한 문장이 수동이면 묶음 전체를 수동으로. `parseError` 가 있는 객체의 문장은 모두 수동.
  - 카드 묶음용 메타: FK 문장의 `fk_drops`·`fk_adds`(참조 테이블), 뷰 생성 문장의 `reads`(정의가 담은 같은 스키마 테이블·뷰).
- 시나리오 시험(`ddl/tests.rs`): 폴더마다 `render_ddl(&generate_pg_ddl(&diff_pg_schemas(parse(base), parse(target), renames)), false)` 를 `expected.sql` 과 바이트 비교(MySQL `ddl/tests.rs` 방식, `UPDATE_EXPECTED=1` 로만 다시 쓴다). `base.sql`·`target.sql` 은 td-export 형식(헤더 4줄 + `CREATE SCHEMA`)의 작은 파일이고, 끝 표시 줄이 있으면 complete 다.

- [ ] **Step 1: 실패하는 시나리오** (각 폴더 하나): `add-column-with-default`, `drop-column-held` (끝 표시 없음 → 수동 확인·`evidenceHold`), `drop-column-complete` (끝 표시 → `ALTER TABLE "s"."t" DROP COLUMN "c"`), `type-change-keeps-default`, `type-change-recreates-dependent-view`, `not-null-set-and-drop`, `renames-table-column-index` (renames.json), `index-auto-rename`, `check-and-unique-add-drop`, `fk-on-delete-change`, `enum-add-value` (`ALTER TYPE "s"."e" ADD VALUE 'x' AFTER 'y'`), `enum-remove-value-manual`, `view-change-recreates-dependents`, `function-body-replace`, `function-return-change-drops-first`, `new-partition-skips-child-index`, `comments-set-and-clear`, `new-table-identity-fk`, `sequence-options`, `extension-add`, `pg18-not-null-rename`, `mixed-case-and-overload`, `mv-recreate-refreshes`, `guard-backslash-in-default` (TARGET 기본값 글에 `0 \! echo x` → 수동, 같은 묶음 문장도 수동), `type-change-base-type-note` (`text`→`integer`: USING 알림). 그리고 `fixture-v1-v2-public`·`fixture-v1-v2-sales` (pg17 v1·v2 fixture 를 복사하고 target 끝에 끝 표시를 덧붙인 complete 판, renames.json 은 T12 의 정방향 renames).
- [ ] **Step 2:** 실패 확인(`expected.sql` 없이 실패, 구현 뒤 생성).
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** `UPDATE_EXPECTED=1` 로 만든 `expected.sql` 을 하나씩 읽어 PostgreSQL 에서 그대로 돌 문장인지 확인하고(보고서에 확인 결과), `cargo test -p tdm-core` 전체·clippy 통과.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 마이그레이션 DDL 생성을 더한다`

### Task 7: core — WASM 이름과 TS 래퍼

**Files:**
- Create: `packages/core/src/pg.ts`(타입), `packages/core/src/rust/pg.ts`(래퍼), `packages/core/test/pg.test.ts`
- Modify: `crates/tdm-core/src/pg/mod.rs` (`pub fn dispatch`), `crates/tdm-core/src/api.rs` (`AREAS` 에 `crate::pg::dispatch, // pg.ts`, 시험용 타입 목록), `packages/core/src/index.ts`, `packages/core/src/parse-dump.ts`(`ParseWarning.kind` 에 `sequence`·`type`·`extension`), `packages/core/src/ddl.ts`(`Statement.kind` 에 4개)

**Interfaces (Produces, WASM 이름 → TS 함수):**
- `pgParseDump(text: string): PgParsedDump`
- `pgPrintModel(model: PgSchemaModel): Record<string, string>` (`object_key` → 글)
- `pgObjectKey(kind: string, name: string): string`
- `pgDiffSchemas(base: PgSchemaModel, target: PgSchemaModel, renames?: RenameMapping[]): PgSchemaDiff`
- `pgGenerateDdl(diff: PgSchemaDiff): Statement[]`
- TS 타입은 Rust serde 모양과 1:1 (`PgSchemaModel`, `PgTable`, …, `PgSchemaDiff`, `PgTableDiff`).

- [ ] **Step 1: 실패하는 시험** — `pg.test.ts`: fixture 하나를 `pgParseDump` → 경고 0개·테이블 수; `pgPrintModel` 의 `table:orders` 글이 원문 블록으로 시작; `pgObjectKey('table','Orders') !== pgObjectKey('table','orders')`; 시나리오 `drop-column-complete` 를 WASM 으로 돌린 `renderDdl(pgGenerateDdl(pgDiffSchemas(...)))` 가 그 `expected.sql` 과 같음.
- [ ] **Step 2:** `npm --prefix packages/core run build:wasm && npm --prefix packages/core test -- pg` → 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** `npm --prefix packages/core test` 전체, `npm --prefix packages/core run typecheck`(있으면), `cargo test -p tdm-core` 통과.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 기능을 WASM 과 @tdm/core 에 내보낸다`

### Task 8: server — dialect 배관(저장·막기·전송)

**Files:**
- Create: `crates/tdm-server/migrations/011_postgresql.sql`, `crates/tdm-server/tests/dialect.rs`
- Modify: `src/db/connection.rs` (`MIGRATIONS`), `src/repos/catalog.rs`, `src/routes/databases.rs` (PATCH 는 dialect 를 받지 않음 — 그대로 둠을 시험으로 고정), `src/services/ingest.rs` (판별), `src/repos/versions.rs` (`VersionMeta.dialect`), `src/services/diff_service.rs` (이종 400), `src/services/alter.rs` `check_base`, `src/routes/versions.rs` `alter_defaults`, `src/services/migration_service.rs`, `src/services/transfer/import.rs` (`SourceDatabase`·`plan_all`·`create_copy`·이어 붙이기/덮어쓰기), 버전 10 하드코딩 시험(`tests/db.rs`, `schema_v3.rs`, `routines.rs`, `backup.rs`, `evidence.rs` — `evidence.rs` 의 옛 DB 흉내는 `dialect` 열도 지운다), 골든 시험의 정규화(`tests/golden/replay.rs` `mask`·`dump_without_sessions`·`logical`, `tests/golden.rs` `stored`) — 골든 자료 파일은 고치지 않는다.
- (crate 경로는 `crates/tdm-server/` 기준)

**Interfaces:**
- Consumes: T1 `tdm_core::dialect::{Dialect, DumpKind, sniff_dump, rejection}`.
- Produces:
  - 011: `ALTER TABLE databases ADD COLUMN dialect TEXT NOT NULL DEFAULT 'mysql' CHECK (dialect IN ('mysql','postgresql'));` 와 004 방식(`-- foreign_keys: off` 첫 줄)의 `objects` 재생성 — `kind` CHECK 에 `'materialized_view','sequence','type','extension'` 을 더하고 id·색인·제약은 004 그대로. `PRAGMA user_version = 11`.
  - `ensure_database(conn, name, dialect: Dialect) -> Result<i64, ApiError>`: 있으면 dialect 가 같아야 한다. 다르면 400 `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요` / `이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요`. `create_database` 는 `dialect` 인자(웹이 안 쓰는 POST 는 기본 mysql 과 선택 `dialect` 필드).
  - `/api/tree` Database·`VersionMeta` JSON 에 `dialect: "postgresql"` (PG 일 때만).
  - 업로드: `sniff_dump` 가 `PgLegacy`·`PgCrossSchema`·`PgMarkdown` 이면 400 `rejection(...)`. `Postgresql` 은 이 작업에서는 400 `PostgreSQL 정의서 저장은 다음 단계에서 켭니다` (T9 가 바꾼다).
  - `GET /api/diff`·`PUT /api/diff/renames`: 두 버전 dialect 가 다르면 400 `MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다`.
  - PG 버전 ALTER(`POST /versions/:id/alter`, `GET /versions/:id/alter-defaults`): 400 `ALTER 적용은 MySQL 버전에서만 할 수 있습니다`. DMS(`POST /api/migrations`, `GET /api/migration-flow`)에 PG 스키마: 400 `DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다`.
  - `.tdm` 가져오기: 새 Database 는 원본 dialect 로 만든다. 같은 uid 로 이어 붙이기·덮어쓰기할 대상의 dialect 가 다르면 그 Database 는 거부(기존 거부 보고 형식, 이유 `dialect 가 다릅니다 (파일 {a}, 이 앱 {b})`).

- [ ] **Step 1: 실패하는 시험** — `tests/dialect.rs`: `migration_011_adds_dialect_default_mysql`(옛 v10 DB 를 열면 모든 Database 가 mysql, `objects` 에 새 kind 넣기 가능), `tree_and_meta_have_no_dialect_key_for_mysql`, `pg_dialect_database_shows_dialect`(직접 행을 만들어), `rejects_legacy_cross_schema_and_markdown_pg_files`(fixture 의 `.cross-schema-fk.sql`·`.md`·합성 legacy 헤더 → 400 과 문구), `rejects_dialect_mismatch_upload`(PG Database 에 MySQL 파일 → 400), `rejects_cross_dialect_diff`, `rejects_alter_and_dms_for_pg`, `patch_ignores_dialect`, `tdm_roundtrip_keeps_dialect`, `old_tdm_imports_as_mysql`, `tdm_merge_rejects_dialect_mismatch`.
- [ ] **Step 2:** `cargo test -p tdm-server --test dialect` → 실패 확인.
- [ ] **Step 3:** 구현. 버전 10 하드코딩·골든 정규화를 고친다(골든 자료 파일은 그대로).
- [ ] **Step 4:** `cargo test --workspace` 전체 통과(골든 포함), clippy.
- [ ] **Step 5:** 커밋 `feat: Database 에 dialect 를 두고 PostgreSQL 과 섞이는 요청을 막는다`

### Task 9: server — PG 저장·읽기·비교

**Files:**
- Create: `crates/tdm-server/tests/pg.rs`
- Modify: `src/services/ingest.rs` (PG 파싱·객체 kind/키·`model_hash`·빈 스키마 규칙·업로드 허용), `src/repos/versions.rs` (`load_version` 이 PG 객체를 `PgSchemaModel` 로 모음, `pg_schema_model()`), `src/services/diff_service.rs` (PG 갈래), `src/routes/diff.rs` (rename 목적지 충돌 검사: PG 는 대소문자 구분), `src/repos/evidence.rs` (`PG_JUDGE_REV: i64 = 1`), `src/services/evidence_backfill.rs` (dialect 에 맞는 파서·개정 번호), `src/services/transfer/bundle.rs` `is_object_model` (PG Database 는 PG 타입으로 검사), `src/services/transfer/merge.rs` (PG 객체 키), `tests/judge_rev.rs` (PG fixture 스냅숏 — PG 파서 출력이 바뀌면 `PG_JUDGE_REV` 를 올리게)

**Interfaces:**
- Consumes: T4 `parse_pg_dump`·`pg_target_evidence`, T5 `diff_pg_schemas`, T6 `generate_pg_ddl`, T3 `object_key`, T8 dialect 열.
- 규칙:
  - PG 객체 kind: `table`, `view`, `materialized_view`, `function`, `procedure`, `sequence`, `type`, `extension`. 객체 식별 키는 `(kind, name)` 대소문자 그대로.
  - `model_hash`(PG): `canonical_json({extensions, routines, sequences, tables, types, views})` 의 sha256, 각 목록은 이름순. MySQL 해시 함수는 그대로.
  - 빈 스키마: PG 헤더가 있으면 객체 0개도 받는다(MySQL `/* Database : x */` 규칙과 같은 뜻).
  - PG 업로드의 `schemaName` 은 헤더 스키마 이름과 같아야 한다 — 다르면 400 `PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({x})과 같아야 합니다`.
  - PG diff 는 두 버전의 Schema 이름이 같아야 한다 — 다르면 400 `PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({a} ↔ {b})`.
  - `GET /api/diff` (PG): `diff_pg_schemas` → `generate_pg_ddl` → 오래된 모델이면 `hold_all_statements` → `render_ddl(…, false)`. 응답 키는 MySQL 과 같고 `diff`·`baseModel`·`targetModel` 에 `dialect`.
  - 기동 backfill: PG 버전은 `PG_JUDGE_REV` 와 비교하고 PG 파서로 다시 판정한다.

- [ ] **Step 1: 실패하는 시험** — `tests/pg.rs`: `uploads_pg_fixture_and_creates_pg_database`(이름 `127.0.0.1:55417/shop`, dialect postgresql, 객체 kind 별 수), `reupload_same_dump_is_duplicate`, `diff_v1_v2_returns_pg_statements`(renames 를 PUT 한 뒤 statements 에 `ALTER TABLE "public"."customers" RENAME COLUMN "full_name" TO "display_name"` 포함, DROP 은 `evidenceHold`), `trailer_dump_makes_drops_executable`(fixture + 끝 표시 줄), `overloaded_functions_stored_separately`, `mixed_case_tables_stored_separately`, `rename_conflict_check_is_case_sensitive_for_pg`, `tdm_roundtrip_keeps_pg_objects`, `backfill_rejudges_only_pg_versions`, `rejects_schema_name_not_matching_header`, `rejects_pg_diff_between_different_schema_names`.
- [ ] **Step 2:** 실패 확인.
- [ ] **Step 3:** 구현(T8 의 임시 400 을 없앤다).
- [ ] **Step 4:** `cargo test --workspace` 전체·clippy.
- [ ] **Step 5:** 커밋 `feat: PostgreSQL 정의서를 저장하고 비교한다`

### Task 10: web — dialect 배관

**Files:**
- Modify (`apps/web/src/` 기준): `api/types.ts` (`TreeDatabase.dialect?`, `VersionMeta.dialect?`, `ObjectKind` 에 4개, `isPg(x)` 도우미는 만들지 말고 `x.dialect === 'postgresql'`), `meta.ts` (`APP_ENGINE = 'MySQL · PostgreSQL'`), `features/upload/UploadDialog.tsx` (제안의 `dialect` 를 보이고, PG 파일은 MySQL 미리보기 파싱을 건너뜀, PG 파일의 Schema 입력은 제안값으로 고정(읽기 전용), 옛 `host_port` 이름 고르기는 MySQL 만), `pages/HomePage.tsx`·`layout/Sidebar.tsx` (PG Database 에 `PostgreSQL` 표시, PG 트리 그룹: 테이블·뷰·머티리얼라이즈드 뷰·함수·프로시저·시퀀스·타입·확장, PG 루틴 키는 대소문자 그대로), `hooks/useSchemaContext.ts` (`OBJECT_KINDS` 에 4개), `layout/VersionPicker.tsx` (현재 Schema 와 같은 dialect 만), `pages/SchemaPage.tsx` (PG 는 전환 탭 숨김), `pages/HistoryPage.tsx` (PG 는 ALTER 적용 버튼 숨김)
- Test: `apps/web/test/` 의 해당 파일(sidebar, upload, pages, shell 등)에 PG 사례 추가

**Interfaces:**
- Consumes: T1 `TargetSuggestion.dialect`, T8 응답의 `dialect`.

- [ ] **Step 1: 실패하는 시험**: `sidebar shows PG groups and badge`, `version picker lists only same-dialect schemas`, `history page hides ALTER for pg`, `schema page hides migration tab for pg`, `upload shows PostgreSQL for pg file and suggests host:port/db` (Schema 입력 읽기 전용), `mysql screens unchanged`(기존 시험 그대로 통과).
- [ ] **Step 2:** `npm --prefix apps/web test` → 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** `npm --prefix apps/web test`, `npm --prefix apps/web run typecheck`(또는 루트 `npm run typecheck`) 통과.
- [ ] **Step 5:** 커밋 `feat: 웹에 PostgreSQL Database 표시와 MySQL 전용 기능 가리기를 더한다`

### Task 11: web — PG 비교 화면

**Files:**
- Create: `apps/web/src/features/diff/PgGridDiff.tsx`
- Modify: `features/diff/SummaryView.tsx`, `features/diff/DiffTab.tsx`, `features/diff/ObjectCard.tsx`, `lib/object-diff.ts` (PG 는 `pgPrintModel` 을 모델마다 한 번 불러 키로 찾음, 키는 `pgObjectKey`), `features/report/*` (HTML 보고서의 PG 객체), `pages/ObjectHistoryPage.tsx` (PG 객체 출력), `features/upload/UploadDialog.tsx` (PG 미리보기 경고를 `pgParseDump` 로)
- Test: `apps/web/test/` (diff·report·object history·upload 의 PG 사례)

**Interfaces:**
- Consumes: T7 `pgPrintModel`·`pgObjectKey`·`pgParseDump`·PG 타입, T9 `/api/diff` PG 응답.
- 화면: 요약에 종류별(테이블·뷰·MV·함수·프로시저·시퀀스·타입·확장) 수. 카드의 SQL 보기는 PG 출력 글의 줄 diff. 표 보기(PG 테이블만): 컬럼(이름·타입·NOT NULL·기본값·identity·생성식·collation·코멘트), 제약(이름·종류·정의), 인덱스(이름·정의), 하위 파티션(이름·경계). 루틴·시퀀스·타입·확장은 SQL 보기만. DDL 탭은 그대로.

- [ ] **Step 1: 실패하는 시험**: `pg diff summary counts kinds`, `pg table card grid shows columns constraints indexes partitions`, `pg object card sql view diffs printed text`, `report renders pg objects`, `object history prints pg revision`, `upload preview counts pg warnings`.
- [ ] **Step 2:** 실패 확인.
- [ ] **Step 3:** 구현.
- [ ] **Step 4:** `npm --prefix apps/web test`·typecheck·`npm run build` 통과.
- [ ] **Step 5:** 커밋 `feat: 웹에 PostgreSQL 비교 화면을 더한다`

### Task 12: 실제 PostgreSQL 실증 시험과 CI

**Files:**
- Create: `packages/core/test/pg.int.test.ts`, `packages/core/test/pg-it.ts`
- Modify: `packages/core/docker-compose.test.yml` (`pg13: postgres:13.23`, `pg17: postgres:17.12`, `pg18: postgres:18.7`, `POSTGRES_PASSWORD: test`, `container_name: tdm-pg-it-13|17|18`, 포트 `127.0.0.1:${PG13_PORT:-55613}:5432` 등 55613·55617·55618, healthcheck `pg_isready -U postgres`), `packages/core/package.json` (`"test:pg": "docker compose -f docker-compose.test.yml up -d --wait pg13 pg17 pg18 && PG_IT=1 vitest run test/pg.int.test.ts"`), `.github/workflows/docker.yml` (`test-postgres` 잡, `version.needs: [test, test-mysql, test-postgres]`)

**Interfaces:**
- Consumes: T7 WASM 함수, `testdata/pg/scripts/{v1-setup.sql,v2-migration.sql}`, `testdata/pg/td-export-0.1.59/pgNN/{v1,v2}/`.
- 환경: `PG_IT=1` 일 때만 돈다. `TD_EXPORT`(td-export 실행 파일, 기본 `td-export`), `PG13_CONTAINER`·`PG17_CONTAINER`·`PG18_CONTAINER`(기본 compose 이름), `PG13_PORT`… . SQL 실행은 `docker exec -i <container> psql -X -q -v ON_ERROR_STOP=1 -U postgres -d <db> -f -`(서버와 같은 버전의 psql). td-export 실행은 `testdata/pg/scripts/export.sh` 의 인자를 따르고 비밀번호는 `TD_EXPORT_PASSWORD=test` 환경으로만.
- 흐름(서버 버전마다): DB `fwd` = v1-setup → public·sales 정방향 DDL(BASE = v1 fixture, TARGET = v2 fixture 에 evidence complete 를 넣은 것, renames 아래) 실행 → td-export → 파싱 → TARGET 과 `pgDiffSchemas` 가 비어야 한다. DB `rev` = v1-setup + v2-migration → 역방향 DDL(BASE = v2, TARGET = v1 complete, 역 renames) → td-export → v1 과 비교해 남는 차이가 `sales` 의 type `order_status` labels 하나뿐이어야 한다(enum 값 삭제는 수동 확인). 스키마 순서는 public → sales.
- renames: 정방향 `[{kind:'table', from:'wishlists', to:'favorites'}, {kind:'column', table:'customers', from:'full_name', to:'display_name'}]`, 역방향은 반대.
- CI `test-postgres`: `test-mysql` 과 같은 준비(node·npm ci·Rust·wasm-bindgen·`npm run build:wasm`) + td-export 내려받기: `env` 에 `TD_EXPORT_VERSION: v0.1.59`, `TD_EXPORT_SHA256: 8dabe79d4cf4b339548ad88fd14f4dd5765ec59142a9b44fe5e310fcde1053a1`, `https://github.com/TeiNam/rdbms-table-definer/releases/download/${TD_EXPORT_VERSION}/td-export-linux-x86_64.tar.gz` 를 `sha256sum -c` 한 뒤 풀어(`td-export` 하나) `TD_EXPORT` 로 넘긴다. 서비스 컨테이너 id 는 `${{ job.services.pg13.id }}` 로 넘긴다.

- [ ] **Step 1:** 시험 작성(위 흐름, `describe.skipIf(!process.env.PG_IT)`).
- [ ] **Step 2:** 로컬 실행: `docker compose -f packages/core/docker-compose.test.yml up -d --wait pg13 pg17 pg18` 뒤 `TD_EXPORT=/Users/teinam/dev/table-define-exporter/target/debug/td-export PG_IT=1 npx vitest run test/pg.int.test.ts` (packages/core 에서). 실패하면 원인이 생성 DDL 이면 T6 코드를 고치고 시나리오를 더한다(보고서에 적는다).
- [ ] **Step 3:** 세 버전 모두 통과할 때까지 반복. 끝나면 `docker compose -f packages/core/docker-compose.test.yml rm -sf pg13 pg17 pg18`.
- [ ] **Step 4:** `docker.yml` 을 고치고 `npx --yes actionlint .github/workflows/docker.yml` 가 있으면 돌린다(없으면 YAML 파싱만 확인).
- [ ] **Step 5:** 커밋 `test: 실제 PostgreSQL 13·17·18 에서 생성 DDL 을 실증한다`

### Task 13: 문서

**Files:**
- Modify: `README.md`, `README.ko.md`, `crates/tdm-server/README.md`(·`README.ko.md` 가 있으면), `docs/superpowers/specs/2026-10-07-table-diff-manager-design.md:20` (dialect 경계가 이제 있다는 한 줄)

- [ ] **Step 1:** `~/.kiro/skills/readme-rule/SKILL.md` 를 읽고 따른다(배지 배너, 영어 README.md·한국어 README.ko.md).
- [ ] **Step 2:** 제목의 `(MySQL ver.)` 를 걷고 MySQL·PostgreSQL 지원을 적는다. PG 절: td-export 로 PG `.sql` 내보내기(0.1.54+), 올리는 파일(스키마 `.sql` 만, `.md`·`.cross-schema-fk.sql` 은 거부), Database 이름 규칙, 끝 표시와 DROP 수동 확인, 비교하지 않는 것(형식 명세 §9 요약, 다른 스키마 FK, 컬럼 순서), MySQL 전용 기능(ALTER 적용·DMS 전환). 서버 README: 응답의 `dialect`, 새 400 들.
- [ ] **Step 3:** 커밋 `docs: PostgreSQL 지원을 README 에 적는다`
