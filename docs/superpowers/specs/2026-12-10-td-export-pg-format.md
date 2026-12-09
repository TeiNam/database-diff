# td-export PostgreSQL 출력 형식 명세 (파서 작성용)

- 대상: `td-export` **0.1.54 ~ 0.1.59**. 0.1.54 이후 `src/` 변경이 없어 출력 생성기가 같다 (`git diff v0.1.54 v0.1.59 -- src` 결과가 비어 있음). 이전 버전과의 차이는 7절에 있다.
- 근거: td-export(`TeiNam/rdbms-table-definer`, 0.1.59 `ebf9ce2`) 의 `파일:줄`. 실제 서버에서 뽑은 샘플은 `testdata/pg/` 에 있다.
- 표기: `{x}` 는 자리표시자, `[..]` 는 생략 가능, `A|B` 는 택일. 줄 끝은 LF(`\n`), 인코딩은 UTF-8, BOM 은 없다. **PG:** 는 PostgreSQL 함수가 만든 텍스트, **TD:** 는 td-export 가 조립한 텍스트다.
- 실행 한 번에 포맷 하나만 나온다. 같은 스키마의 `.sql` 과 `.md` 는 서로 다른 실행(다른 시점)의 결과다.

## 1. 파일 이름과 범위

- 파일 하나는 데이터베이스 하나(`--database`, PG 필수 `src/config.rs:219-235`) 안의 **스키마 하나**를 담는다. `.sql` 과 `.md` 모두 `{schema}({source}).{ext}` 형식이다 (`src/export/mod.rs:27-34`).
- `{source}`: `--source-label` 값이 있으면 그 값(trim 후 비어 있지 않을 때, 0.1.54+). 없으면 `{endpoint}[_{port}]@{database}`. `_port` 는 5432 가 아닐 때만 붙고, `@database` 는 PG 에서 항상 붙는다 (`export/mod.rs:121-138`). 예: `public(db.local@app).sql`, `public(db.local_55432@app).md` (`tests/export_test.rs:158-165`).
- 이름 정리 (`export/mod.rs:41-113, 197-205`):
  - 스키마와 source 각각에서 `/ \ : * ? " < > |` 와 제어 문자를 `_` 로 바꾼다.
  - 첫 `.` 앞이 Windows 장치 이름(CON·PRN·AUX·NUL·COM1-9·LPT1-9)이면 앞에 `_` 를 붙인다.
  - 이름이 255바이트를 넘으면 stem 을 자르고 `~{hex16}.{ext}` 를 붙인다.
  - 대소문자를 무시하면 같아지는 이름이나 같은 inode 이면 정렬 순서상 뒤의 것에 `{schema}~2`, `~3` … 을 붙인다 (`export/mod.rs:145-176`).
  - 그래서 **파일 이름으로 스키마 이름을 복원하면 안 된다.** 스키마 이름은 SQL 의 `CREATE SCHEMA IF NOT EXISTS "{schema}";` 이나 MD 첫 줄에서 읽는다.
- 다른 스키마를 참조하는 문장은 `{schema}({source}).cross-schema-fk.sql` 에 따로 쓴다. 메인 파일 이름에서 `.sql` 을 떼고 `.cross-schema-fk.sql` 을 붙이며, 255바이트 규칙도 다시 적용한다 (`export/mod.rs:74-77`). 그런 문장이 없으면 이전 실행이 남긴 파일을 지운다 (`src/export/sql.rs:131-139`). `*.sql` 을 열거할 때 이 파일은 따로 다룬다.
- DB 이름은 파일 내용에 없다. SQL 첫 줄 `/* Database : … */` 에 들어가는 값은 **스키마 이름**이다.
- 한 파일에 다른 스키마 객체가 들어갈 수 있다: 다른 스키마에 있는 하위 파티션, 확장용 `CREATE SCHEMA`/`CREATE EXTENSION`, 다른 스키마 serial 시퀀스의 `OWNED BY`.

## 2. SQL 파일 문법 (출력 순서)

### 2.1 헤더 — TD (`sql.rs:307-328`)
```
/* Database : {schema_c} */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "{schema}";
                                           ← 빈 줄
```
`{schema_c}` 는 `/*`→`/ *`, `*/`→`* /`, CR·LF→공백으로 바꾼 값이다 (`sql.rs:289-293`). 스키마 이름이 위험 식별자(4절)이면 `CREATE SCHEMA` 줄 없이 빈 줄만 남는다.

### 2.2 본문 구조 (`sql.rs:341-372, 376-385`)
섹션은 문장이 하나 이상일 때만 나온다. 형식은 `{label}` 줄, 문장마다 `{statement}\n`(문장 자체가 여러 줄일 수 있음), 빈 줄 1개다. 순서는 다음과 같다.

1. `/* Extensions, Types, Sequences & Functions */`
2. 테이블 블록(뷰·MV 를 뺀 모든 릴레이션)
3. `/* Functions using table row types */`
4. 뷰·MV 블록
5. `/* Foreign Keys */`

**파일 끝에 트레일러는 없다.**

### 2.3 `/* Extensions, Types, Sequences & Functions */`
출력 순서: 확장 → 시퀀스 → 타입과 함수(의존 순서). 근거는 `src/db/postgres/schema_ddl.rs:257-266`.
```
[CREATE SCHEMA IF NOT EXISTS "{xs}";]          ← xs 가 파일 스키마·public·pg_* 가 아닐 때
CREATE EXTENSION IF NOT EXISTS "{ext}" WITH SCHEMA "{xs}" CASCADE;
CREATE SEQUENCE "{s}"."{q}" AS {type} START WITH {n} INCREMENT BY {n} MINVALUE {n} MAXVALUE {n} CACHE {n}[ CYCLE];
CREATE TYPE "{s}"."{t}" AS ENUM ('{label}'[, ...]);               ← 라벨이 없으면 ENUM ()
CREATE DOMAIN "{s}"."{d}" AS {base}[ COLLATE {cs}.{c}][ DEFAULT {expr}][ NOT NULL| CONSTRAINT "{nn}" NOT NULL][ CONSTRAINT "{ck}" {checkdef}]...;
[ALTER DOMAIN "{s}"."{d}" ADD CONSTRAINT "{ck}" {checkdef} NOT VALID;]   ← 같은 문장 문자열의 다음 줄
CREATE TYPE "{s}"."{t}" AS ("{attr}" {type}[ COLLATE {cs}.{c}][, ...]);
CREATE TYPE "{s}"."{r}" AS RANGE (SUBTYPE = {type}[, COLLATION = {cs}.{c}][, MULTIRANGE_TYPE_NAME = "{ms}"."{m}"]);
{pg_get_functiondef};
```
근거: `functions.rs:160-175`, `schema_ddl.rs:571-583, 465-472, 487-526, 555-569, 530-553`, `functions.rs:29-31`.

