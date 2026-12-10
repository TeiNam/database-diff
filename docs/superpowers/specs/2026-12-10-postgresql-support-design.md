# PostgreSQL 지원 — 설계

상태: 설계(2026-12-10). 사용자가 "설계·구현·실제 기능 추가까지 진행"을 맡겼으므로, 열린 결정은 설계자가 정하고 §12 에 근거를 적는다.

참고 자료
- td-export PG 출력 형식 명세: [2026-12-10-td-export-pg-format.md](2026-12-10-td-export-pg-format.md) (파서는 이 문서를 기준으로 쓴다)
- 실제 출력 샘플: `testdata/pg/` (td-export 0.1.59, PostgreSQL 13.23·17.12·18.7, v1 과 v2 마이그레이션 뒤)

## 1. 목적

지금은 td-export 의 MySQL 정의서만 다룬다. PostgreSQL 을 쓰는 프로젝트도 같은 방식으로 정의서를 버전으로 쌓고, 두 버전의 차이를 보고, 그 차이를 만드는 **PostgreSQL DDL** 을 받을 수 있게 한다.

- 입력은 td-export(`../table-define-exporter`, 현재 저장소 이름 `TeiNam/rdbms-table-definer`)가 PostgreSQL 13–18 에서 뽑은 `.sql` 정의서다.
- 비교와 DDL 생성은 MySQL 과 거의 같은 수준이어야 한다: 요약·객체별 diff(SQL·표 보기)·트리, 정방향과 역방향 DDL, 이름 바꾸기 매핑, 이력, HTML 보고서, `.tdm` 내보내기·가져오기.
- 도구는 지금처럼 DDL 을 보여 주고 복사·내려받기만 한다. DB 에 실행하지 않는다.

## 2. 목표·비목표·반목표

목표
- PostgreSQL Database 에 td-export PG `.sql` 을 올려 버전을 쌓는다. 같은 내용을 다시 올리면 새 버전을 만들지 않는다.
- 두 PG 버전을 비교해 요약·객체 diff·표 보기·트리를 보여 준다.
- PG 객체 종류를 모두 비교한다: 테이블(파티션 부모와 하위 파티션, 외부 테이블 포함), 컬럼, 제약(PK·UNIQUE·CHECK·EXCLUDE·FK), 인덱스, 코멘트, 뷰, 머티리얼라이즈드 뷰, 함수, 프로시저, 시퀀스, 타입(enum·domain·composite·range), 확장.
- 차이를 만드는 PostgreSQL DDL 을 생성한다(정방향, 그리고 BASE·TARGET 을 바꿔 역방향). 이름 바꾸기 매핑(테이블·컬럼·인덱스)을 반영한다.
- 생성한 DDL 이 실제 PostgreSQL 에서 BASE 를 TARGET 으로 바꾸는지 CI 에서 확인한다(13·17·18).
- MySQL 경로의 동작과 응답은 한 바이트도 바꾸지 않는다.

비목표 (이번 범위 밖, 거부할 때 이유를 알린다)
- PG `.md` 정의서. CHECK, 타입, 시퀀스, 함수, 파티션, identity 종류가 빠져 있어 올바른 DDL 을 만들 수 없다.
- `.cross-schema-fk.sql` 파일. 다른 스키마를 참조하는 FK 는 비교하지 않는다(§4.3).
- PG 버전의 ALTER 스크립트 적용(MySQL 시뮬레이터는 MySQL 동작을 재현한 것이다).
- PG 스키마의 DMS 전환 매핑과 전환 탭.
- MySQL ↔ PostgreSQL 사이의 비교(이종 전환 비교).
- td-export 0.1.53 이하의 PG 출력.

반목표 (이렇게 되면 기능이 있어도 실패다)
- MySQL 사용자의 결과(응답 JSON, DDL, 골든 자료)가 달라진다.
- 잘린 PG 덤프 때문에 없는 객체를 지우는 DROP 이 실행 가능한 SQL 로 나온다.
- PG 에서 실행하면 실패하는 DDL 을 조용히 낸다. 자동으로 만들 수 없는 변경은 `[수동 확인 필요]` 주석으로 남기고 이유를 쓴다.

## 3. 용어와 계층

- **dialect**: Database 의 SQL 방언. 값은 `mysql` 또는 `postgresql`. `engine` 은 MySQL `ENGINE=` 표 옵션·MD 의 Engine 열과 겹쳐서 쓰지 않는다.
- PostgreSQL 은 인스턴스 → database → schema 3단계다. td-export 는 database 하나의 schema 하나를 파일 하나로 낸다.
  - 이 도구의 **Database = PostgreSQL database 하나**, **Schema = PostgreSQL schema 하나**로 둔다.
  - 같은 인스턴스의 다른 database 는 다른 Database 가 된다. `public` 이 database 마다 있어도 충돌하지 않는다.

## 4. 입력

### 4.1 받는 파일과 판별

| 파일 | 판별 | 처리 |
|---|---|---|
| td-export PG `.sql` 0.1.54+ | 1행 `/* Database : x */`, 2–5행이 `SET client_encoding = 'UTF8';` `SET standard_conforming_strings = on;` `SET search_path = '';` `SET check_function_bodies = false;` | 받는다 |
| td-export PG `.sql` 0.1.37–0.1.52 | 2행이 `SET client_encoding` 인데 5행이 위와 다르다 | 400: td-export 0.1.54 이상으로 다시 내보내라 |
| `.cross-schema-fk.sql` | 1행이 `/* Cross-schema : ` | 400: 스키마 파일만 올린다(다른 스키마 FK 는 비교하지 않는다) |
| PG `.md` | 본문이 먼저다. `BASE TABLE` 정보 행이 있으면 그 Engine 칸이 모두 비었을 때만 PG 다. 그 행이 없을 때(뷰만 있는 파일)만 파일 이름 마지막 `(…)` 에 `@` 가 있으면 PG 로 본다(`{schema}({…@db}).md`). `--source-label` 은 MySQL·PG 공통이라 라벨에 `@` 가 든 MySQL 파일도 있다 | 400: PostgreSQL 은 `.sql` 정의서만 받는다 |
| 그 밖 | 지금처럼 MySQL 로 본다 | 변화 없음 |

- 판별은 서버(`ingest`)가 내용으로 한다. 웹 미리보기는 같은 판별을 WASM 으로 부른다.
- 스키마 이름은 파일 이름이 아니라 `/* Database : x */` 와 `CREATE SCHEMA IF NOT EXISTS "x";` 에서 읽는다(파일 이름은 정리·`~N`·해시로 바뀔 수 있다).

### 4.2 Database 정하기

- 이름 제안: `{schema}({endpoint}[_{port}]@{database}).sql` → Database `{endpoint}[:{port}]/{database}`, Schema 는 헤더의 이름.
  - `--source-label` 로 뽑아 `@` 가 없으면 그 값을 그대로 제안한다.
  - MySQL 제안 규칙은 그대로다.
- 업로드 때 Database 가 없으면 파일의 dialect 로 만든다.
- 있는 Database 와 dialect 가 다르면 400 이다. 예: `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요`.
- dialect 는 만든 뒤 바꿀 수 없다(PATCH 가 받지 않는다). 같은 uid 는 같은 dialect 라는 전제를 `.tdm` 이 쓴다.
- PG 는 Schema 이름이 정의서 헤더의 스키마 이름과 같아야 한다(다르면 400). 정의 글(기본값·CHECK·인덱스·뷰·함수)에 스키마 이름이 들어 있어, 다른 이름으로 저장하면 DDL 의 한정자가 틀린다.