- 확장: plpgsql 은 뺀다. 스키마에 설치된 확장과, 스키마 객체(릴레이션·타입·함수·제약·기본값·뷰)가 쓰는 확장을 이름 순으로 낸다. VERSION 은 쓰지 않는다 (`functions.rs:95-156`).
- 시퀀스: identity 내부 시퀀스(deptype `i`)와 확장 소속 시퀀스는 뺀다. `setval` 은 없고 `START WITH` 에는 seqstart 를 쓴다 (`schema_ddl.rs:218-255`).
- 도메인:
  - `{base}` 는 PG format_type 이고, `DEFAULT` 는 PG `pg_get_expr(typdefaultbin)` 이다.
  - NOT NULL 이름은 `{domain}_not_null` 이 아닐 때만 쓴다 (PG17+).
  - CHECK 는 conname 순이다. `NOT VALID` 로 끝나는 CHECK 만 ALTER DOMAIN 문장으로 뺀다.
- 함수:
  - 대상은 `prokind IN ('f','p','w')` 이고, 집계 함수와 확장 소속 함수는 뺀다 (`functions.rs:57-62`).
  - 문장은 **PG `pg_get_functiondef` 원문**에서 끝 공백을 지우고 `;` 를 붙인 것이다. 그래서 `…$function$;` 나 `END;`(BEGIN ATOMIC) 로 끝나는 여러 줄 문장이 된다.

예 (`schema_ddl.rs:683-759`):
```
CREATE SEQUENCE "a"."s" AS integer START WITH 1000 INCREMENT BY 10 MINVALUE 1 MAXVALUE 2147483647 CACHE 1 CYCLE;
CREATE DOMAIN "a"."n" AS integer CONSTRAINT "pos" CHECK ((VALUE > 0));
ALTER DOMAIN "a"."n" ADD CONSTRAINT "small" CHECK ((VALUE < 100)) NOT VALID;
CREATE TYPE "a"."price_range" AS RANGE (SUBTYPE = numeric, MULTIRANGE_TYPE_NAME = "a"."price_multirange");
```

### 2.4 릴레이션 블록 (`sql.rs:388-420`)
```
/* Table : {name} */      ← 테이블·뷰·MV·외부 테이블이 모두 같은 라벨. name 은 인용 없는 원래 이름
{문장 1..n}               ← 마지막 문장은 ';' 로 끝난다 (Terminator, sql.rs:40-51)
                          ← 빈 줄
                          ← 빈 줄
```
DDL 을 조회하지 못하면 문장 자리에 `/* DDL 조회 실패 — 실행 로그의 경고를 확인하세요 */` 한 줄이 들어간다 (`sql.rs:413-416`).

**일반 테이블** (`src/db/postgres/ddl.rs:60-157, 571-614`):
```
CREATE TABLE "{s}"."{t}" (
    {column}[,
    {column}]...[,
    CONSTRAINT "{con}" {pg_get_constraintdef}]...
);
{pg_get_indexdef};                                              ← 0..n
ALTER SEQUENCE "{qs}"."{q}" OWNED BY "{s}"."{t}"."{col}";       ← serial 시퀀스(deptype a), attnum 순
COMMENT ON TABLE "{s}"."{t}" IS '{text}';
COMMENT ON COLUMN "{s}"."{t}"."{col}" IS '{text}';              ← attnum 순
```
항목은 4칸 들여쓰기하고 `,\n` 로 잇는다. 항목이 없으면 `(\n\n);` 가 된다.

컬럼 줄 (`ddl.rs:83-121`):
```
    "{col}" {type}[ COLLATE {cs}.{c}]{nn}{identity}{tail}
```
- `{type}` — PG `format_type(atttypid, atttypmod)`. 예: `integer`, `character varying(255)`, `timestamp(3) without time zone`, `text[]`, `app.user_status`. serial 컬럼은 `integer … DEFAULT nextval('app.t_id_seq'::regclass)` 로 나온다.
- `COLLATE` — attcollation 이 타입 기본값과 다를 때만 붙는다. `{cs}.{c}` 는 PG `format('%I.%I')` 결과다 (예: `pg_catalog."C"`, `ddl.rs:438-441`).
- `{nn}` — `""`, ` NOT NULL`, ` CONSTRAINT "{name}" NOT NULL` 중 하나이고, 뒤에 ` NO INHERIT` 가 붙을 수 있다 (`ddl.rs:89-98, 161-172`).
  - PG ≤17: `attnotnull` 이면 ` NOT NULL`.
  - PG18: contype `n` 제약을 쓴다. 이름이 `{table}_{col}_not_null` 이면 이름을 생략한다. `NOT VALID` 이면 여기서 빼고 2.6 의 ALTER 로 옮긴다.
- `{identity}` — ` GENERATED ALWAYS|BY DEFAULT AS IDENTITY[ (SEQUENCE NAME "{qs}"."{q}" START WITH {n} INCREMENT BY {n} MINVALUE {n} MAXVALUE {n} CACHE {n}[ CYCLE])]` (`types.rs:68-85`).
- `{tail}` — ` GENERATED ALWAYS AS ({expr}) STORED`, ` GENERATED ALWAYS AS ({expr}) VIRTUAL`(PG18), ` DEFAULT {expr}` 중 하나이거나 없다.
  - `{expr}` 는 information_schema 의 generation_expression·column_default, 즉 PG `pg_get_expr` 결과다.
  - 생성식은 이미 괄호를 포함하므로 `((qty * 2))` 처럼 괄호가 두 겹이 된다.