### 4.3 알려진 공백 (td-export 가 내지 않거나 이번에 비교하지 않는 것)

- 다른 스키마를 참조하는 FK 와 다른 스키마 identity 시퀀스를 쓰는 기본값(`.cross-schema-fk.sql`).
- td-export 가 출력하지 않는 것: 트리거, RLS 정책, 권한·OWNER, 집계 함수·연산자·캐스트, UNLOGGED·저장 파라미터·TABLESPACE, 상속(INHERITS), 시퀀스 현재값, 확장 VERSION. 형식 명세 §9 를 따른다.
- 컬럼 순서. PostgreSQL 은 컬럼 순서를 바꿀 수 없으므로 비교하지 않고, 새 컬럼은 끝에 더한다.
- 다른 스키마의 의존. diff 는 스키마 하나만 보므로, 다른 스키마의 뷰가 쓰는 컬럼의 타입을 바꾸거나 지우는 DDL 은 PG 가 오류로 멈춘다(조용히 틀리지는 않는다). 스키마 사이 순서는 사용자가 정한다.

## 5. 완전성(없어진 객체의 DROP)

MySQL 규칙은 "TARGET 이 끝까지 왔다고 확인되는 덤프일 때만 없어진 객체·컬럼·파티션을 지우는 문장을 SQL 로 낸다"이다. PG 에도 같은 규칙을 쓴다.

- td-export 0.1.54–0.1.59 의 PG SQL 에는 끝 표시(trailer)가 없다. 그래서 이 파일들은 `unknown` 이고, 없어진 객체를 지우는 문장은 `[수동 확인 필요]` 주석으로 나온다. 주석에는 "끝 표시가 있는 td-export 로 다시 내보내면 SQL 로 나온다"는 안내를 붙인다.
- td-export 에 PG 끝 표시를 더한다(별도 저장소 작업, §11 T12). 같은 작업에서 스키마 객체 조회(타입·시퀀스·함수·확장)가 실패하면 그 섹션 라벨 아래에 실패 표시를 쓰게 한다. 지금은 경고만 남고 섹션이 통째로 빠져, 끝 표시만으로는 완전하다고 잘못 판정하게 된다. `/* Foreign Keys */` 섹션 뒤 마지막 줄 `/* PostgreSQL database dump complete */` 이다(pg_dump 의 끝 줄 `-- PostgreSQL database dump complete` 와 같은 말). 헤더와 이 줄이 모두 있으면 `complete`, 헤더만 있으면 `unknown` 이다.
- 다음 중 하나면 `incomplete` 다: 헤더가 없다, `/* DDL 조회 실패` 표시가 있다, 마지막 문장이 `;` 로 끝나지 않는다, 알 수 없는 객체의 파싱 실패가 있다, 객체가 0개다(헤더와 끝 표시가 있어도 — MySQL 과 같은 규칙이다). 그래서 정말 비어 있는 TARGET 스키마와 견주면 없어진 객체의 DROP 이 모두 수동이다.
- 판정 결과는 MySQL 과 같은 `SchemaEvidence` 모양으로 저장한다. 이후 처리(`evidenceHold`, 버전 상속)는 공용 코드를 쓴다.

## 6. 데이터 모델

### 6.1 core PG 모델 (`crates/tdm-core/src/pg/model.rs`, camelCase serde)

```
PgSchemaModel { dialect: "postgresql", name, extensions, types, sequences, routines, tables, views, evidence? }
PgTable     { kind: "table", name, relkind: ordinary|partitioned|foreign, columns, constraints, indexes,
              partitionBy?, partitions: PgPartition[], server?, options?, comment?, fidelity, parseError?, rawDdl? }
PgColumn    { name, type, collation?, notNull, notNullName?, notNullNoInherit, identity?, generated?, default?,
              defaultDeferred, comment?, fdwOptions? }
              defaultDeferred = 기본값이 Foreign Keys 섹션의 ALTER TABLE … SET DEFAULT 에서 왔다
PgIdentity  { always: bool, sequenceName?, options? }         sequenceName·options 는 원문 (START WITH … CACHE n[ CYCLE])
PgGenerated { expr, stored: bool }                             stored=false 는 PG18 VIRTUAL
PgConstraint{ name, kind: primary|unique|check|exclude|foreign|notnull, def, deferred }
              def = pg_get_constraintdef 원문(NOT VALID 도 def 안에 있다)
              deferred = Foreign Keys 섹션에서 왔다(FK, NOT VALID CHECK·NOT NULL). notnull 은 PG18 NOT VALID NOT NULL
PgIndex     { name, table, def }                               table = ON 대상(자기 또는 하위 파티션), def = pg_get_indexdef 원문
PgPartition { name, of, bound, partitionBy?, server?, options?, columnOptions[], constraints, comment? }
              하위 파티션(부모 객체 안에 둔다). of = 바로 위 부모, 인덱스는 부모 테이블 indexes 에 table 로 둔다
PgView      { kind: "view"|"materialized_view", name, options?, checkOption?, body, indexes (MV), comment?, columnComments,
              fidelity, parseError?, rawDdl? }
PgRoutine   { kind: "function"|"procedure", name: "fname(identity 인자 타입)", fname, args, returns?,
              def (pg_get_functiondef 원문), afterTables: bool, fidelity, parseError?, rawDdl? }
              afterTables = /* Functions using table row types */ 섹션에서 왔다
PgSequence  { kind: "sequence", name, dataType?, start, increment, min, max, cache, cycle, ownedBy?{table, column},
              fidelity, parseError?, rawDdl? }
              dataType = smallint|integer|bigint (그 밖의 AS 글은 읽기 실패다), 수 칸은 정수 글
PgType      { kind: "type", name, typeKind: enum|domain|composite|range, labels? (enum), def (CREATE 원문),
              extra[] (뒤따르는 ALTER DOMAIN … NOT VALID 등 원문), fidelity, parseError?, rawDdl? }
PgExtension { kind: "extension", name, schema, fidelity }
```

- 원문을 지키는 모양이다. 구조로 나누지 않은 칸(인덱스·제약 def, 타입 def, 루틴 def·args)은 하류가 원문을 다시 읽는다(예: 도메인 `ALTER DOMAIN` 은 `def` 를 읽어 만든다). 왕복 불변식(출력기 결과 = 원문)이 이 원문을 보증한다.
- 확장 밖 모든 객체는 `kind`, `name`, `fidelity`(늘 `full`), `parseError?`, `rawDdl?` 를 가진다. MySQL 객체와 같은 규칙이다. 확장에는 `parseError`·`rawDdl` 이 없다 — 확장 문장을 읽지 못하면 객체 실패가 아니라 스키마 정의가 아닌 문장이 되어 업로드를 거부한다.
- 이름은 스키마 안에서의 이름이고 대소문자를 구분한다(td-export 는 늘 `"…"` 로 인용한다). 함수·프로시저는 오버로드 때문에 `이름(identity 인자 타입)` 을 이름으로 쓴다. 예: `fn_order_total(bigint)`.
- 하위 파티션은 부모 테이블 객체 안에 둔다(td-export 도 부모 블록 안에 낸다).
- NOT NULL 이름(PG18): 기본 이름 `{table}_{col}_not_null` 이 아닐 때만 `notNullName` 이 있다. 비교할 때는 실효 이름(`notNullName` 또는 기본 이름)으로 본다. 그래야 PG17 덤프끼리, 컬럼 이름을 바꾼 PG18 덤프가 헛되이 다르지 않다.