- **순서는 NOT NULL → identity → DEFAULT/생성식이다** (pg_dump 와 반대).
- 다른 테이블의 identity 시퀀스를 쓰는 DEFAULT 는 CREATE TABLE 에서 빠지고 2.6 의 `SET DEFAULT` 로 간다 (`ddl.rs:444-456, 517-531`).

제약 줄: `    CONSTRAINT "{conname}" {PG pg_get_constraintdef}` (`ddl.rs:125-140, 183-198`).
- 순서는 PK → UNIQUE → CHECK → EXCLUDE 이고, 같은 종류 안에서는 conname 순이다.
- 이름은 기본 이름이어도 항상 쓴다.
- FK, NOT NULL, `NOT VALID` 로 끝나는 제약은 여기서 빼고 2.6 으로 옮긴다.
- 예: `PRIMARY KEY (id)`, `UNIQUE NULLS NOT DISTINCT (email)`, `CHECK ((age > 0))`, `CHECK ((a > 0)) NO INHERIT`, `CHECK ((a > 0)) NOT ENFORCED`, `EXCLUDE USING gist (during WITH &&)`, `PRIMARY KEY (id, during WITHOUT OVERLAPS)` (`tests/db_test.rs:1159-1208`).

인덱스: PG `pg_get_indexdef` 뒤에 `;` 를 붙인다.
- PK·UNIQUE·EXCLUDE 제약이 만든 인덱스는 뺀다.
- 순서는 `ORDER BY indexrelid` 다 (`ddl.rs:773-807`).
- TABLESPACE 는 출력하지 않는다.
- 예: `CREATE INDEX idx_name ON public.users USING btree (name);`

**파티션 부모** (`ddl.rs:145-149, 599-605`, `partition.rs:32-257`):
```
CREATE TABLE "{s}"."{p}" (
    ...
) PARTITION BY {PG pg_get_partkeydef};
CREATE [FOREIGN ]TABLE "{cs}"."{c}" PARTITION OF "{ps}"."{pp}" {PG pg_get_expr(relpartbound)}[ PARTITION BY {key}][ SERVER "{srv}"[ OPTIONS (..)]];
[ALTER FOREIGN TABLE "{cs}"."{c}" ALTER COLUMN "{col}" OPTIONS (..);]
[ALTER TABLE "{cs}"."{c}" ADD CONSTRAINT "{n}" {condef};]        ← 하위 파티션 자체 제약(FK 제외), contype·conname 순
[COMMENT ON TABLE "{cs}"."{c}" IS '..';]
   … 하위 파티션마다 반복 (트리 단계 → relname 순)
{pg_get_indexdef 에서 " ON ONLY " → " ON "};                     ← 부모 포함 트리 전체 인덱스
[ALTER SEQUENCE … OWNED BY …;]                                  ← 일반 테이블과 같음
[COMMENT ON TABLE "{s}"."{p}" …;] [COMMENT ON COLUMN …;]        ← 각각 한 줄
```
- 하위 파티션은 자기 블록과 `/* Table */` 줄이 없다 (목록에서 빠짐, `postgres/mod.rs:190`).
- 경계 예: `FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')`, `FOR VALUES IN ('us')`, `DEFAULT` (`partition.rs:295-331`).
- 트리 인덱스는 깊은 단계부터 원래 이름으로 만든다. 그래야 부모 인덱스가 같은 정의의 하위 인덱스를 attach 하고 이름이 유지된다 (`partition.rs:149-171`).

**외부 테이블** (`ddl.rs:146`, `foreign.rs:14-78`):
- 생성문: `CREATE FOREIGN TABLE "{s}"."{t}" (\n…\n) SERVER "{srv}"[ OPTIONS ("{k}" '{v}'[, ..])];`
- 컬럼 옵션은 그 뒤에 attnum 순으로 `ALTER FOREIGN TABLE "{s}"."{t}" ALTER COLUMN "{col}" OPTIONS ("{k}" '{v}');` 로 나온다.

**뷰** (`ddl.rs:305-351`):
```
CREATE VIEW "{s}"."{v}"[ WITH ({k}={v}[, ..])] AS
{PG pg_get_viewdef(oid, true), 끝 공백·';' 제거}[
WITH LOCAL|CASCADED CHECK OPTION];
[COMMENT ON VIEW …;] [COMMENT ON COLUMN …;]
```
- 옵션 값에 영숫자와 `_ . -` 만 있으면 그대로, 아니면 `'..'` 로 감싼다.
- 예 (`tests/db_test.rs:1115-1128`):
  ```
  CREATE VIEW "s2"."chk" WITH (security_barrier=true) AS
   SELECT id FROM s2.base WHERE (n > 0)
  WITH CASCADED CHECK OPTION;
  ```

**MV** (`ddl.rs:207-221, 415-420`):
```
CREATE MATERIALIZED VIEW "{s}"."{m}"[ WITH (..)] AS
{body}
WITH NO DATA;
{pg_get_indexdef};   ← 0..n
COMMENT ON MATERIALIZED VIEW …;
```

### 2.5 `/* Functions using table row types */`
인자나 반환 타입이 릴레이션 행 타입이거나 BEGIN ATOMIC 본문이 릴레이션을 참조하는 함수가 여기에 온다. 그런 함수에 (간접적으로) 의존하는 함수도 포함한다. 형식은 2.3 의 함수와 같다 (`schema_ddl.rs:323-358`).

### 2.6 `/* Foreign Keys */` (`sql.rs:364-366`, `ddl.rs:235-299, 595-603`)
테이블 순서대로, 테이블마다 다음 순서로 나온다.
```
ALTER TABLE "{s}"."{t}" ALTER COLUMN "{col}" SET DEFAULT {expr};     ← 같은 스키마 identity 시퀀스를 쓰는 기본값
ALTER TABLE "{s}"."{t}" ADD CONSTRAINT "{n}" {condef … NOT VALID};    ← NOT VALID CHECK, 그다음 NOT VALID NOT NULL(PG18)
ALTER TABLE "{s}"."{t}" ADD CONSTRAINT "{fk}" {PG pg_get_constraintdef};   ← 같은 스키마 참조 FK, conname 순
ALTER TABLE "{cs}"."{c}" ADD CONSTRAINT "{fk}" {condef};                ← 하위 파티션 자체 FK
```
- 예 (`tests/db_test.rs:1209-1214, 1544-1547`):
  - `ALTER TABLE "v"."ref" ADD CONSTRAINT "fk_ne" FOREIGN KEY (bid) REFERENCES v.base(id) ON DELETE CASCADE NOT ENFORCED;`
  - `ALTER TABLE "s"."t" ADD CONSTRAINT "e_nn" NOT NULL e NOT VALID;`
- PG 가 만드는 FK 텍스트의 순서: `MATCH` → `ON UPDATE` → `ON DELETE` → `[ DEFERRABLE][ INITIALLY DEFERRED][ NOT VALID| NOT ENFORCED]`. 기본값(NO ACTION, MATCH SIMPLE)은 생략된다.

### 2.7 cross-schema 파일 (`sql.rs:150-168`)
```
/* Cross-schema : {schema_c} — 모든 스키마 파일을 실행한 뒤 실행 */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
                                  ← 빈 줄
{statement}\n …                   ← 2.6 과 같은 형식, 끝에 빈 줄 없음
```
담기는 문장은 이 스키마 테이블이 다른 스키마를 참조하는 FK, 그리고 다른 스키마의 identity 시퀀스를 쓰는 DEFAULT 다. 하위 파티션 FK 도 포함한다. 한 스키마의 FK 전체 = 메인 파일의 `/* Foreign Keys */` + 이 파일이다.

### 2.8 텍스트 출처
| PG 함수가 생성 | td-export 가 조립 |
|---|---|
| 컬럼·도메인 기반·시퀀스 AS·range SUBTYPE 타입(`format_type`), COLLATE 이름(`format('%I.%I')`) | 모든 키워드, `"..."` 로 인용한 객체 이름, 숫자 옵션, 줄 배치 |
| DEFAULT·생성식·도메인 DEFAULT(`pg_get_expr`), 파티션 키(`pg_get_partkeydef`)·경계(`pg_get_expr(relpartbound)`) | `/* … */` 주석, SET 줄, 섹션 라벨 |
| 제약 본문(`pg_get_constraintdef`, 2.4·2.6 의 `{condef}`) | `COMMENT ON` 리터럴, enum 라벨, FDW 옵션 (`quote_literal`) |
| `CREATE INDEX …`(`pg_get_indexdef`, 파티션 트리에서는 `ON ONLY`→`ON`) | identity·시퀀스 옵션 (`pg_sequence` 숫자) |
| 뷰·MV 본문(`pg_get_viewdef(oid,true)`), 함수(`pg_get_functiondef`) | `WITH (..)`·CHECK OPTION·`WITH NO DATA` |

추출 세션은 `search_path=''` 로 접속한다 (`src/db/postgres/mod.rs:90-97`). 그래서 PG 텍스트 안의 이름은 pg_catalog 를 빼고 모두 스키마로 한정된다 (`app.users`, `public.citext`).

### 2.9 조립 예 — `app(db.local@shop).sql` (PG16+ 형태)
```
/* Database : app */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "app";

/* Extensions, Types, Sequences & Functions */
CREATE EXTENSION IF NOT EXISTS "citext" WITH SCHEMA "public" CASCADE;
CREATE SEQUENCE "app"."orders_id_seq" AS integer START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;
CREATE TYPE "app"."user_status" AS ENUM ('active', 'blocked');
CREATE OR REPLACE FUNCTION app.add(a integer, b integer)
 RETURNS integer
 LANGUAGE sql
 IMMUTABLE
AS $function$ SELECT a + b $function$;

/* Table : orders */
CREATE TABLE "app"."orders" (
    "id" integer NOT NULL DEFAULT nextval('app.orders_id_seq'::regclass),
    "user_id" bigint NOT NULL,
    "qty" integer NOT NULL,
    "qty2" integer GENERATED ALWAYS AS ((qty * 2)) STORED,
    "note" text COLLATE pg_catalog."C",
    CONSTRAINT "orders_pkey" PRIMARY KEY (id),
    CONSTRAINT "orders_qty_check" CHECK ((qty > 0))
);
CREATE INDEX orders_user_id_idx ON app.orders USING btree (user_id) WHERE (note IS NOT NULL);
ALTER SEQUENCE "app"."orders_id_seq" OWNED BY "app"."orders"."id";
COMMENT ON TABLE "app"."orders" IS '주문';


/* Table : users */
CREATE TABLE "app"."users" (
    "id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME "app"."users_id_seq" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1),
    "email" public.citext NOT NULL,
    "status" app.user_status NOT NULL DEFAULT 'active'::app.user_status,
    CONSTRAINT "users_pkey" PRIMARY KEY (id),
    CONSTRAINT "users_email_key" UNIQUE (email)
);
COMMENT ON COLUMN "app"."users"."email" IS 'it''s unique';


/* Table : active_users */
CREATE VIEW "app"."active_users" AS
 SELECT id,
    email
   FROM app.users
  WHERE status = 'active'::app.user_status;


/* Foreign Keys */
ALTER TABLE "app"."orders" ADD CONSTRAINT "orders_user_id_fkey" FOREIGN KEY (user_id) REFERENCES app.users(id) ON DELETE CASCADE;

```

## 3. 순서와 결정성