### 6.2 저장 (SQLite)

- 마이그레이션 011
  - `databases.dialect TEXT NOT NULL DEFAULT 'mysql' CHECK (dialect IN ('mysql','postgresql'))`.
  - `objects` 를 004 처럼 재생성해 `kind` CHECK 에 `materialized_view`, `sequence`, `type`, `extension` 을 더한다.
- 객체 식별 키: MySQL 은 지금 그대로(루틴은 소문자). PG 는 `(kind, name)` 을 대소문자 그대로 쓴다. 식별 키 함수 하나를 dialect 로 나눠 ingest, 버전 읽기, diff, `.tdm` 병합, 웹이 함께 쓴다.
- `model_hash`: PG 는 `{tables, views, routines, sequences, types, extensions}` 를 정렬한 canonical JSON 의 sha256 이다. MySQL 해시 함수는 그대로 둔다.
- 버전 읽기(`load_version`)는 Database 의 dialect 를 보고 PG 객체를 `PgSchemaModel` 로 모은다.
- 파서 개정 번호: PG 는 `PG_JUDGE_REV` 를 따로 둔다(MySQL `JUDGE_REV` 를 올리면 MySQL 버전 전체를 다시 판정하므로 분리한다). 기동 시 backfill 은 버전의 dialect 에 맞는 개정 번호와 비교한다.

## 7. 비교(diff)

`pg::diff_schemas(base, target, renames) -> PgSchemaDiff` (`crates/tdm-core/src/pg/diff.rs`)

- 결과 모양은 MySQL `SchemaDiff` 를 따른다. 그래야 요약·카드·트리 UI 를 dialect 분기 몇 곳만으로 함께 쓴다.

```
PgSchemaDiff {
  dialect: "postgresql",
  tables: PgTableDiff[],   { op add|drop|modify|rename, name, oldName?, from?, to?,
                             columns, constraints, indexes, partitions: Change<T>[], comment?, partitionBy?, relkind? }
  views: Change<PgView>[], routines: Change<PgRoutine>[], sequences, types, extensions: Change<T>[],
  renameCandidates, ignoredRenames, targetEvidence?,
  unchangedViews   (바뀌지 않았지만 의존 때문에 다시 만들 수 있는 뷰·MV 의 TARGET 정의)
}
Change<T> { op add|drop|modify|rename, name, oldName?, from?, to?, fields: string[] }
```

- 짝짓기: 이름으로 짝짓고, 이름 바꾸기 매핑(테이블·컬럼·인덱스)을 먼저 적용한다.
- 자동으로 이름 바꾸기로 보는 것: 같은 테이블 안에서 정의가 이름만 빼고 같은 인덱스·제약 한 쌍. 결과 상태가 DROP+CREATE 와 같고 더 싸다.
- 이름 바꾸기 후보(`renameCandidates`, 사용자 확인용): 지운 테이블과 새 테이블의 컬럼(이름·타입)이 같을 때, 같은 테이블에서 지운 컬럼 하나와 새 컬럼 하나의 타입·NOT NULL·기본값이 같을 때.
- 비교하지 않는 것: 컬럼 순서, 인덱스·타입·함수의 출력 순서(td-export 가 OID 순으로 낸다), `nextval('…'::regclass)` 안의 이름을 빼면 같은 기본값 차이는 비교한다.
- 비교 필드(`fields`)는 MySQL 처럼 바뀐 속성 이름 목록이다. 예: 컬럼 `type`, `collation`, `notNull`, `default`, `identity`, `generated`, `comment`.

## 8. DDL 생성

`pg::generate_ddl(&PgSchemaDiff) -> Vec<Statement>` (`crates/tdm-core/src/pg/ddl.rs`)

- `Statement` 는 MySQL 과 같은 모양을 쓴다(`object`, `kind`, `op`, `sql`, `comment`, `notes`, `depends`, …). 그래야 공용 `render_ddl`, `statementHeader`, `objectStatements`, `holdAllStatements` 와 DDL 탭을 그대로 쓴다. `kind` 에 PG 종류 4개를 더한다.
- 식별자는 늘 `"…"` 로 인용하고 스키마로 한정한다(`"sales"."orders"`).
- 함수·프로시저를 만들거나 바꾸는 문장마다 앞에 `SET check_function_bodies = false;` 를 붙인다(문장 하나만 복사해 돌려도 본문 검사로 멈추지 않게, td-export 파일과 같은 설정).

### 8.1 순서

1. 바뀌거나 없어질 FK 를 지운다. 바뀔 PK·UNIQUE 를 참조하는 FK 도 지운다.
2. 다시 만들 뷰·MV 를 의존 역순으로 지운다. 다시 만들 뷰는 정의가 바뀐 뷰, 타입을 바꾸거나 지울 컬럼의 테이블을 참조하는 뷰, 이 둘을 참조하는 뷰다. 참조는 td-export 처럼 정의 텍스트에서 `schema.name` 을 찾는다. TARGET 에 없는 뷰·MV 도 여기서 지운다(남아 있으면 그 뷰가 읽는 컬럼의 DROP·ALTER TYPE 을 PG 가 거부한다). 이 DROP 도 §5 의 완전성 판정을 따른다.
3. 시그니처나 반환 타입이 바뀌는 함수의 옛 것을 지운다.
4. 이름 바꾸기: 테이블 → 컬럼 → 인덱스 → 제약(자동). 맞바꾸기와 이어 바꾸기는 임시 이름(`__tdm_tmp_N`)을 거친다.
5. 확장 만들기, 타입 만들기·바꾸기(enum `ADD VALUE … BEFORE|AFTER`), 시퀀스 만들기·바꾸기. 새 타입끼리 같은 스키마 참조(composite 속성·배열 원소·domain 기반·range subtype·캐스트)가 있으면 쓰이는 타입을 먼저 만든다. 서로 무관하면 입력 순서다(서버는 PG 객체를 처음 저장한 순서로 넘기므로 덤프 순서와 다를 수 있다).
6. 행 타입을 쓰지 않는 함수·프로시저 만들기·바꾸기(`CREATE OR REPLACE` 에 TARGET 의 `def` 원문).
7. 새 테이블 만들기(FK 빼고, 하위 파티션·인덱스·코멘트·`OWNED BY` 포함).
8. 있는 테이블 바꾸기: 제약 지우기 → 인덱스 지우기 → 컬럼 지우기·더하기·바꾸기 → 제약 더하기 → 인덱스 만들기 → 코멘트. 파티션은 `CREATE TABLE … PARTITION OF`, `DETACH`/`ATTACH`.
9. 행 타입을 쓰는 함수(TARGET 덤프의 `/* Functions using table row types */` 에서 온 것).
10. 뷰·MV 만들기(의존 순), MV 인덱스·코멘트, 그리고 MV 마다 `REFRESH MATERIALIZED VIEW`(td-export 원문이 `WITH NO DATA` 라 채우지 않으면 조회가 실패한다. 따로 된 문장이라 건너뛸 수 있다).
11. FK 더하기.
12. 없어진 객체 지우기: 테이블·하위 파티션 → 함수 → 시퀀스 → 타입(그 타입을 쓰는 타입이 먼저). §5 의 완전성 판정을 따른다. 뷰·MV 는 2단계에서 지우고, 확장 지우기는 늘 수동이다(§8.4).