| 대상 | 순서 | 근거 |
|---|---|---|
| 릴레이션 (SQL 테이블 블록, MD 전체) | `ORDER BY table_name` — `name` 에서 온 text 라 collation "C"(바이트 순, 대문자가 먼저) | `postgres/mod.rs:180-209` |
| SQL 뷰·MV | 모든 테이블 뒤. 이름 순에서 출발해 의존 순으로 정렬한다. 의존은 정의 텍스트에서 `schema.view` 를 찾는 휴리스틱이고, 문자열 리터럴은 제외하며, 순환이면 남은 뷰를 이름 순으로 낸다 | `sql.rs:188-285` |
| 컬럼 | ordinal_position | `ddl.rs:487` |
| 인라인 제약 | PK→UNIQUE→CHECK→EXCLUDE, 각각 conname | `ddl.rs:125-140, 675-684` |
| 인덱스 (테이블·MV) | **indexrelid(OID = 생성 순)** | `ddl.rs:790` |
| 하위 파티션 / 자체 제약 | 트리 단계·relname / contype·conname | `partition.rs:51, 190` |
| 파티션 트리 인덱스 | (뿌리 단계, 뿌리 OID, 깊은 단계 먼저, OID) | `partition.rs:163-166` |
| COMMENT·OWNED BY·FDW 컬럼 옵션 | 테이블 코멘트 다음 attnum | `comment.rs:32`, `schema_ddl.rs:420`, `foreign.rs:51` |
| 확장 / 시퀀스 | 이름 | `functions.rs:135`, `schema_ddl.rs:233` |
| 타입·함수 | pg_depend 위상 정렬. 만들 수 있는 것 중 (타입<함수, **OID**) 가 가장 작은 것부터 | `schema_ddl.rs:277-396` |
| enum 라벨 / 복합 속성 / 도메인 CHECK | enumsortorder / attnum / conname | `schema_ddl.rs:57, 137, 86-91` |
| Foreign Keys | 테이블 순 → (SET DEFAULT, NOT VALID CHECK, NOT VALID NOT NULL, FK conname, 하위 파티션 FK) | `ddl.rs:595-603` |
| MD 인덱스 / MD FK | indexname / conname | `postgres/mod.rs:431`, `ddl.rs:684` |

- 같은 DB 상태와 같은 서버 메이저 버전이면 바이트 단위로 같은 출력이 나온다. 병렬 수집 `buffered(4)` 는 순서를 보존하고 (`src/run.rs:19-24`), 시각·버전 같은 가변 텍스트는 없다.
- 논리적으로 같은 스키마라도 DB 가 다르면 **OID 에 의존하는 순서**가 다를 수 있다: 인덱스, 같은 단계의 타입·함수, 파티션 트리 인덱스, 오버로드 함수. 비교는 위치가 아니라 키(이름·시그니처)로 해야 한다.

## 4. 인용·이스케이프

- **TD 식별자:** 항상 `"…"` 로 감싸고 내부 `"` 는 `""` 로 바꾼다. 대소문자 변환은 없다 (`src/identifier.rs:29-38`). 적용 대상: CREATE/ALTER/COMMENT/PARTITION OF 의 대상 이름, 컬럼, `CONSTRAINT` 이름, `SEQUENCE NAME`, 확장과 그 스키마, `SERVER`, FDW 옵션 키, `OWNED BY`.
- **PG 텍스트:** `quote_identifier` 규칙을 따른다. 소문자·숫자·`_` 로만 된 비예약어는 인용하지 않는다. 그래서 한 문장 안에 두 방식이 섞인다: `CONSTRAINT "users_pkey" PRIMARY KEY (id)`, `REFERENCES app.users(id)`. 정규화할 때 두 방식 모두 unquote 한다.
- **인용 없는 원문:** `/* Table : {name} */`(위험 이름은 여기까지 오지 않으므로 `*/` 가 없다)와 `/* Database : */`·`/* Cross-schema : */` 의 `{schema_c}` 가 있다. 정확한 이름은 뒤따르는 `CREATE …` 의 한정 이름에서 읽는다.
- **TD 문자열 리터럴** (`quote_literal`, `schema_ddl.rs:453-455`): `'…'` 로 감싸고 `'` 는 `''` 로 바꾼다. 백슬래시는 그대로이고(헤더가 standard_conforming_strings=on 을 설정) E'' 형식은 쓰지 않는다. **개행·CR 은 그대로 들어가므로 리터럴이 여러 줄에 걸칠 수 있다.** 대상: COMMENT ON, enum 라벨, FDW 옵션 값, 안전하지 않은 뷰 옵션 값.
- **DEFAULT·CHECK·뷰 안의 리터럴:** PG 가 만든 원문(`'it''s'::text`)이다. 추출 세션의 standard_conforming_strings 가 off 인 서버라면 백슬래시가 두 겹으로 나온다.
- **파서 요건:** PG 렉서가 필요하다. 다룰 것은 `$tag$` 달러 인용, `''`, `""`, 중첩 `/* */`(함수 본문)다. 함수 본문이나 코멘트 리터럴 안에 `/* Table : x */` 나 `;` 가 있을 수 있으므로, 섹션·블록 라벨은 리터럴 밖의 최상위 주석일 때만 인정한다.
- **위험 식별자:** `;`, `/*`, `*/`, LF, CR, NUL 이 들어간 이름이다 (`identifier.rs:54-64`). 위치별 처리:
  - 테이블·뷰 이름: 그 릴레이션 전체(블록, FK 문장)를 **아무 표시 없이** 뺀다. 로그 경고만 남는다 (`sql.rs:397-405`).
  - 컬럼·제약·시퀀스 이름처럼 TD 가 인용하는 이름: 테이블 블록이 실패 표시로 바뀐다.
  - 타입·시퀀스·함수·확장 이름: 그 객체만 뺀다 (`schema_ddl.rs:44-52`, `functions.rs:82-88`).
  - 스키마 이름: CREATE SCHEMA 를 빼고 모든 블록이 실패 표시가 된다.
  - MD 는 이 검사를 하지 않는다.

## 5. Markdown 문법 (`src/export/markdown.rs:60-193`)
```
{schema}␠
=============                                   ← '=' 13개
                                                ← 빈 줄
## Table List
- [{name} ({comment_e})](#{lower(name)})        ← 첫 항목
␠- [{name} ({comment_e})](#{lower(name)})       ← 둘째부터는 앞에 공백 1칸
␠                                               ← 공백 1칸만 있는 줄 (테이블 0개면 빈 줄)
```
각 릴레이션은 TOC 와 같은 순서로 나온다. 순서는 이름 순이고 **뷰와 테이블이 섞인다.**

테이블(`BASE TABLE`(파티션 부모 포함), `FOREIGN`):
```
## {lower(name)}
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|{BASE TABLE|FOREIGN}|||{pg_database.datcollate}|{comment_e}|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|{col}|{type}|{YES|NO}|{default}||{collation}|{key}|{extra}|{comment}|   ← ordinal 순

[**Index**
- [{kind}]{index}({cols})[ INCLUDE ({inc})][ WHERE {pred}]
]                                               ← 블록이 있으면 끝에 빈 줄 1
[**Constraint**
- {fk} FOREIGN KEY ({cols}) Reference {ref} ON DELETE {act} ON UPDATE {act}
]
␠
```
뷰·MV:
````
## {lower(name)}
**Information**
|Table type|Charset|Collate|
|---|---|---|
|{VIEW|MATERIALIZED VIEW}|||

**View Create SQL**

```sql
{PG pg_get_viewdef(oid,true) 원문 — 앞 공백과 끝 ';' 포함, 이스케이프 없음}
```
␠
````
- 펜스 길이는 백틱 max(3, 본문의 최장 백틱 연속+1)개다 (`markdown.rs:234-252`).
- 뷰 조회에 실패하면 정보 행이 `|VIEW||  |` 가 되고 코드 블록이 없다.
- 셀 값 (`postgres/mod.rs:259-471`):
  - Type: format_type 이다. COLLATE 는 붙지 않는다.
  - Nullable: information_schema 값이라 도메인 NOT NULL 도 `NO` 로 나온다.
  - Default: column_default 원문이다. 기본값이 없을 때 Nullable 이 YES 이고 생성 컬럼이 아니면 `NULL`, 그 밖(NOT NULL·생성 컬럼·identity)은 빈칸이다 (`src/model.rs:318-325`).
  - Charset: 항상 빈칸.
  - Collation: information_schema.collation_name — `pg_catalog.default` 가 아닌 collation 의 이름만 나오고 스키마는 붙지 않는다 (예: `C`. `name` 타입 컬럼도 `C`).
  - Key: PK 컬럼은 모두 `PRI` 다. 그 밖의 인덱스(부분 인덱스 포함)는 첫 키 컬럼에만 표시하는데, 단일 컬럼 UNIQUE 이면 `UNI`, 아니면 `MUL` 이다. 겹치면 PRI>UNI>MUL 이고 INCLUDE 컬럼은 제외한다 (`postgres/mod.rs:341-364`).
  - Extra: `auto_increment`(identity, 또는 기본값에 `nextval(` 포함), `STORED GENERATED {expr}`, `VIRTUAL GENERATED {expr}` 중 하나다 (`types.rs:161-187`).
- 인덱스 목록 (`postgres/mod.rs:415-471`, `src/db/postgres/parse.rs:40-72`):
  - PK 인덱스는 빠지고, UNIQUE·EXCLUDE 제약 인덱스는 들어간다. indexname 순이다.
  - `{kind}` 는 `Exclude` / `Unique` / `Hash` / `GIN` / `GiST` / `BRIN` / `SP-GiST` / `Normal` 중 하나다 (`model.rs:354-367`).
  - `{cols}` 는 정의의 첫 괄호 블록에서 `ASC` 만 뺀 것이다. DESC·NULLS·opclass·COLLATE·식은 남는다. EXCLUDE 는 제약 정의를 쓰므로 `during WITH &&` 처럼 나온다.
  - `{pred}` 는 `WHERE` 뒤 원문이다 (보통 `(…)` 로 감싸짐).