### 8.2 문장 규칙

| 변경 | 문장 |
|---|---|
| 컬럼 더하기 | `ALTER TABLE t ADD COLUMN "c" type [COLLATE] [NOT NULL] [GENERATED …] [DEFAULT …]`. DEFAULT 없는 NOT NULL(identity·생성 컬럼 아님)이면 "행이 있는 테이블에 더할 수 없다 — 기본값을 주거나 나눠 실행하라" 알림 |
| 컬럼 타입 | `ALTER COLUMN "c" TYPE type` (USING 없음 — 명시 캐스트는 `varchar(n)` 을 좁힐 때 값을 조용히 자르지만, 대입 캐스트는 길이 typmod(`varchar(n)` 등)와 numeric 전체 자릿수가 넘치는 값에서 오류로 멈춘다). 기본 타입이 바뀌면(typmod·배열 표시를 뺀 이름이 다름) "자동 형변환이 없으면 USING 식을 붙여야 합니다" 알림. 기본 타입이 같고 numeric 소수 자릿수(scale, typmod 없음은 제한 없음)나 time·timestamp·interval 소수 초 정밀도(typmod 없음은 6)가 줄면 대입 캐스트가 값을 오류 없이 반올림하므로 "기존 값이 오류 없이 반올림됩니다" 알림. 기본값이 있으면 앞에 `DROP DEFAULT`, 뒤에 `SET DEFAULT`. 생성 컬럼이 쓰는 컬럼이면 수동(§8.4) |
| 기본값 / NOT NULL | `SET DEFAULT`·`DROP DEFAULT` / `SET NOT NULL`·`DROP NOT NULL` |
| identity | 더하기 `ADD GENERATED … AS IDENTITY (…)`, 빼기 `DROP IDENTITY`, 종류 `SET GENERATED …`, 옵션 `SET INCREMENT BY …` 등. 시퀀스 이름이 다르면(따로 만든 두 DB) 수동 확인 — 사유는 이름이 다르다는 것이고 두 이름을 알린다. 한쪽에 시퀀스 글이 없으면(괄호 없는 identity) 이름을 몰라 "시퀀스 이름·옵션 글을 읽지 못함" 사유다. 옵션 글이 td-export 꼴이 아니어도 같은 사유다(§8.3 R3) |
| 생성 컬럼 식 | BASE 도 생성 컬럼이면 컬럼을 지우고 다시 더한다(계산 값이라 잃는 데이터가 없다). STORED → 일반은 `DROP EXPRESSION`. 일반 → 생성은 수동(§8.4) |
| 제약·인덱스 정의 변경 | 지우고 다시 만든다. 매핑으로 이름을 바꾼 인덱스의 정의(ON 대상·UNIQUE·`USING` 뒤 글)도 다르면 4단계 RENAME 뒤 새 이름으로 지우고 TARGET 정의로 만든다 |
| PG18 NOT NULL 이름 | 양쪽에 이름이 있고 실효 이름이 다르면 `RENAME CONSTRAINT` |
| 코멘트 | `COMMENT ON … IS '…'` / `IS NULL` |
| 시퀀스 옵션 | `ALTER SEQUENCE … AS/INCREMENT BY/MINVALUE/MAXVALUE/START WITH/CACHE/[NO] CYCLE`, `OWNED BY` |
| 도메인 | `ALTER DOMAIN … SET/DROP DEFAULT`, `SET/DROP NOT NULL`, `ADD/DROP CONSTRAINT` |
| 함수 본문·속성 | `CREATE OR REPLACE` (시그니처·반환 타입·인자 이름이 같을 때). 아니면 지우고 만든다 — 지우는 문장에 "EXECUTE 권한이 처음 상태로 돌아간다(새 함수는 PUBLIC 이 EXECUTE 할 수 있다), td-export 는 권한을 내지 않는다" 알림 |
| 뷰 | 지우고 다시 만든다(§8.1-2, 10) |
| 파티션 경계 | `DETACH PARTITION` 뒤 `ATTACH PARTITION … FOR VALUES …` |

### 8.3 안전 검사