- Constraint 블록에는 **FK 만** 나온다. `{ref}` 는 `tbl.col` 또는 `tbl(c1, c2)` 이고, 다른 스키마면 앞에 `{schema}.` 가 붙는다 (`model.rs:382-397`). `{act}` 는 RESTRICT, CASCADE, SET NULL, SET DEFAULT, NO ACTION 중 하나다.
- 이스케이프 `cell()` (`markdown.rs:201-226`):
  - 규칙: `\`, `|`, `` ` ``, `*`, `<` 앞에 `\` 를 붙이고, `]` 바로 뒤의 `(` 는 `\(` 로 바꾸며, CRLF·LF·CR 은 `<br>` 로 바꾼다.
  - 역변환: `\X`→`X`, 백슬래시가 앞에 없는 `<br>`→개행. 원래 개행이 CR 이었는지 CRLF 였는지는 복원할 수 없다.
  - 적용 대상: TOC 코멘트, 표 셀, 인덱스(이름·컬럼·INCLUDE·WHERE), FK(이름·컬럼·ref).
  - **적용하지 않는 곳:** `## ` 제목과 TOC 의 이름·앵커(원문, 앵커는 소문자), 뷰 SQL.
- 파싱 주의:
  - `## ` 제목은 소문자라 `Users` 와 `users` 가 같은 제목이 된다. 섹션은 TOC 와 **위치로** 대응시킨다.
  - 코드 블록 안의 `## ` 는 무시한다.
- MD 에 없는 정보 (SQL 대비): 타입·도메인·enum 정의, 시퀀스, 함수, 확장 / CHECK 제약 전부, PK·NOT NULL 제약 이름 / identity 종류·옵션(`auto_increment` 만) / COLLATE 의 스키마 / 파티션 키·경계·하위 파티션 / 외부 서버·옵션 / 뷰 옵션·CHECK OPTION, MV 의 인덱스·코멘트(코멘트는 TOC 에만) / btree 방식, `NULLS NOT DISTINCT`, 인덱스 `WITH (..)` / FK 의 MATCH·DEFERRABLE·NOT VALID·NOT ENFORCED / 원래 인용 형태 / 테이블별 collation(Collate 칸은 DB 기본값).

````
app␠
=============

## Table List
- [active_users ()](#active_users)
 - [orders (주문)](#orders)
 - [users ()](#users)
␠
## active_users
**Information**
|Table type|Charset|Collate|
|---|---|---|
|VIEW|||

**View Create SQL**

```sql
 SELECT id,
    email
   FROM app.users
  WHERE status = 'active'::app.user_status;
```
␠
## orders
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.UTF-8|주문|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|id|integer|NO|nextval('app.orders_id_seq'::regclass)|||PRI|auto_increment||
|user_id|bigint|NO||||MUL|||
|qty|integer|NO|||||||
|qty2|integer|YES|||||STORED GENERATED (qty \* 2)||
|note|text|YES|NULL||C||||

**Index**
- [Normal]orders_user_id_idx(user_id) WHERE (note IS NOT NULL)

**Constraint**
- orders_user_id_fkey FOREIGN KEY (user_id) Reference users.id ON DELETE CASCADE ON UPDATE NO ACTION

␠
…
````
(`␠` 는 공백 한 칸이다.)

## 6. 완결성 표지

- **PG SQL 에는 트레일러가 없다.** MySQL 은 `SET FOREIGN_KEY_CHECKS = @OLD_…;` / `SET SQL_MODE = @OLD_SQL_MODE;` 로 끝나지만 PG 에는 해당하는 줄이 없다 (`sql.rs:367-370`). 파일 안에 버전 표기, 객체 개수, 체크섬도 없다.
- SQL 에서 확인할 수 있는 것:
  - 1~6행 헤더(2.1)가 있는지.
  - 파일이 `\n\n` 으로 끝나는지. 정상 파일은 섹션이든 블록이든 빈 줄로 끝난다. 중간에 잘린 파일은 대개 `;\n\n` 로 끝나지 않지만 블록 경계에서 잘렸다면 구별할 수 없다.
  - 실패 표시 `/* DDL 조회 실패 — … */` 가 없는지.
  - **0바이트 파일**인지. setup 단계에서 모든 스키마 파일을 truncate 해서 열어 두므로 (`export/mod.rs:145-176`), 실행이 중간에 중단되면 그 뒤 스키마 파일은 0바이트로 남는다. 이때 옆의 cross-schema 파일은 이전 실행의 잔재일 수 있다.
- 파일만 보고는 알 수 없는 누락:
  - 스키마 객체 조회 실패. 이때 2.3·2.5 섹션 전체가 빠지는데 경고만 남는다 (`run.rs:325-330`).
  - 위험 이름으로 건너뛴 객체.
  - information_schema 권한 필터 때문에 보이지 않는 테이블·스키마.
  - `--except-tables`·`--target-db` 로 걸러낸 객체.
  - 유일한 확실한 신호는 프로세스다: `--strict` 를 주면 경고가 1건 이상일 때 종료 코드가 1 이다 (`run.rs:341-350`). 로그에도 `Export Complete.`(경고 0건) 또는 `Export Complete — 경고 {n}건 …` 이 남고, `--strict` 이면 그 뒤에 `--strict: 경고 {n}건 …` 오류가 붙는다.
- MD 구조 검사:
  - 1~2행이 제목인지.
  - TOC 항목 수가 `## `(Table List 제외) 섹션 수와 같고 순서대로 대응하는지.
  - 모든 섹션이 `␠` 줄로 끝나고 파일 끝이 `\n␠\n` 인지 (테이블이 0개면 `## Table List\n\n`).
  - 감지할 수 있는 실패 흔적은 Columns 행이 0개인 테이블(컬럼 조회 실패, PG 는 컬럼 0개 테이블도 허용)과 `|VIEW||  |` 다. 인덱스·FK 조회 실패는 블록이 그냥 없어서 감지할 수 없다.

## 7. 버전 이력 (PG 출력이 바뀐 릴리스)

릴리스 커밋 `chore(release): 0.1.N` 바로 앞의 커밋들이 그 버전에 처음 들어간다. **0.1.53 은 태그만 남은 실패한 릴리스**(`2ea1922` 커밋 메시지)라 #44~#52 는 0.1.54 에 들어갔다.

| 버전 | SQL | MD |
|---|---|---|
| 0.1.11 / 0.1.20 / 0.1.23 | — | 파일 이름 `{schema}({endpoint})`, `_port`·`@db`, `~N` (SQL 도 같음) |
| 0.1.15 / 0.1.17 | — | Default `NULL`/`''`/빈칸 구분, 생성 컬럼 빈칸 |
| 0.1.16 | PG18 VIRTUAL 생성 컬럼 | Extra VIRTUAL |
| 0.1.19 / 0.1.22 | — | 인덱스 종류 라벨, `\|`·`<br>` 이스케이프 |
| 0.1.24 | 다른 스키마의 같은 이름 테이블 때문에 생기던 중복 출력 수정 | 동일 |
| 0.1.25 / 0.1.28 | identity 절, 뷰를 `CREATE VIEW` 로 | — |
| 0.1.29 / 0.1.30 | FK 수정 → `/* Foreign Keys */` ALTER 로 분리 | 다중 컬럼·`schema.table` FK |
| 0.1.31 | format_type 타입 표기 | 동일 |
| 0.1.32 | `/* Types & Sequences */` (enum·도메인·복합·시퀀스·OWNED BY) | — |
| 0.1.33 | PARTITION BY / PARTITION OF | 하위 파티션을 목록에서 제외 |
| 0.1.34 | COMMENT ON, EXCLUDE | `[Exclude]` |
| 0.1.35 | — | Key 규칙, Extra 생성식, 방식별 kind, INCLUDE |
| 0.1.36 | MV `WITH NO DATA`, 외부 테이블, 뷰를 테이블 뒤로 | MATERIALIZED VIEW·FOREIGN |
| 0.1.37 | `SET client_encoding`·`standard_conforming_strings` | — |
| 0.1.38 | 세션 `search_path=''`(이름 한정), `CREATE SCHEMA IF NOT EXISTS` | 이름 한정(Type·Default·뷰) |
| 0.1.39 | 제약 본문을 pg_get_constraintdef 원문으로, NOT VALID CHECK 를 ALTER 로 | — |
| 0.1.40–0.1.44 | identity 옵션, 타입 순서·range·빈 enum, 뷰 의존 순서·옵션, 외부·하위 파티션 객체, 컬럼 COLLATE·PG18 NOT NULL 이름·FDW 컬럼 옵션·`ON ONLY` 제거·identity 시퀀스 기본값을 SET DEFAULT 로 | — |
| 0.1.46 | 실패 표시 주석 (이전에는 빈 `;`) | `\`·`` ` ``·`*`·`<` 이스케이프 추가, 인덱스·FK·뷰 행에도 적용 |
| 0.1.48 | cross-schema FK 를 실행 단위 파일 하나 `{source}.cross-schema-fk.sql` 로 (헤더 `/* Cross-schema Foreign Keys — … */`, search_path 없음) | — |
| 0.1.50 | NOT VALID 도메인 CHECK 를 ALTER DOMAIN 으로 | — |
| **0.1.54** | `SET search_path`·`check_function_bodies`, 라벨을 `/* Extensions, Types, Sequences & Functions */` 로, 확장·함수 추가, `/* Functions using table row types */`, 스키마별 cross-schema 파일(+다른 스키마 identity 기본값), pg_depend 순서, range COLLATION, 도메인 NOT NULL 이름, 파티션 인덱스 순서·이름, `--source-label` | `](` 이스케이프, `--source-label` |
| 0.1.55–0.1.59 | 변경 없음 | 변경 없음 |

권장 하한:
- **SQL 은 0.1.54 부터 지원한다.**
  - 이 명세와 생성기가 같다.
  - 판별 방법: 5행이 `SET check_function_bodies = false;` 이고 4행이 `SET search_path = '';` 다.
  - 0.1.38~0.1.52 파일은 헤더·라벨·cross-schema 배치가 다르고, 함수·확장이 아예 없다. 비교하면 "삭제된 객체" 로 오탐한다.
  - 정말 필요하면 관용 모드로 0.1.44~0.1.52 를 받을 수 있다. 라벨은 `/* Types & Sequences */` 이고 SET 은 2줄이다.
  - 0.1.38 미만은 이름 한정이 접속 역할의 search_path 에 따라 달라지므로 지원하지 않는다. 0.1.39 미만은 제약 텍스트가 TD 재구성이라 역시 지원하지 않는다.
- **MD 는 0.1.46 부터 받을 수 있다.** 0.1.54 와의 차이는 `]\(` 뿐이고 4절의 일반 역변환으로 같이 처리된다. 다만 MD 내용으로는 버전을 알 수 없으므로, 내보낸 쪽에서 `td-export --version` 을 함께 기록하게 한다.

## 8. PostgreSQL 서버 버전에 따른 차이

| 서버 | 출력에 보이는 차이 |
|---|---|
| 13 | range 타입에 `MULTIRANGE_TYPE_NAME` 이 없다 (`schema_ddl.rs:179-192`). BEGIN ATOMIC·`NULLS NOT DISTINCT` 없음 |
| 14+ | 모든 range 에 `MULTIRANGE_TYPE_NAME` 이 붙는다. SQL 표준 함수 본문 `BEGIN ATOMIC … END;` 가 생기고, 테이블을 참조하는 본문은 2.5 로 간다 |
| 15+ | `UNIQUE NULLS NOT DISTINCT`, 뷰 `WITH (security_invoker=true)` |
| 16+ | pg_get_viewdef 가 단일 테이블 뷰의 컬럼에 테이블 한정자를 붙이지 않는다 (≤15: `users.id`). 뷰 본문(SQL·MD)이 달라진다 |
| 17+ | 도메인 NOT NULL 이름(`CONSTRAINT "x" NOT NULL`)을 보존한다. ≤16 은 항상 ` NOT NULL` |
| 18 | 테이블 NOT NULL 이 제약이 된다. 이름이 기본값이 아니면 `CONSTRAINT "n" NOT NULL`, ` NO INHERIT` 가 붙고, `NOT VALID` 는 Foreign Keys 섹션의 ALTER 로 간다. 이름을 바꾼 테이블은 옛 자동 이름 때문에 17 과 비교할 때 차이가 생긴다. `NOT ENFORCED`(CHECK 는 인라인, FK 는 ALTER), `WITHOUT OVERLAPS`·`PERIOD`, `GENERATED … VIRTUAL` 도 생긴다 |

일반 원칙: pg_get_* 역파싱 결과는 괄호, 캐스트, 줄바꿈이 메이저 버전마다 조금씩 다를 수 있다. 가능하면 같은 메이저 버전끼리 비교한다.

## 9. 출력하지 않는 객체 (알려진 공백)

- 트리거·이벤트 트리거. 트리거 함수 자체는 함수로 나온다.
- RLS 정책과 `ENABLE ROW LEVEL SECURITY`.
- GRANT·REVOKE, 기본 권한, OWNER, 보안 레이블 (`functions.rs:6`).
- 집계 함수, 연산자, opclass·opfamily, 캐스트, 사용자 collation, 텍스트 검색 객체, base(C) 타입. range 는 SUBTYPE·COLLATION·MULTIRANGE 외의 옵션을 쓰지 않는다 (`schema_ddl.rs:35`).
- 릴레이션과 컬럼 밖의 코멘트: 타입·함수·시퀀스·인덱스·제약·스키마.
- 테이블 속성: UNLOGGED, 저장 파라미터 `WITH (fillfactor…)`(뷰·MV 만 출력), TABLESPACE(테이블·인덱스), 테이블 접근 방식, REPLICA IDENTITY, CLUSTER, 컬럼 STORAGE·COMPRESSION·STATISTICS, `CREATE STATISTICS`, 뷰가 아닌 RULE, 발행·구독.
- 상속(INHERITS) 자식: 상속 컬럼·제약을 펼친 독립 테이블로 나오고 INHERITS 절은 없다.
- 시퀀스 현재값(`setval`)은 출력하지 않는다. `OWNED BY` 는 auto 의존(deptype `a`: serial, 수동 `OWNED BY`)만 나오고, identity 시퀀스는 컬럼의 identity 절로 나온다 (`schema_ddl.rs:402-450`).
- 하위 파티션에만 있는 컬럼 기본값, PG≤17 의 하위 파티션 전용 NOT NULL (`partition.rs:8-9`).
- FDW 의 SERVER·USER MAPPING·WRAPPER (`foreign.rs:3-5`).
- 확장 VERSION, 확장 소속 객체 (의도적으로 제외), 데이터.
- 권한이 없어 information_schema 에 안 보이는 테이블·컬럼·스키마는 **경고 없이** 빠진다. MV 는 pg_class 에서 읽으므로 예외다.