- 실행할 문장마다 PG lexer 로 다시 읽어 확인한다: 문장이 하나다(알려진 머리만 허용 — 아래), 따옴표·달러 인용·주석 밖에 `\` 가 없다(psql 메타명령 `\!` 등을 막는다), 닫히지 않은 문자열·주석이 없다, 탭·줄바꿈 말고 제어 문자(`\r`, NUL 등)가 없다(서버·psql 이 lexer 와 다르게 줄을 끊거나 글을 자르는 틈을 막는다). lexer 의 인용 경계는 PG·psql 과 같게 둔다: `--` 주석을 `\r`·`\n` 에서 끝내고, 달러 인용 태그는 0x80 이상 바이트도 받는다(`[A-Za-z\200-\377_][A-Za-z\200-\377_0-9]*`). 같게 읽지 못하는 꼴은 거부한다(바로 아래). 끼운 절도 본다(아래 R1–R5). 어기면 수동 확인이다(사유 "안전하게 실행할 수 없는 글이 들어 있습니다"). 이 검사가 막는 것은 출력기가 낸 문장 모양 밖의 것이다: 다른 문장, psql 메타명령, 제어 문자로 어긋나는 문장 경계, ALTER 의 다른 동작, 타입 바꾸기의 USING, 시퀀스·identity 옵션 자리의 생성기 꼴 밖 글(RESTART, 옵션에 붙인 OWNED BY, 정수가 아닌 값 등), 컬럼 정의 두 자리(깊이 0 `ADD COLUMN` 뒤, `CREATE [FOREIGN] TABLE 이름 (` 의 컬럼 항목)에 끼운 컬럼 제약(R4), `PARTITION OF 부모` 와 경계 사이에 끼운 컬럼·제약 목록(R5). 그 밖의 조각 자리는 파서가 좁힌다(아래). 모양 안의 객체 정의 글(CHECK 식, 기본값, 뷰 본문의 내용)은 TARGET 이 정한 것이라 보지 않는다.
- lexer 가 서버·psql 과 토큰·문장 끝을 다르게 끊을 수 있는 꼴은 흉내 내지 않고 거부한다(scan.l REL_13/17/18·psqlscan.l 대조): 문자열 뒤 줄바꿈(`\n`·`\r`)이 든 공백·주석 다음의 `'…'`(서버는 앞 문자열로 이어 읽고 E'…' 면 `\'` 가 산다, psql 은 줄을 넘겨 잇지 않는다 — 문자열 종류를 가리지 않는다), 숫자 상수 바로 뒤나 `.` 하나 뒤의 이름 글자(`1.e5references`·`1abc`·`1_000`·`0x1F` — PG13·14, 15+, 16+ 가 저마다 다르게 읽는다), psql 변수 `:이름`·`:'이름'`·`:"이름"`·`:{?이름}`(LAST_ERROR_MESSAGE 는 앞 문장의 오류 글이다. 숫자만인 이름 `[1:2]` 는 된다), 문장을 끝내지 않는 `;`(psql 13 은 BEGIN ATOMIC 본문 안에서도 끊는다). 가드는 그 문장을 수동으로 돌린다. 파서는 앞의 둘이 든 문장의 객체를 읽지 못한 것(ParseError)으로 두고, 이어 쓰기는 문장 경계도 다를 수 있어 닫히지 않은 입력처럼 덤프 증거를 음성으로 둔다.
- 가드는 실행 문장의 `;` 마다 psql(psqlscan.l, 14–18 같음)의 문장 나누기 상태도 센다: 괄호 깊이(인용·주석·달러 인용 밖 `(`·`)`, 대괄호는 세지 않는다)와, 괄호 밖 첫 단어들이 `CREATE [OR REPLACE] FUNCTION|PROCEDURE` 인 문장의 begin 셈(14+: 괄호 밖의 인용 없는 `begin` +1 — ATOMIC 이 없어도, 이름·옵션의 `begin` 도 — begin 안의 `case` +1, `end` -1)이 0 이 아니거나 `)` 가 지나치면 수동이다. psql 은 그 `;` 에서 끊지 않고 뒤의 머리 줄과 다음 문장을 한 질의로 붙여 옛 인코딩·standard_conforming_strings 로 읽는다(13.23·17.12·18.7 의 UHC·SJIS·GBK 에서 끼운 DROP TABLE 이 실행됐다). 이 셈은 거부에만 쓰고, 이름이 `begin` 인 함수(pg_get_functiondef 는 인용하지 않는다)도 수동이다.
- 검사는 출력기가 객체마다 낸 문장 그대로 한다(출력 글을 `;` 로 다시 나누지 않는다). 모델 글 칸(뷰 본문, 기본값, 생성식, CHECK·EXCLUDE·FK def, 인덱스 def, 파티션 경계, 타입 정의, 루틴 def 등)에 여분의 문장·메타명령을 끼우면 출력기가 낸 한 문장 안에 남아 "문장이 하나다" 검사에 걸린다.
  - 이 검사는 업로드와 `.tdm` 두 길을 함께 막는다. 원문을 꾸민 덤프는 파서를 그대로 지난다. Foreign Keys 섹션의 `ADD CONSTRAINT`·`SET DEFAULT` 나머지 글, identity 옵션 글, 컬럼 타입 글은 원문 그대로 모델에 실린다. 그래서 `.tdm` 가져오기 대조로는 막지 못하고, 직접 업로드에도 같은 틈이 있다. 시퀀스 `AS` 타입 글은 파서가 smallint·integer·bigint 하나만 받는다. 다른 글이면 읽지 못한 시퀀스(이름을 아는 ParseError, 원문 그대로)라 그 시퀀스의 문장이 모두 수동이다. 컬럼 정의 조각도 파서가 좁힌다. 컬럼 줄의 타입 글은 괄호·인용 밖에 REFERENCES·CHECK·DEFAULT·NOT·NULL·CONSTRAINT·PRIMARY·UNIQUE·EXCLUDE·GENERATED·COLLATE·USING·ON·CASCADE 를 쓸 수 없다. 기본값(Foreign Keys 섹션의 미룬 기본값 포함)·생성식 글은 REFERENCES·CHECK·CONSTRAINT·PRIMARY·UNIQUE 를 쓸 수 없고, NOT·NULL·COLLATE 는 식이라 받는다. 비예약어 EXCLUDE·GENERATED 도 받는다 — pg_get_expr 가 컬럼 이름으로 인용 없이 내고(`(generated)`, `CASE WHEN exclude …`), 둘만으로는 `,`·`)` 없이 절을 열지 못한다(EXCLUDE 는 컬럼 제약이 아니고, 기본값 뒤 GENERATED 는 PG 오류다). 낱말은 대소문자를 가리지 않는다. 목록의 PG 예약어(kwlist.h 의 reserved: REFERENCES·CHECK·DEFAULT·NOT·NULL·CONSTRAINT·PRIMARY·UNIQUE·COLLATE·USING·ON)는 `.` 뒤·숫자 뒤에서도 늘 낱말로 센다. 이름으로 쓴 예약어는 td-export 가 늘 인용해 내고(ruleutils.c `quote_identifier`, `s."check"`), PG 는 `1.` 과 PG16+ 의 `1_0.` 을 숫자 상수로 읽어 그 뒤 낱말이 키워드다(`DEFAULT 1_0. references …`, `1./**/unique`). 한정 이름의 `.` 뒤 낱말이 이름인 것은 unreserved EXCLUDE·GENERATED·CASCADE 뿐이고(`s.cascade`, `s.exclude()`), 그 `.` 은 앞 토큰이 이름(인용 이름 포함)이거나 `)`·`]` 일 때만이다. PG16 의 밑줄·16진 숫자(`1_0`, `0x1F`)처럼 숫자에 이름 글자가 붙은 글은 lexer 가 PG 와 다르게 끊어 읽지 못한 객체다(위). 셋 모두 괄호·인용 밖 `,` 나 맞지 않는 괄호도 쓸 수 없다(`(`·`[` 는 종류까지 짝이 맞아야 한다). 어기면 읽지 못한 테이블(ParseError)이라 그 테이블의 문장이 모두 수동이다. 하위 파티션 경계 글은 `DEFAULT`·`FOR VALUES IN (…)`·`FOR VALUES FROM (…) TO (…)`·`FOR VALUES WITH (…)` 꼴만 받는다(낱말 대소문자·공백·주석 무시). 괄호는 종류까지 짝이 맞아야 한다 — psql 은 `(`·`)` 만 세어 문장을 나누므로 `(2]` 는 뒤 문장들을 이 문장에 붙인다. 경계 앞의 컬럼·제약 목록 `(…)` 이나 뒤에 붙은 절이 있으면 부모 테이블을 읽지 못한 것(ParseError)이다. td-export 는 경계 뒤에 ` PARTITION BY …`·` SERVER …` 만 내고, 파서는 그 둘을 먼저 떼어 읽는다. 다른 글 칸은 인용하거나(이름·코멘트·enum 라벨) 파서가 꼴을 좁혀(한 이름, 짝 맞는 괄호 안, 정수, 정해진 낱말) 자기 정의 밖을 더하지 못한다. CREATE TABLE 의 제약 항목은 파서가 괄호·대괄호 밖 `,` 에서 나누므로 def 에 다른 항목이 들지 않는다. 정의 전체가 칸인 것(뷰 본문, 루틴·인덱스·타입 def, CHECK·EXCLUDE·FK def, 도메인 제약, 파티션 키)은 TARGET 정의로 그대로 싣는다. 그 뒤에 PG 가 받는 것은 그 객체 자신의 속성(제약 속성, CHECK OPTION, 파티션 키 뒤의 USING·WITH·TABLESPACE 등)뿐이다.
  - `.tdm` 가져오기 대조(§9.1: 저장 모델이 원문을 다시 읽은 모델과 다르면 파일을 거부한다)는 원문은 두고 모델만 꾸민 파일의 경계다. 문장 하나 전체가 실리는 칸(타입·인덱스·루틴 def, 루틴 이름, 뷰 본문)을 바꾼 모델은 이 검사로 잡지 못하고 대조가 거부한다.
- 끼운 절(R1–R5). 생성기는 ALTER 문장마다 동작 하나를 내고(identity `SET …` 절과 시퀀스 옵션은 쉼표 없이 잇는다) USING 을 내지 않는다.
  - R1: `ALTER` 로 시작하는 문장(TABLE·SEQUENCE·DOMAIN·INDEX·TYPE·VIEW 등)에 따옴표·달러 인용·인용 식별자·주석·괄호·대괄호 밖 `,` 가 있으면 수동이다. CHECK·FK def 와 기본값 글에 이은 `, DROP COLUMN …` 을 막는다. 괄호·대괄호 안의 `,`(`numeric(10,2)`, `ARRAY[1, 2]`, `EXCLUDE USING gist (a WITH =, b WITH &&)`, `FOR VALUES IN ('a', 'b')`, `WITH (MODULUS 4, REMAINDER 0)`)는 그대로다.
  - R2: `ALTER` 문장에서 괄호·인용 밖 `TYPE` 뒤에 `USING` 이 있으면 수동이다(`ALTER COLUMN … TYPE`·`SET DATA TYPE`). 컬럼 타입 글 `integer using null` 은 컬럼 값을 모두 바꾼다. ADD CONSTRAINT 의 `EXCLUDE USING gist` 는 TYPE 뒤가 아니라 그대로다.
  - R3: 시퀀스·identity 옵션 자리에는 생성기가 내는 꼴만 온다. 낱말은 lexer 토큰이라 빈칸·탭·줄바꿈·주석은 낱말 사이 구분일 뿐이다. 옵션은 `START WITH n`·`INCREMENT BY n`·`MINVALUE n`·`MAXVALUE n`·`CACHE n`·`CYCLE`·`NO CYCLE`·`NO MINVALUE`·`NO MAXVALUE` 이고, n 은 숫자로만 된 숫자 토큰 하나다(앞에 `-` 하나는 된다). `1.5`·`1e3`·`+1` 은 정수가 아니고, `0x10`·`1_000`·`2DROP` 은 숫자 뒤에 낱말이 남는다. 자리는 셋이다.
    - CREATE·ALTER SEQUENCE 문장: 인용한 이름 뒤가 `[AS smallint|integer|bigint] 옵션*` 이다(AS 는 맨 앞에만). ALTER SEQUENCE 는 그 대신 `OWNED BY NONE` 이나 `OWNED BY` 인용 이름 하나만 올 수 있다. 생성기는 OWNED BY 를 옵션에 붙이지 않고 따로 된 문장으로만 낸다.
    - `ALWAYS|DEFAULT AS IDENTITY (…)` 괄호 안(문장 종류와 깊이를 가리지 않는다): `[SEQUENCE NAME 인용 이름] 옵션*` 뒤에 `)` 가 온다.
    - 깊이 0 의 `ALTER COLUMN "c"` 뒤가 identity 동작(뒤에 DEFAULT·NOT 이 오지 않는 `SET`, 또는 `RESTART`)이면 문장 끝까지 `SET GENERATED ALWAYS|BY DEFAULT` 와 `SET 옵션` 만 온다. `SET DEFAULT`·`SET NOT NULL`·`TYPE`·`DROP …`·`ADD GENERATED …` 는 이 자리가 아니다.
    - 그 밖의 낱말(RESTART, 옵션 뒤의 OWNED BY, 제자리 밖 AS, `,` 등)이 있으면 수동이다. 예: identity 옵션 글 `INCREMENT BY 2<TAB>RESTART<TAB>WITH<TAB>1`, 시퀀스 타입 글 `integer CYCLE OWNED BY …`.
  - 생성기도 같은 꼴만 낸다(가드는 겹 방어다). identity 옵션 글은 유니코드 공백 전부(`split_whitespace` — 빈칸·탭·줄바꿈과 VT·FF·CR·NBSP·U+3000 등)로 나눠 td-export 꼴(`START WITH n INCREMENT BY n MINVALUE n MAXVALUE n CACHE n[ CYCLE]`, 값은 정수)일 때만 쓰고, `SET …` 절은 나눈 낱말로 다시 쓴다. 이 꼴이 아니면 그 글을 싣는 문장(옵션 바꾸기, identity 더하기, 컬럼 더하기, 생성 컬럼 재생성, 새 테이블의 CREATE TABLE)이 수동이다(사유 "identity 시퀀스 이름·옵션 글을 읽지 못해 자동으로 만들지 않습니다"). 빈칸·탭·줄바꿈 밖의 공백으로 나뉜 글도 이 꼴로 읽힌다. 그 글을 그대로 싣는 문장(identity 더하기, 컬럼 더하기, 생성 컬럼 재생성, 새 테이블의 CREATE TABLE)은 가드가 수동으로 돌리고(lexer 는 그 공백을 낱말 글자나 제어 문자로 읽는다), 나눈 낱말로 다시 쓴 `SET …` 절만 실행 문장이다. 시퀀스 모델의 타입·숫자 칸이 파서가 읽는 꼴이 아니면 읽지 못한 시퀀스처럼 그 문장이 모두 수동이다.
  - R4: 컬럼 정의 자리는 둘이다. 하나는 깊이 0 의 `ADD COLUMN` 뒤이고, 다른 하나는 `CREATE [FOREIGN] TABLE 이름 (…)` 안에서 인용 이름으로 시작하는 컬럼 항목이다(`CONSTRAINT …` 제약 항목은 아니다). 이 자리의 같은 깊이에 REFERENCES·CHECK·PRIMARY·UNIQUE 가 있으면 수동이다(EXCLUDE 는 컬럼 제약이 아니다). CONSTRAINT 는 `CONSTRAINT "n" NOT NULL` 꼴일 때만 된다. 이 낱말은 모두 PG 예약어라 `.` 뒤·숫자 뒤에서도 센다(`s.check`, `DEFAULT 1_0. references …`). 이름으로 쓴 예약어는 인용되어 온다(`s."check"`). 생성기는 컬럼 줄에 제약을 쓰지 않고, PG18 의 이름 있는 NOT NULL 만 쓴다.
  - R5: `CREATE [FOREIGN] TABLE 이름 PARTITION OF 부모` 문장은 부모 이름(생성기가 인용해 낸 꼴) 바로 뒤가 `FOR VALUES` 나 `DEFAULT` 여야 한다. 아니면 수동이다. 경계 앞에 끼운 목록 `("id" WITH OPTIONS REFERENCES …, CONSTRAINT … CHECK …)` 은 PG 가 그 하위 파티션의 FK·CHECK 로 만든다. 경계 뒤의 글은 파서가 본다.
- 같은 객체에서 나온 문장(새 테이블 블록과 미룬 문장, 새 하위 파티션의 `PARTITION OF`·외부 컬럼 옵션·자체 제약·코멘트와 미룬 제약, 뷰 만들기·인덱스·코멘트·REFRESH, 새 타입 문장)은 한 묶음이다.
- 머리는 가드가 안전 검사 뒤에 붙인다(알려진 머리만 나간다). 바이트 ≥ 0x80 이 든 실행 문장의 첫 줄은 `SET client_encoding = 'UTF8';` 이다 — psql 은 줄마다 세션 인코딩으로 읽고, 서버 인코딩이 될 수 없는 클라이언트 인코딩(UHC·SJIS 등)에서는 UTF-8 글자 뒤 바이트(닫는 `'` 등)를 가려 서버와 다르게 끊는다(`'가' /* '; DROP …; -- */` 의 DROP 이 따로 간다). psql 은 SET 을 보낸 다음 줄부터 UTF8 로 읽으므로 따로 된 줄이고, 파일 머리만으로는 문장 하나만 복사한 글이 남으므로 문장마다 붙인다. 일반 문자열 `'…'` 안에 `\` 가 든 실행 문장에는 `SET standard_conforming_strings = on;` 을 붙인다 — off 세션에서는 `\'` 가 문자열을 닫지 않아 서버·psql 이 문장 경계를 다르게 읽는다(정규식 CHECK 처럼 흔한 글이라 수동으로 돌리지 않는다). 함수·프로시저 문장에는 `SET check_function_bodies = false;` 를 붙인다. 머리 순서는 `client_encoding`, `standard_conforming_strings`, `check_function_bodies` 다.
- 지우고 다시 만드는 묶음(뷰·MV 재생성, 제약·인덱스 교체, 함수 DROP+CREATE, 생성 컬럼 재생성, 타입 변경의 DROP DEFAULT·TYPE·SET DEFAULT)은 한 문장이 수동이면 묶음 전체가 수동이다. 함께 실패하는 문장도 묶는다: 이름이 다른 PK·UNIQUE 로 바꿀 때 옛 키 DROP 과 새 키 ADD(옛 PK 가 남은 채 새 PK 를 더하면 실패한다), 없어진 뷰·MV 의 DROP 과 그 뷰가 읽는 테이블의 컬럼 타입·콜레이션 변경·컬럼 지우기(뷰가 남으면 PG 가 거부한다). 한 문장이 여러 묶음에 들면 묶음끼리 이어진다.
- 파싱하지 못한 객체(`parseError`)의 문장은 모두 수동이다.

### 8.4 수동 확인으로 남기는 것

- enum 값을 지우거나 순서를 바꾸기(타입을 다시 만들어야 한다).
- 도메인 기반 타입, composite 속성, range 정의 변경.
- serial ↔ identity 전환, 파티션 키 변경, 일반 테이블 ↔ 파티션 테이블 ↔ 외부 테이블 전환, 외부 테이블 서버·옵션 변경. 파티션 키·relkind·서버·옵션 변경이 있으면 그 테이블의 문장 전체(이름 바꾸기, 새 하위 파티션, DETACH/ATTACH, 컬럼·제약·인덱스, FK)가 수동이다(일반 테이블에 `PARTITION OF` 를 하면 실패한다).
- 생성 컬럼이 쓰는 컬럼의 타입·콜레이션 변경(PG 13–18 이 `cannot alter type of a column used by a generated column` 으로 거부한다 — 생성 컬럼을 지우고 다시 만들어야 한다).
- identity 시퀀스 이름이 BASE 와 다를 때(이름·종류·옵션을 직접 맞춘다).
- 확장의 스키마 변경, 확장 지우기(확장은 database 전체에 걸치고 다른 스키마의 객체가 쓸 수 있다).
- PG18 `NOT NULL … NO INHERIT` 의 변경.
- 일반 컬럼을 생성 컬럼으로 바꾸기(컬럼을 지우고 다시 만들어야 해 지금 값이 사라진다).
- 없어진 객체의 DROP 인데 TARGET 이 `complete` 가 아닐 때(§5).
- 이름 바꾸기 매핑이 충돌하거나 무시될 때(MySQL 과 같은 규칙·사유 글): 이름 충돌·매핑 충돌로 무시한 table 매핑은 from·to 두 테이블, column 매핑은 그 테이블의 문장 모두.

## 9. API 와 화면

### 9.1 서버

- 응답의 `dialect` 키는 PG 일 때만 싣는다(`"postgresql"`). MySQL 응답은 지금과 같다. 대상: `/api/tree` 의 Database, `VersionMeta`, `/api/diff` 의 `diff`·`baseModel`·`targetModel`.
- `GET /api/diff`: 두 버전의 dialect 가 다르면 400 이다. 둘 다 PG 인데 스키마 이름이 다르면 400 이다(§4.2 와 같은 까닭, `tenant_a` 와 `tenant_template` 비교 같은 경우는 이번 범위 밖). 둘 다 PG 면 `pg::diff_schemas` → `pg::generate_ddl` → 공용 `hold_all_statements`·`render_ddl` 로 계산한다. 응답 키는 같다.
- 이름 바꾸기 목적지 충돌 검사(`PUT /api/diff/renames`)는 PG 에서 대소문자를 구분한다.
- PG 에서 400 으로 막는 것: ALTER 적용(`check_base`, `alter-defaults`), DMS 매핑 업로드, 전환 흐름.
- `.tdm`: 내보내기는 `dialect` 열을 그대로 싣는다. 가져오기의 `plan_all`·`create_copy` 가 dialect 를 옮긴다. 이어 붙이기·덮어쓰기 대상과 dialect 가 다르면 그 Database 를 거부한다. 객체 모델 검증은 dialect 에 맞는 타입으로 푼다. PG 버전은 업로드와 같은 신뢰로 받는다: `open_bundle` 의 검증(미리보기·적용, 만들기·이어 붙이기·덮어쓰기 모두 지난다)이 버전마다 원문(`schema_version_sources`)을 지금 PG 파서로 다시 읽어, 스키마 이름과 객체마다 (kind, name)·canonical 모델 JSON 이 저장된 것과 같은지 본다(객체 순서·증거는 보지 않는다). 하나라도 다르면 파일 전체를 400 "가져온 파일의 PostgreSQL 모델이 원문과 다릅니다 — 내보낸 그대로의 .tdm 을 쓰세요" 로 거부하고, 다른 버전·객체는 서버 로그에만 남긴다. MySQL 버전은 보지 않는다. PG 파서가 바뀌어 `PG_JUDGE_REV` 를 올릴 때 이 규칙을 다시 정한다(옛 파일의 PG 버전이 지금 파서 모델과 달라진다).

### 9.2 core·WASM

- `crates/tdm-core/src/pg/` 아래에 lexer, model, parse, print, diff, ddl, evidence 를 둔다. MySQL 모듈은 건드리지 않는다.
- WASM 이름은 `pg` 접두어로 더한다: `pgParseDump`, `pgPrintModel`(모델의 객체마다 객체 키 → 출력 글), `pgObjectKey`, `pgDiffSchemas`(시험용), `pgGenerateDdl`(시험용). `suggestTarget` 은 PG 파일에 `dialect: "postgresql"` 을 더해 돌려준다(MySQL 결과는 그대로).
- `packages/core` 에 같은 이름의 TS 래퍼와 타입(`PgSchemaModel` 등)을 더한다.

### 9.3 웹

- 업로드: PG 파일이면 미리보기를 `pgParseDump` 로 하고 Database 이름을 §4.2 로 제안한다.
- Home·트리: PG Database 에 `PostgreSQL` 표시를 붙인다. 트리 그룹은 테이블·뷰·MV·함수·프로시저·시퀀스·타입·확장이다.
- 비교 대상 고르기: 같은 dialect 의 Schema 만 보여 준다.
- 비교: 요약에 PG 종류별 수를 보인다. 객체 카드의 SQL 보기는 `pgPrintModel`, 표 보기는 PG 열(이름·타입·NOT NULL·기본값·identity·생성식·collation·코멘트, 제약, 인덱스)을 쓴다. DDL 탭은 그대로 쓴다.
- PG 스키마에서는 ALTER 적용 버튼과 전환 탭을 숨긴다.
- 제품 표기 `MySQL ver.` 를 `MySQL · PostgreSQL` 로 바꾼다.

## 10. 검증

- core 단위 시험
  - lexer: 달러 인용, `''`·`""`, 중첩 주석, `E''` 를 다룬다.
  - parser: `testdata/pg` 의 13·17·18 v1·v2 를 경고 없이 읽고, 객체마다 출력(`print`)이 원문과 같다(왕복).
  - diff·DDL: 시나리오 폴더(`base.sql`, `target.sql`, `renames.json`, `expected.sql`)를 바이트 단위로 비교한다(MySQL `ddl/tests.rs` 방식).
- 실제 PostgreSQL 시험 (`packages/core/test/pg.int.test.ts`, `PG_IT=1`)
  - 13·17·18 각각에서: v1 을 만든 DB 와 v1+마이그레이션 DB 를 td-export 로 내보낸다 → 정방향 DDL 을 v1 DB 에 실행 → 다시 내보내 파싱 → TARGET 과의 diff 가 비어야 한다.
  - 역방향도 같은 방식으로 확인한다. 자동으로 못 만드는 변경(§8.3)은 시나리오마다 남을 차이로 적어 두고 그것만 남는지 본다.
  - 완전성은 시험에서 TARGET 모델의 evidence 를 `complete` 로 두고 DROP 까지 확인한다.
- 서버 시험: dialect 왕복, PG 업로드·중복 판정, 판별 거부(§4.1), 이종 diff 거부, PG ALTER·DMS 400, `.tdm` dialect 왕복과 옛 파일 가져오기, 마이그레이션 011.
- 골든 자료: MySQL 응답은 바뀌지 않는다. DB 수준 비교(G1 마이그레이션 없음 전제, G3 행, G4 `.tdm` 스키마)는 011 을 허용하도록 시험 쪽에서 정규화한다.
- CI: `docker.yml` 에 `test-postgres` 잡을 더한다(서비스 postgres:13, 17, 18, `psql` 필수, td-export 0.1.59 리눅스 바이너리를 sha256 고정으로 받는다). `version` 잡의 `needs` 에 더한다.

## 11. 작업 나누기 (계획에서 자세히)

| # | 내용 | 의존 |
|---|---|---|
| T1 | 픽스처 정리(경로 일반화)와 형식 명세 커밋 | — |
| T2 | PG lexer·문장 나누기 | T1 |
| T3 | PG 모델·출력기(print) | T2 |
| T4 | PG 파서·완전성 판정·경고 | T3 |
| T5 | PG diff | T4 |
| T6 | PG DDL | T5 |
| T7 | WASM 이름·TS 래퍼·`suggestTarget` | T4(T6 의 이름은 나중에) |
| T8 | 서버: 011, dialect, ingest·판별, 버전 읽기, diff 분기, 막기, `.tdm`, 골든 정규화 | T4·T6 |
| T9 | 웹: dialect 화면 | T7·T8 |
| T10 | 실제 PG 시험·CI 잡 | T6·T7 |
| T11 | README·서버 README | T8·T9 |
| T12 | td-export PG 끝 표시 (별도 저장소 PR) | — |

## 12. 설계자 결정 (사용자 확인 없이 정한 것)

| 결정 | 이유 | 틀렸을 때 비용 |
|---|---|---|
| 이름 `dialect`, 값 `mysql`·`postgresql` | `engine` 은 MySQL 표 옵션과 겹친다 | 이름만 바꾸면 된다 |
| Database = PG database, 제안 이름 `host[:port]/db` | td-export 단위와 같고 `public` 이 database 마다 있다 | 인스턴스 단위를 원하면 제안 규칙과 Schema 이름 규칙을 바꾼다 |
| PG `.md` 거부 | identity·CHECK·타입·함수·파티션이 빠져 DDL 이 틀린다 | 나중에 "비교만" 모드로 받을 수 있다 |
| cross-schema FK 비교 안 함 | 업로드 단위가 파일 하나라 짝을 맞춰야 한다 | 다른 스키마 FK 변경이 diff 에 안 보인다 |
| 끝 표시 없는 PG SQL 은 `unknown` | MySQL 0.1.15 와 같은 원칙(확인 못 하는 덤프에서 DROP 을 SQL 로 내지 않는다) | td-export 끝 표시가 나오기 전까지 PG DROP 은 주석이다 |
| ALTER 적용·DMS 는 MySQL 만 | 범위가 별도 프로젝트 크기다 | PG 사용자는 다시 내보내야 한다 |
| MySQL 응답에 `dialect` 를 싣지 않는다 | 골든·기존 클라이언트를 그대로 둔다 | 웹이 "없으면 mysql" 로 읽어야 한다 |
| 같은 정의의 인덱스·제약은 자동으로 이름 바꾸기 | 결과가 같고 더 싸다 | 없음 |
| Database 이름에 `/` 를 쓴다 | `name_schema` 는 1–128자 말고 제한이 없다. `.tdm` 내려받기 이름의 `/` 는 브라우저·WebKit 이 바꾼다(MySQL 이름의 `:` 와 같다) | 제안 규칙 한 줄만 바꾸면 된다 |
| PG 끝 표시 문구 `/* PostgreSQL database dump complete */` | td-export 가 pg_dump 관례를 따르고, 주석이라 실행에 영향이 없다 | td-export·이 도구의 판별 문자열을 함께 바꾼다 |
| PG Schema 이름 = 헤더 스키마 이름, 다른 이름끼리 비교는 400 | 정의 글의 한정자를 다시 쓰지 않아도 된다(plpgsql 본문은 안전하게 바꿀 수 없다) | 다른 이름 비교가 필요하면 한정자 정규화를 더한다 |
| 타입 변경에 USING 을 붙이지 않는다 | 좁히는 변경이 값을 조용히 자르지 않고 오류로 멈춘다 | 자동 형변환이 없는 변경은 사용자가 USING 을 붙여야 한다 |
| MV 를 만든 뒤 REFRESH 문장을 낸다 | `WITH NO DATA` 그대로면 조회가 실패한다 | 큰 MV 는 오래 걸린다 — 따로 된 문장이라 빼고 돌릴 수 있다 |
| PG 안전 검사(한 문장, 따옴표 밖 `\` 금지, 끼운 절 R1–R5 — ALTER 쉼표·USING·시퀀스·identity 옵션 꼴·컬럼 정의의 제약·PARTITION OF 의 목록, 묶음 수동) | MySQL guard 와 같은 목적(조작한 덤프의 명령 끼워 넣기 차단) | 정상 글이 걸리면 그 문장만 수동이 된다 |
| 다른 스키마 의존은 알리지 않는다 | 스키마 하나만 비교한다. PG 가 오류로 멈춘다 | 사용자가 스키마 순서를 정해야 한다 |
| 뷰는 바꿀 때 지우고 다시 만든다 | `CREATE OR REPLACE VIEW` 는 열을 줄이거나 바꿀 수 없다 | 권한(GRANT)이 사라진다 — td-export 가 권한을 내지 않으므로 알림만 한다 |
