# Table Diff Manager — 설계 문서

- 작성일: 2026-10-07
- 상태: 설계 확정 대기 (사용자 리뷰 필요)
- 대상 DB: MySQL 8.0 / 8.4 (5.7 미지원)

## 1. 목적

`bin/td-export`(../table-define-exporter 빌드)가 출력한 `.sql` / `.md` 정의서를 업로드한다. 업로드할 때마다 스키마 단위 버전이 생성되고, 임의의 두 버전을 비교한다. 비교 결과는 다음 세 가지다.

1. **변경 내역**: 테이블·뷰·루틴(함수·프로시저) 추가/삭제, 컬럼 추가/삭제/변경(타입·NULL·기본값·코멘트·순서), 인덱스·FK·CHECK·테이블 옵션·파티션 변경
2. **GitHub 스타일 diff 화면**: SQL 모드(기본)와 표 모드 모두 좌측 BASE, 우측 TARGET
3. **차이를 만드는 DDL**: BASE를 TARGET으로 바꾸는 MySQL 8.0 문법 DDL. 화면에 보여주고 복사·다운로드만 지원하며, 앱이 직접 실행하지 않는다.

팀 공용 서버로 운영한다. 자체 계정과 `admin`(전부 + 계정 관리) / `dba`(데이터 변경 전부) / `viewer`(읽기 전용) 세 역할을 둔다. (2026-10-08 개정: 처음에는 admin/viewer 두 역할이었고 viewer 도 rename 을 저장할 수 있었다)

### 비목표 (YAGNI)

- DDL을 DB에 직접 실행하거나 DB에 접속해 스키마를 수집하는 기능 (수집은 td-export가 담당)
- PostgreSQL. `core`의 dialect 경계만 열어 두고 구현하지 않는다. (2026-12-10 개정: dialect 경계가 생겼고 PostgreSQL 은 별도 설계로 지원한다 — `2026-12-10-postgresql-support-design.md`)
- 트리거·이벤트. 사용자 결정으로 범위 밖이다(td-export 출력에도 없다). (2026-10-11 개정: 함수·프로시저는 td-export 0.1.52 SQL 출력부터 지원한다 — 4.1·4.2·4.5·4.6 참고)
- Excel(.xlsx) 업로드
- SSO/OIDC

## 2. 계층과 버전 모델

```
Database (인스턴스 = 물리적 엔진 1개, 예: prod-db-01)
 └─ Schema (엔진 내 DB, 예: shop)
     └─ SchemaVersion v1, v2, v3 …   ← 업로드 1파일 = 1버전
         └─ Object (table | view)  → ObjectRevision r1, r2 … (내용 해시가 바뀔 때만 증가)
```

- **스키마 버전**: 파일 1개를 업로드하면 해당 스키마의 `version_no`가 1 증가한다. 한 번에 여러 파일을 올리면 파일마다 각 스키마의 버전이 하나씩 만들어진다.
- **객체 리비전**: 객체(테이블·뷰)의 정규화된 모델 해시가 직전 리비전과 다를 때만 새 리비전을 만든다. 버전은 "객체 → 리비전" 매핑 스냅샷이다. 따라서 "orders 테이블은 v3, v7에서 변경됨" 같은 객체 이력이 별도 계산 없이 나온다.
- **동일 내용 재업로드**: 정규화 모델이 직전 버전과 완전히 같으면 해당 파일 결과를 `duplicate`로 돌려주고 "변경 없음"을 안내한다(요청 전체는 200).
- **비교 대상**: 같은 스키마의 두 버전이 기본이다. 다른 Database/Schema의 버전과도 비교할 수 있다(예: stg.shop v4 ↔ prod.shop v9의 드리프트 확인). 엔진은 두 모델만 받으므로 추가 비용이 없다.
- **방향**: 엔진이 대칭이라 BASE와 TARGET을 바꾸면 역방향 DDL이 나온다. DMS 전환 매핑이 걸린 Schema 쌍은 역방향에서도 매핑을 뒤집어 rename 으로 반영한다(2026-10-08-dms-migration-mapping-design.md).

## 3. 아키텍처

Node.js 22 + TypeScript, npm workspaces 모노레포.

```
packages/core   순수 TS. 파서·모델·정규화·diff·DDL 생성. I/O 없음. 서버와 브라우저가 공유
apps/server     Fastify + node:sqlite. 인증, 업로드, 저장, diff API, 빌드된 web 정적 서빙
apps/web        React + Vite + TanStack Query + React Router. CSS Modules + CSS 변수 토큰
```

- **배포**: 프로세스 1개가 API와 정적 파일을 함께 서빙한다. Docker 이미지로 배포하고, SQLite 파일은 `DATA_DIR` 볼륨에 둔다.
- **`core` 공유 효과**
  - 업로드 미리보기(스키마명 감지, 파싱 경고)를 브라우저에서 즉시 계산한다.
  - 서버는 받은 원문을 **다시 파싱**한다. 클라이언트 결과는 신뢰하지 않는다.
  - API 응답 타입(`SchemaDiff` 등)을 양쪽이 같은 정의로 쓴다.
- **주요 의존성**
  - `fastify`, `@fastify/cookie`, `@fastify/helmet`, `@fastify/rate-limit`, `@fastify/multipart`, `@fastify/static`
  - `zod`(server 전용; core는 의존성 0)
  - `diff`(jsdiff, 줄·단어 단위 diff)
  - `react`, `react-router`, `@tanstack/react-query`
  - 비밀번호 해시는 `node:crypto`의 `scrypt`를 쓴다(stdlib).
  - SQLite는 Node 표준 `node:sqlite`(DatabaseSync)를 쓴다(네이티브 빌드 불필요).

## 4. `core` 패키지

### 4.1 모델

```ts
type Fidelity = 'full' | 'partial';           // sql 업로드 = full, md 업로드 = partial
// 출처(md)에서 알 수 없는 속성은 객체별 `unknown` 목록에 적는다. diff는 한쪽이라도 unknown인 속성을 건너뛰고 skipped에 기록한다.
// 정확한 타입 정의는 구현 계획(docs/superpowers/plans/2026-10-07-core-engine.md) Task 2의 model.ts를 따른다.

interface Column {
  name: string; type: string;                  // 'varchar(32)', 'bigint unsigned', "enum('a','b')"
  nullable: boolean; default?: string | null;  // null = DEFAULT NULL, undefined = 기본값 없음/알 수 없음
  charset?: string; collation?: string;
  autoIncrement: boolean; onUpdate?: string;
  generated?: { expr: string; stored: boolean };
  invisible: boolean; srid?: number; comment?: string;
}
interface IndexPart { column?: string; expr?: string; length?: number; desc: boolean }
interface Index {
  name: string;                                // PK는 'PRIMARY'
  kind: 'PRIMARY' | 'UNIQUE' | 'INDEX' | 'FULLTEXT' | 'SPATIAL';
  parts: IndexPart[]; using?: 'BTREE' | 'HASH'; invisible: boolean; comment?: string; parser?: string;
}
interface ForeignKey { name: string; columns: string[]; refSchema?: string; refTable: string; refColumns: string[]; onDelete: string; onUpdate: string }
interface Check { name: string; expr: string; enforced: boolean }
interface TableOptions { engine?: string; charset?: string; collate?: string; rowFormat?: string; comment?: string; keyBlockSize?: number; other: Record<string, string> }
interface Table { kind: 'table'; name: string; columns: Column[]; indexes: Index[]; foreignKeys: ForeignKey[]; checks: Check[]; options: TableOptions; partition?: Partitioning; fidelity: Fidelity; parseError?: string; rawDdl?: string }
interface View  { kind: 'view'; name: string; algorithm?: string; security?: string; checkOption?: string; body: string; fidelity: Fidelity; parseError?: string; rawDdl?: string }
interface Partitioning { type: 'RANGE' | 'RANGE COLUMNS' | 'LIST' | 'LIST COLUMNS' | 'HASH' | 'LINEAR HASH' | 'KEY' | 'LINEAR KEY';
  expr: string; count?: number /* HASH/KEY PARTITIONS n */; subpartition?: string /* 서브파티션 절은 문자열 보존 */;
  partitions: { name: string; values?: string /* LESS THAN (…) | IN (…) */; comment?: string; engine?: string }[] }
interface Routine { kind: 'function' | 'procedure'; name: string; params: string /* 괄호 안 원문 */; returns?: string /* function */;
  characteristics: { deterministic?: boolean; dataAccess?: 'CONTAINS SQL' | 'NO SQL' | 'READS SQL DATA' | 'MODIFIES SQL DATA';
    security?: 'DEFINER' | 'INVOKER'; comment?: string; language?: 'SQL' } /* undefined = 기본값 */;
  body: string /* 줄 끝 공백 제거 */; sqlMode?: string; parseError?: string; rawDdl?: string }   // DEFINER는 버린다
interface SchemaModel { name: string; tables: Table[]; views: View[]; routines: Routine[];
  routinesUnknown?: boolean /* MD 출처: 루틴 정보 없음 */;
  evidence?: { level: 'complete' | 'incomplete' | 'unknown'; reason?: string; objects: string[] } /* 원문이 완전한 td-export 출력이라는 증거 — 수준·사유·정의가 끊겼을 수 있는 객체. 없으면 unknown (15회차 개정, 14회차의 incomplete 를 대체) */ }
```

### 4.2 SQL 파서 (`parseSqlDump`)

- **입력**: td-export SQL 파일. `/* Database : x */` 헤더 뒤에 `/* Table : t */` + DDL이 반복된다. DDL은 `SHOW CREATE TABLE` 원문이다.
  - td-export 0.1.31 ~ 0.1.36의 변경은 PostgreSQL 출력뿐이고 MySQL SQL·MD 출력은 0.1.30과 바이트 단위로 같다(0.1.36으로 같은 DB를 다시 뽑아 확인, 뷰는 테이블 뒤로 오지만 이 샘플에는 뷰가 없음). 파서는 문장 순서에 의존하지 않는다.
  - td-export 0.1.30+는 맨 앞에 `SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;`, 맨 끝에 `SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;`를 붙인다. `SET`으로 시작하는 문장은 경고 없이 건너뛴다. 단 `;`가 빠져 뒤의 `CREATE`가 같은 문장에 붙었으면(같은 줄이든 다음 줄이든, 문자열·주석 밖의 `CREATE` 토큰이면) 건너뛰지 않고 `parse-error`로 남긴다. 그 밖의 CREATE가 아닌 문장은 계속 `parse-error` 경고를 낸다.
- **분할**: 따옴표·백틱·괄호 깊이를 인식하는 토크나이저로 문장(`;`)과 최상위 쉼표를 나눈다. 줄 단위로 나누지 않는다. COMMENT 문자열 안의 쉼표나 개행이 있어도 깨지지 않게 하기 위해서다.
- **CREATE TABLE 해석 범위**
  - 컬럼 속성 전체: CHARACTER SET, COLLATE, NULL/NOT NULL, DEFAULT(리터럴·`CURRENT_TIMESTAMP`·`(expr)`·16진수/비트 리터럴 `0x00FF`·`b'101'`·`0b101`·`x'0A'` — lexer 가 한 토큰으로 읽는다), AUTO_INCREMENT, ON UPDATE, GENERATED ALWAYS AS … VIRTUAL/STORED, INVISIBLE, SRID, `/*!50606 STORAGE DISK|MEMORY */`, `/*!50606 COLUMN_FORMAT FIXED|DYNAMIC|DEFAULT */`, COMMENT. 재출력 순서는 8.4 SHOW CREATE 와 같다: 타입, 문자셋, 콜레이션, GENERATED, NULL, SRID, STORAGE, COLUMN_FORMAT, DEFAULT, ON UPDATE, AUTO_INCREMENT, INVISIBLE, COMMENT (`DEFAULT NULL /*!80023 INVISIBLE */ COMMENT …`, 9회차 개정 — 픽스처 `show-create-84.sql`, 골든 `column-literal-attrs`). binary·varbinary 기본값은 8.4 SHOW CREATE 가 UTF-8 로 유효한 바이트면 `0x…` 대신 따옴표 문자열(`'A\0'`, `'A''\n\\'`, 제어 바이트는 그대로)로 내며 그대로 왕복한다(골든 `column-literal-binary`·파서 단위 테스트, 10회차 개정 — 기존 골든 픽스처를 바꾸지 않으려 새 시나리오로 보강). STORAGE·COLUMN_FORMAT·인덱스 KEY_BLOCK_SIZE 는 MD 가 모르는 속성이라 한쪽이 partial 이면 비교하지 않고 skipped 로 남긴다
  - 키: PRIMARY/UNIQUE/KEY/FULLTEXT/SPATIAL. prefix 길이, DESC, 함수형 키 파트 `((expr))`, `USING`, `KEY_BLOCK_SIZE=n`(테이블 값과 다를 때만 나온다, 9회차 개정), `COMMENT`, `/*!80000 INVISIBLE */`, `WITH PARSER`
  - `CONSTRAINT … FOREIGN KEY … REFERENCES …`, `CONSTRAINT … CHECK (…) [/*!80016 NOT ENFORCED */]`
  - 테이블 옵션: 나머지 `KEY=VALUE`는 `other`에 보존
  - `/*!50100 PARTITION BY … */`: 타입·표현식·파티션 목록(이름, VALUES, COMMENT, ENGINE)을 구조화해 파싱. 서브파티션 절만 문자열 보존
- **루틴 (td-export 0.1.52+)**: `/* Routines */` 구간에 루틴마다 `SET @OLD_ROUTINE_SQL_MODE = @@SQL_MODE, SQL_MODE = '…';` → `DELIMITER ;;` → `CREATE [DEFINER=…] FUNCTION|PROCEDURE …;;` → `DELIMITER ;` → `SET SQL_MODE = @OLD_ROUTINE_SQL_MODE;` 가 온다. 문장 분리기는 줄 맨 앞의 `DELIMITER x` 를 인식해 이후 문장 끝을 `x` 로 바꾸고(문자열·주석 안의 구분자는 무시), DELIMITER 줄 자체는 문장으로 내보내지 않는다. 직전 `SET @OLD_ROUTINE_SQL_MODE` 의 SQL_MODE 값을 다음 루틴의 `sqlMode` 로 붙인다. `parseRoutine` 은 이름·파라미터·RETURNS 타입(문자셋·콜레이션 포함)·특성(순서 무관)·본문을 나누고 DEFINER 는 버린다. 실패하면 `parse-error`(kind `routine`) 경고와 `rawDdl` 로 남긴다.
- **CREATE VIEW 해석**: `CREATE ALGORITHM=… DEFINER=… SQL SECURITY … VIEW \`v\` AS … [WITH … CHECK OPTION]`. DEFINER는 버린다.
- **파싱 실패**: 파일 전체를 거부하지 않는다. 해당 객체만 `parseError` + `rawDdl`로 저장하고 업로드 결과에 경고로 표시한다(5.2 참고).
- **정규화** (diff 노이즈 제거)
  - 테이블 옵션의 `AUTO_INCREMENT=N`은 제거한다.
  - 정수형 표시 폭(`int(11)`)은 제거한다. 단, `tinyint(1)`은 유지한다(8.0.19+ 출력 기준).
  - 타입 키워드는 소문자, 식별자는 원문 대소문자를 유지한다.
  - 정규화 규칙은 `normalize.ts` 한 곳에서만 관리한다.

### 4.3 MD 파서 (`parseMdDump`)

td-export MD 형식을 따른다.

- **스키마명**: 첫 줄 제목에서 읽는다.
- **테이블명**: `## Table List`의 `[Name (comment)](#anchor)`에서 원래 대소문자를 복원한다. 섹션 헤딩 `## name`은 소문자라서 쓰지 않는다. 이름에 공백이 있을 수 있어(`Order Items`) 소문자로 바꾸면 앵커와 같아지는 ` (` 앞부분을 이름으로 읽는다(2026-10-11 개정).
- **표 섹션**
  - Information 표: Engine / Row format / Collate / Comment
  - Columns 표: Name, Type, Nullable, Default, Charset, Collation, Key, Extra, Comment
  - td-export 0.1.22+는 셀 안의 `|`를 `\|`로, 줄바꿈을 `<br>`로 이스케이프한다. 0.1.22를 직접 가리키는 표기가 없으므로 상세 인덱스 형식(0.1.19+)으로 판별된 파일만 이스케이프되지 않은 `|`로 셀을 나누고 `\|`를 되돌린다. 그 밖의 파일은 모든 `|`로 나눈다(0.1.15 코멘트가 `C:\`처럼 `\`로 끝나도 그대로 읽는다). `<br>`은 버전과 관계없이 줄바꿈으로 읽는다(0.1.21 이하 코멘트에 `<br>` 글자가 그대로 있으면 SQL과 다르게 보인다).
  - td-export 0.1.30도 백슬래시는 이스케이프하지 않는다. 그래서 0.1.22+ 파일에서 `\`로 끝나는 셀 뒤의 구분자 `|`는 `\|`(이스케이프된 `|`)와 구분할 수 없어, 그 셀과 다음 셀이 합쳐진다. 단 줄 끝의 `|`는 항상 표 구분자로 먼저 떼어 내므로 마지막 셀(Comment)의 `C:\`와 `C:|`는 구분된다.
  - 그 이전 버전은 `|`를 이스케이프하지 않는다. 셀 수가 열 수보다 많으면 넘친 셀을 마지막 Comment로 합친다.
  - td-export 0.1.46+(#37·#48)는 셀·인덱스·FK 줄의 `\` `` ` `` `*` `<` 앞과 `](` 의 `(` 앞에 백슬래시를 붙인다(줄바꿈은 `<br>`, 테이블 목록의 이름과 뷰 SQL 블록은 이스케이프하지 않음). 버전 표기가 없으므로 인덱스 판별과 따로, 파일 단위로 백슬래시 연속(k개) 뒤 글자를 센다. 새 형식 증거는 새 형식에서만 생기는 `` ` ``·`*`·`<`(`<br>` 제외) 앞의 홀수 k 뿐이다. 옛 형식 증거는 그 글자들 앞의 짝수 k(0 포함, 맨몸 글자), 그 밖의 글자 앞 홀수 k(새 형식은 백슬래시를 늘 둘씩 낸다), 따옴표 Default 안의 k ≡ 2 (mod 4)(제어 문자 이스케이프 `\n` 등 앞 제외)다. 따옴표 Default 의 4의 배수 k(`'\\\\srv'` 같은 UNC 경로)는 두 형식 모두 낼 수 있어 증거가 아니다. 옛 형식 증거가 있으면 옛 형식, 새 형식 증거만 있으면 셀을 이스케이프되지 않은 `|` 로 나누고 이스케이프를 푼 뒤(셀 복원) Default 를 SQL 리터럴로 해석한다. 둘 다 없으면(맨몸 리터럴 Default 로 0.1.20 이하가 확실한 파일 제외) 기존 해석을 유지하되, 백슬래시가 든 따옴표 Default 는 두 형식에서 값이 달라 `unknown: ['default']` 로 둔다(2026-10-11 개정, 2회차: 판별 분리·UNC 증거 제외·모호한 기본값 미확인).
- **형식 판별(파일 단위)**: 이전 버전이 낼 수 없는 표기가 하나라도 있으면 그 버전 이상으로 본다.

  | td-export | Default 칸 | Index 목록 | 판별 근거 |
  |---|---|---|---|
  | ~0.1.14 (legacy) | NULL·`''`·기본값 없음이 모두 빈 칸 → nullable 컬럼 기본값은 unknown | `[Normal\|Unique]` + 컬럼명만 | 아래 어느 것도 없음 |
  | 0.1.15~0.1.20 (v2) | 기본값 없는 nullable → `NULL`, NOT NULL → 빈 칸, 빈 문자열 → `''`, 문자열은 따옴표 없이(`Y`) | (0.1.19+) 아래 상세 형식 | Default가 정확히 `NULL` 또는 `''` |
  | 0.1.21+ (quoted) | 문자열·날짜 리터럴을 SQL처럼 인용(`'Y'`, `'it''s'`, `'a\\b'`, `'NULL'`). 숫자·bit·`CURRENT_TIMESTAMP`·표현식은 그대로 | 상세 형식 | 문자열·날짜 컬럼에 따옴표 없는 리터럴 Default가 없고, 따옴표로 감싼 비어 있지 않은 Default가 1개 이상 |

  - quoted 판별은 반대 증거를 먼저 본다. 문자열·날짜 계열(char/varchar/text/enum/set/date/datetime/time/timestamp) 컬럼에 따옴표 없는 Default가 하나라도 있으면(0.1.21+도 맨몸으로 내는 `NULL`·`CURRENT_TIMESTAMP[(n)]`·숫자, `DEFAULT_GENERATED` 표현식, 생성 컬럼은 제외) 0.1.20 이하로 보고 `'x'` 같은 Default는 값 자체(`'''x'''`)로 읽는다. 셀 이스케이프를 아직 모르므로 `|` 전부로 나눈 결과와 `\|`를 빼고 나눈 결과가 모두 맨몸일 때만 증거로 쓴다. 그런 증거가 없고 따옴표 Default가 있으면 quoted다.
  - 판별 근거가 둘 다 없으면(문자열 기본값이 없고 따옴표 Default도 없음) 따옴표 규칙은 쓸 일이 없다. 인덱스 상세 형식은 상세 표기가 있을 때만 켜므로, 이런 0.1.30 파일에서 상세 표기가 하나도 없으면(예: 숫자 컬럼 인덱스뿐) 보수적으로 키 파트 상세를 unknown으로 둔다.
  - quoted의 따옴표 리터럴은 디코딩해 `SHOW CREATE` 인용 규칙(`quoteString`)으로 다시 쓴다. 숫자(`0`, `0.00`)는 `SHOW CREATE`처럼 `'0'`으로 인용한다. 문자열 `'NULL'`과 `DEFAULT NULL`을 구분한다.
- **Index 목록**: `- [Normal|Unique|Fulltext|Spatial]name(parts) [WHERE …]`. MD에는 PRIMARY가 목록에 나오지 않는다.
  - 상세 형식(0.1.19+, `[Fulltext]`/`[Spatial]`·` DESC`·괄호가 하나라도 있거나 quoted면 파일 전체에 적용): 키 파트는 `col`, `col(10)`(prefix), `col DESC`, 함수식 `lower(\`c\`)`(바깥 괄호 없음, information_schema가 백슬래시 이스케이프를 한 겹 더 씌운 원문)이다. 이스케이프를 한 겹 벗긴 글자로 괄호·따옴표 밖의 쉼표를 찾아 나누고, 키 파트 원문이 테이블 컬럼명(prefix 포함)이면 컬럼(식별자는 이스케이프되지 않으므로 원문 그대로), 아니면 이스케이프를 벗긴 함수식으로 읽는다. 이때 키 파트 상세(DESC·prefix·함수식)를 비교한다. SPATIAL은 prefix 길이를 출력하지 않는다(`SHOW CREATE`와 같음).
  - 상세 형식이 아니면 컬럼명만 읽고 키 파트 상세는 unknown이다.
- **td-export 버그 대응**: `non_unique` 조회 실패 시 UNIQUE 인덱스도 `[Normal]`로 출력된다(샘플에서 13개 UNIQUE가 모두 Normal). `[Unique]`는 신뢰하고, `[Normal]`은 인덱스 종류를 unknown으로 둔다. 상세 형식(0.1.19+)의 `[Normal]`은 INDEX와 UNIQUE 중 무엇인지만 모르므로, 양쪽 키 파트 상세가 알려져 있으면 FULLTEXT·SPATIAL과의 차이(`Normal` ↔ `Fulltext`)는 종류 변경으로 비교한다. 0.1.19 미만은 FULLTEXT·SPATIAL도 `[Normal]`로 출력하므로 계열도 비교하지 않는다.
- **PK**: Columns 표의 `Key=PRI` 컬럼들로 구성한다. 복합 PK의 컬럼 순서는 표 순서로 추정한다 → `partial`.
- **Extra 정규화**: Extra 칸은 information_schema `EXTRA` 속성 뒤에 생성식이 붙은 값이다. 앞에서부터 속성 토큰(`auto_increment`, `DEFAULT_GENERATED`, `on update X`, `VIRTUAL/STORED GENERATED`, `INVISIBLE`)만 떼어 판단한다(생성식 안의 `'invisible'` 같은 글자를 속성으로 읽지 않는다). `DEFAULT_GENERATED`는 버리고, `on update X`는 `onUpdate`로, `auto_increment`는 `autoIncrement`로, `VIRTUAL/STORED GENERATED`는 `generated`(표현식 미상, 저장 방식은 앎)로 옮긴다.
- **Constraint 목록**: FK만 있다. `- name FOREIGN KEY (c1, c2) Reference t.col|t(r1, r2) ON DELETE … ON UPDATE …`.
  - 0.1.28 이하는 다중 컬럼 FK를 참조 컬럼마다 한 줄씩 낸다 → 이름으로 합친다. 0.1.29+는 한 줄에 `t(r1, r2)`로 낸다.
  - 0.1.29+는 다른 스키마를 참조하면 `schema.t.col` / `schema.t(r1, r2)`로 낸다 → `refSchema`.
- **뷰**: fenced ```sql 블록에서 읽는다.
- **알 수 없는 속성**(undefined로 둔다): 인덱스 USING·코멘트·가시성·PARSER, `[Normal]`의 종류, PK 키 파트 순서·상세, CHECK, 파티션, generated 표현식, 컬럼 charset/collation·SRID, 테이블 charset(collate에서 추정하지 않음). 0.1.19 미만 형식이면 FULLTEXT/SPATIAL 구분, prefix 길이, DESC도 알 수 없다.
- **MD가 원리적으로 표현할 수 없는 예외**
  - `binary`/`varbinary` 기본값: information_schema는 16진수(`0x6162`), `SHOW CREATE`는 문자열(`'ab'`)로 준다 → 16진수 기본값은 unknown으로 둔다. **따라서 MD가 끼는 비교에서는 binary/varbinary 컬럼의 기본값 변경이 보이지 않는다.**
  - 인덱스 함수식이 아니라 컬럼으로 오인할 수 있는 경우: 키 파트 원문이 마침 테이블 컬럼명과 같으면 컬럼으로 읽는다(실제로는 생기지 않는다). 백슬래시가 들어간 컬럼명은 원문으로 비교하므로 보존된다.
  - 실데이터 샘플(td-export 0.1.30 `sample-app`)에서는 위 예외가 없어 SQL과 MD의 diff가 비어 있다.
- **fidelity**: `partial`로 표시한다.

### 4.4 프린터 (`printTable`, `printView`, `printRoutine`)

- 모델을 MySQL `SHOW CREATE TABLE`과 **같은 형식**으로 출력한다. 2칸 들여쓰기, 한 줄에 요소 하나, 컬럼 → 키 → FK → CHECK 순서, 닫는 괄호 뒤에 옵션.
- SQL 모드 diff 화면은 원문 대신 **프린터 출력끼리** 비교한다. 이유는 두 가지다.
  - MD 출처 버전과 SQL 출처 버전을 같은 형식으로 비교할 수 있다.
  - 정규화가 화면에도 일관되게 적용된다.
- `printRoutine` 은 `SHOW CREATE FUNCTION/PROCEDURE` 형식(DEFINER 없이)으로 찍는다. 특성은 MySQL 과 같은 순서(데이터 접근 → DETERMINISTIC → SQL SECURITY INVOKER → COMMENT)로, 기본값(CONTAINS SQL, NOT DETERMINISTIC, SQL SECURITY DEFINER, LANGUAGE SQL)은 찍지 않는다(MySQL 8.0/8.4 출력으로 확인).
- **왕복 보장**: `print(parse(ddl)) === normalize(ddl)`를 테스트 불변식으로 둔다. 업로드할 때 왕복이 깨진 객체는 경고를 띄우고, 화면에는 원문을 함께 볼 수 있게 한다.

### 4.5 diff 엔진 (`diffSchemas(base, target, renames) → SchemaDiff`)

```ts
type Op = 'add' | 'drop' | 'modify' | 'rename';
interface Change<T> { op: Op; name: string; oldName?: string; from?: T; to?: T; fields: string[] }
interface OptionChange { key: string; from?: string; to?: string }   // key: 'ENGINE', 'DEFAULT CHARSET', 'COLLATE' …
interface TableDiff { op: Op; name: string; oldName?: string; from?: Table; to?: Table;
  columns: Change<Column>[]; moved: string[] /* 위치가 바뀐 컬럼(TARGET 이름) */; indexes: Change<Index>[];
  foreignKeys: Change<ForeignKey>[]; checks: Change<Check>[]; options: OptionChange[];
  partition?: { from?: Partitioning; to?: Partitioning };
  skipped: string[] /* partial 출처라 비교 못 한 속성 ('column.charset', 'checks' …) */;
  unparsed: boolean /* 파싱 실패 객체의 원문이 달라짐 */ }
interface ViewDiff { op: 'add' | 'drop' | 'modify'; name: string; from?: View; to?: View; fields: string[] }
interface RenameMapping { kind: 'table' | 'column' | 'index'; table?: string /* column/index: TARGET 테이블명 */; from: string; to: string }
interface SchemaDiff { tables: TableDiff[]; views: ViewDiff[];
  renameCandidates: RenameMapping[];
  ignoredRenames: { mapping: RenameMapping; reason: string }[] /* 대상 없음·원본 없음·이름 충돌·매핑 충돌·테이블 없음 (17회차 2: 중복 매핑을 매핑 충돌로 대체) */;
  partial: boolean /* 한쪽이라도 partial 출처 */;
  routines: RoutineDiff[]; routinesUnknown: boolean /* 한쪽이라도 MD 출처라 루틴을 비교하지 않음 */;
  manualTables: { table: string; reason: string; note: string }[] /* 생성 DDL 을 그대로 실행할 수 없어 문장을 수동 확인으로 돌릴 테이블 */
  schemaNames?: string[] /* BASE·TARGET 스키마 이름(빈 이름 제외). 뷰 본문의 다른 스키마 한정 참조를 로컬 의존에서 뺀다 (11회차 개정) */
  targetEvidence?: SchemaEvidence /* TARGET 완전성 증거 (completeness.targetEvidence — 원문 판정, 식별 불가 parse-error 문장·객체 0개는 incomplete). complete 가 아니면 부재 기반 파괴 문장을 수동 확인으로, objects 의 문장은 모두 수동 확인으로 돌린다. 없으면(옛 JSON) unknown (15회차 개정, 13·14회차의 targetIncomplete·incompleteObjects 를 대체) */ }
interface RoutineDiff { op: 'add' | 'drop' | 'modify'; kind: 'function' | 'procedure'; name: string; from?: Routine; to?: Routine;
  fields: string[] /* 'params', 'returns', 'characteristics.deterministic' …, 'body', 'sqlMode' */ }
```

- **매칭 기준**
  - 객체·컬럼·인덱스·FK·CHECK는 이름으로 매칭한다.
  - 테이블/컬럼명 비교는 대소문자를 구분한다. `lower_case_table_names` 설정은 사용자가 맞춘다고 가정한다.
- **컬럼 순서**: 양쪽에 공통으로 있는 컬럼의 LCS를 구한다. LCS에 들지 않는 컬럼만 "위치 변경"으로 표시한다(불필요한 `AFTER` 남발 방지).
- **rename 후보** (자동 적용 안 함, 5.4 참고)
  - 컬럼: 같은 테이블에서 drop 1개와 add 1개의 정의(이름 제외)가 같으면 후보로 둔다.
  - 인덱스: 정의가 같고 이름만 다르면 후보로 둔다.
  - 테이블: drop된 테이블과 add된 테이블의 컬럼 구성이 같으면 후보로 둔다.
- **rename 매핑을 받으면** drop+add 쌍을 `rename` 하나로 합치고, 나머지 속성 차이는 `fields`에 담는다.
  - 매핑 충돌(17회차 2): 같은 범위(kind·TARGET 테이블)에서 서로 다른 원본이 같은 목적지로 가거나(다대일 `a→c`·`b→c`) 한 원본이 여러 목적지로 가는(일대다 — 다대일을 뒤집은 역방향) 매핑은 이름을 대소문자 무시로 비교해 찾고(`conflictingRenames`), 어느 것도 적용하지 않고 모두 `ignoredRenames` 에 `매핑 충돌` 로 남긴다. 예전에는 첫 매핑만 적용하고 나머지를 `중복 매핑` 으로 남겨 `RENAME a→c; DROP TABLE b` 가 경고 없이 나왔다. 똑같은 매핑의 반복은 충돌이 아니다.
  - 매핑은 같은 대상이 아직 짝지어지지 않았을 때 적용한다. 새 이름이 BASE 에 있으면 그 BASE 객체도 다른 매핑으로 옮겨져야 하고, 옛 이름이 TARGET 에 있으면 그 TARGET 객체도 다른 매핑으로 채워져야 한다(맞바꾸기 a↔b, 연쇄 a→b·b→c, 교체 log→log_2025·log_new→log). 조건을 못 맞춘 매핑을 빼면 다른 매핑이 무너질 수 있어 안정될 때까지 반복한다. 적용하지 못한 매핑은 이유와 함께 `ignoredRenames`에 담는다(2026-10-11 개정: 이전에는 이름이 겹치면 모두 '이름 충돌'이었다).
  - 파싱 실패 테이블은 테이블 rename 후보에서 뺀다.
- **FK 참조와 rename**: InnoDB 는 `RENAME TABLE`·`RENAME/CHANGE COLUMN` 때 다른 테이블 FK 의 참조 테이블·참조 컬럼도 따라 옮긴다. 그래서 FK 는 BASE FK 의 `refTable`·`refColumns` 에 적용된 테이블·컬럼 rename 을 반영한 값으로 TARGET 과 비교한다(`refSchema` 가 없는 같은 스키마 FK 만). 단순 rename 에서는 FK DROP/ADD 가 나오지 않고, 교체(log→log_2025·log_new→log)·맞바꾸기 뒤 TARGET 이 같은 이름을 가리키면 FK DROP+ADD 로 잡힌다(2026-10-11 2회차 개정).
- **CHECK·FK 자동 이름과 테이블 rename**: `RENAME TABLE` 은 자동 제약명 `<옛 테이블>_chk_N`·`<옛 테이블>_ibfk_N` 을 `<새 테이블>_…_N` 으로 바꾸므로(맞바꾸기·연쇄의 임시 이름을 거쳐도 마지막 이름), rename 된 테이블은 BASE CHECK·FK 이름을 새 이름으로 바꿔 비교·출력한다. 1단계 FK DROP 은 rename 전이라 옛 이름을 쓴다(CHECK 2026-10-11 2회차, FK 3회차 개정). 보정한 FK 이름이 같은 테이블의 다른 FK 이름과 겹치면(`c_ibfk_1` 과 명시적 `c2_ibfk_1`, `c→c2`) 보정하지 않고 원래 이름으로 비교하며, 그 테이블은 `manualTables` 에 넣어 문장을 수동 확인으로 돌린다(4회차 개정).
- **삭제되는 컬럼을 쓰던 인덱스·FK·CHECK**: MySQL 은 `DROP COLUMN` 때 그 컬럼을 쓰던 인덱스를 지우거나 줄이고, CHECK 는 함께 지우거나 삭제를 거부한다(error 3959). 같은 이름으로 들어오는 컬럼(DMS `name` 삭제 + `full_name→name`)이 있어 TARGET 과 같아 보여도, 삭제되는 BASE 컬럼을 참조하던 인덱스·FK·CHECK 는 변경으로 보고 다시 만든다(2026-10-11 3회차 개정).
- **파티션**: 방식·표현식·개수·파티션 목록과 `SUBPARTITION BY …` 절을 비교한다.
- **생성 컬럼**: 한쪽이 MD(표현식 미상)여도 생성 여부와 저장 방식(VIRTUAL/STORED)은 비교하고, 표현식만 `skipped`(`column.generated`)로 남긴다.
- **루틴**: (종류, 이름)으로 짝짓고 이름은 대소문자를 구분하지 않는다(MySQL 루틴 이름 규칙). 기본값과 같은 명시 특성은 생략과 같다. 본문은 줄 끝 공백·줄바꿈(CRLF) 차이만 무시한다. `sqlMode` 는 양쪽 다 알 때만 비교한다. rename 후보는 만들지 않는다. 한쪽이라도 `routinesUnknown`(MD)이면 루틴은 비교하지 않고 `routines: []`, `routinesUnknown: true` 를 돌려준다(모두 drop/add 로 보이지 않게).
- **비교 제외**: 뷰·루틴 DEFINER, `AUTO_INCREMENT=N`. 4.2 정규화 단계에서 제거한다.

### 4.6 DDL 생성기 (`generateDdl(diff) → Statement[]`)

```ts
interface Statement {
  object: string; kind: 'table' | 'view' | 'function' | 'procedure'; op: Op;
  sql: string;        // ';' 없음(delimited 제외). comment=true면 '-- ' 주석 줄로만 이루어진다
  delimited?: boolean; // 루틴 CREATE: sql 이 `DELIMITER ;;` … `;;` `DELIMITER ;` 로 스스로 끝난다 (';' 를 덧붙이지 않음)
  comment: boolean;   // 실행할 SQL이 없는 안내 문장 (수동 확인, 파티션 COMMENT 변경 등)
  notes?: string[];   // 문장 위에 '-- '로 붙는 안내 (MD 기반 미확인 속성 등)
  related?: string[]; // 한 문장이 여러 테이블을 다룰 때(얽힌 테이블 rename) 그 테이블들의 TARGET 이름. 화면은 관련 카드 모두에 보여 준다
  depends?: string[]; // 다른 테이블 문장과 함께 실행해야 하는 묶음의 테이블들(object 포함, 이름순). FK 로 묶인 컬럼 타입·문자셋 변경(fk-retype 묶음) — 부모 MODIFY 만 실행하면 자식 FK 해제·재추가가 없어 error 3780 (6회차 개정)
  fkDrops?: string[]; fkAdds?: string[]; // 이 문장이 해제(1·1-b단계) / 추가(8단계)하는 FK 가 참조하는 같은 스키마 테이블(TARGET 이름). 객체 카드 복사 묶음 계산용 (7회차 개정)
  frees?: string[];   // 테이블 rename 이 비우는 BASE 이름(묶음 안에서 다시 차지하는 이름 제외). 객체 카드 복사 묶음 계산용 (8회차 개정)
  reads?: string[];   // 뷰 생성 문장의 본문이 FROM/JOIN 으로 읽는 테이블·뷰 이름(`objectReferences().relations`). 9단계 뷰 정렬과 같은 값을 객체 카드 복사 묶음이 쓴다 (9회차 개정)
  calls?: string[];   // 뷰 생성 문장의 본문이 부르는 함수 이름(`objectReferences().routines`). 카드 묶음은 함수 문장과만 대소문자 무시로 비교한다 (10회차 개정)
  keepsIncomingFks?: boolean; // 이 테이블 변경이 들어오는 FK 의 참조 컬럼·키를 건드리지 않음 — 카드에 자식 FK 해제를 넣지 않는다 (13회차 개정. 순수 테이블 rename 의 RENAME TABLE 도, 15회차 — 얽힌 rename 묶음도, 16회차)
  evidenceHold?: boolean; // TARGET 완전성 증거가 없어 수동 확인으로 돌린 부재 기반 파괴 문장 (요약 탭이 센다, 15회차)
  staleHold?: boolean; // 예전 파서로 저장된 버전(stale-model — 원문 없음·모델 손상 포함, 17회차)이 낀 diff 라 수동 확인으로 돌린 문장 (holdAllStatements, 요약 탭이 센다, 16회차)
}
```

**객체 카드 복사 묶음** (`objectStatements(stmts, kind, name)`, 7회차 개정): 그 객체의 문장(related 포함)에서 시작해 단독 실행에 필요한 다른 객체 문장을 고정점까지 더하고, 전체 DDL 순서의 부분 집합으로 낸다. 함께 들어간 다른 객체는 `dependencies`(이름순)로 카드에 "의존 문장 포함: …" 으로 보인다. 의존이 없으면 자기 문장만이다.

- `depends` 묶음(fk-retype)의 테이블 문장 전부
- 의존 매칭은 문장이 다루는 모든 이름(`object` 와 `related`)으로 한다(13회차 개정): 맞바꾸기 rename 은 object 하나에 related 로 두 테이블을 묶으므로, 맞바꾼 뒤의 `coupon` 을 읽는 새 뷰 카드는 묶음 `RENAME TABLE` 을 넣는다(빠지면 교환 전 테이블을 읽는다, 골든 `card-view-swap-rename`). 뷰 참조·FK 해제·이름 비우기 모두 같다
- 포함 관계 닫힘(11회차 개정): 카드에 어떤 테이블 문장이 하나라도 들어가면 그 테이블의 문장 전부(FK 해제·재추가 포함, DROP TABLE 제외)를 넣는다. 새 자식 테이블을 읽는 뷰 카드가 `CREATE c` 만 넣고 FK 추가를 빼면 FK 없는 테이블이 되고, FK 컬럼을 바꾸는 기존 테이블의 본 ALTER 만 넣고 선행 FK 해제를 빼면 `Cannot drop column … needed in a foreign key constraint` 로 실패한다(8.0/8.4 실측, 골든 `card-view-fk-closure`). 넣은 문장의 의존은 아래 규칙으로 다시 넓힌다
- FK 추가 문장(`fkAdds`): 참조 테이블의 문장 전부(위 닫힘 규칙, DROP TABLE 제외)
- 테이블을 바꾸거나(rename·변경) 지우는 문장: 그 테이블을 참조하는 다른 테이블의 FK 해제 문장(`fkDrops`) — 삭제되는 자식은 해제 문장만(자식 DROP TABLE 은 넣지 않는다), 남는 자식은 재추가까지 그 테이블 문장 전부 (error 3780·3730; `drop-fk-tables`, `fk-drop-parent-widen`, `fk-rename-widen`). 들어오는 FK 와 실제로 충돌하는 변경에만 넣는다(13회차 개정): 테이블 삭제, 파싱 실패, 파티션·옵션(COMMENT 제외) 변경, 참조 컬럼의 삭제와 FK 를 유지할 수 없는 변경(타입·문자셋·콜레이션·NULL 성 등 COMMENT·DEFAULT 밖의 속성), 참조 컬럼을 담은 인덱스의 삭제·변경·rename. 참조 컬럼의 단순 rename(`RENAME COLUMN`, 속성 동일)·COMMENT·DEFAULT 변경·위치 이동(`FIRST`/`AFTER`)은 InnoDB 가 자식 FK 를 유지하고 참조 컬럼 이름도 따라 옮기므로(8.4 실측) 충돌이 아니다 — 자식 `c` 삭제 + `p.id→new_id` rename 이면 `p` 카드에 `c` 의 FK 해제를 넣지 않는다(골든 `card-parent-rename-keep-fk`, 14회차 개정). 순수 테이블 rename(`RENAME TABLE p TO p2` 한 쌍)도 MySQL 이 자식 FK 의 참조 테이블을 새 이름으로 옮기므로(8.4 실측) 충돌이 아니다 — 자식 `c` 삭제 + `p→p2` 면 `p2` 카드는 `RENAME TABLE` 하나다(골든 `card-parent-rename-child-drop`, 15회차 개정). 얽힌 rename 묶음(맞바꾸기·연쇄·임시 이름 `__tdm_tmp_n` 경유)의 `RENAME TABLE` 도 절마다 같은 규칙이라 자식 FK 가 물리 테이블을 따라가므로 충돌이 아니다 — 자식 `c`(→`p`) 삭제 + `p↔q` 맞바꾸기면 `p`·`q` 카드는 묶음 `RENAME TABLE` 하나다(골든 `card-swap-rename-child-drop`, 16회차 3 개정 — 13회차에는 묶음을 충돌로 보아 `c` 의 FK 만 지웠다). rename 된 테이블의 본 ALTER(rename 뒤 `ALTER TABLE p2 …`)도 같은 충돌 판정을 하되, 들어오는 FK 의 참조 테이블은 BASE 이름이라 그 테이블의 BASE 이름(`oldName`, 맞바꾸기면 물리 테이블)으로 찾는다 — `p→p2` 또는 `p↔q` 에 무관한 컬럼 추가 + 자식 `c` 삭제면 카드는 `RENAME TABLE` + `ADD COLUMN` 이고 `c` 의 FK 해제는 넣지 않는다(골든 `card-parent-rename-add-child-drop`·`card-swap-rename-add-child-drop`, 8.4 실측, 17회차 4 개정 — 이전에는 rename 된 테이블의 ALTER 를 모두 충돌로 보아 `c` 의 FK 만 지웠다). 그 밖의 변경(컬럼 추가 등)은 `keepsIncomingFks` 로 표시해 넣지 않는다 — 부모 `p` 에 `memo` 만 추가하고 자식 `c` 를 지우면 `p` 카드에 `c` 의 `DROP FOREIGN KEY` 를 넣지 않는다(카드만 실행하면 `c` 는 남고 FK 만 사라진다, 골든 `card-parent-child-drop`)
- 뷰 생성·교체: 본문이 참조하는 테이블(생성·변경)·뷰·함수 문장 (예: `routines` 의 `order_net` 은 새 함수 `net`). 참조는 본문 토큰에서 `FROM`/`JOIN` 뒤 테이블과 `` `이름`( `` 형태의 함수 호출만 본다 — 별칭(`AS` 뒤)·컬럼 참조(`` `t`.`c` `` 의 c)·문자열·주석 속 같은 이름은 무관하다(`select 1 AS `chat_log`` 가 `chat_log` 의 `DROP PARTITION` 을 끌어오지 않는다). 토큰으로 나눌 수 없으면 `` `이름` `` 포함 여부로 본다(안전 쪽, 8회차 개정). FROM/JOIN 참조(`reads`)는 테이블·뷰 문장만, 함수 호출(`calls`)은 함수 문장만(이름은 `routineNameKey` 로 대소문자 무시 — SHOW CREATE VIEW 는 호출을 쓴 대소문자 그대로 낸다, 8.4 실측) 묶는다. 함수 `f()` 만 부르는 새 뷰 카드에 테이블 `f` 의 `DROP COLUMN` 을 넣지 않는다(골든 `card-function-table-same-name`, 10회차 개정). 참조의 스키마 한정자는 보존한다: SHOW CREATE VIEW 는 현재 스키마 한정자를 생략하고 다른 스키마만 한정하므로, 한정자가 BASE·TARGET 스키마 이름(`SchemaDiff.schemaNames`) 밖이면(`` `ext`.`t` ``, `` `ext`.`f`() ``) 로컬 객체로 묶지 않는다 — 뷰 정렬·카드 묶음·수동 확인 전파 모두 같다. 스키마 이름을 모르면(덤프에 `/* Database : … */` 없음, 옛 JSON) 한정자를 보지 않는다(안전 쪽, 골든 `view-external-schema`, 11회차 개정). 뷰 정렬(9단계)은 FROM/JOIN 참조로만 하고 같은 판정을 쓴다. 수동 확인 전파도 같은 구분으로 막힌 테이블·뷰는 FROM/JOIN 참조와, 파싱 실패 새 함수는 함수 호출과만 비교한다. 자기 자신(같은 종류·이름)만 뺀다 — 같은 이름의 함수 `v()` 를 부르는 뷰 `v` 카드는 함수 생성을 포함한다(골든 `card-function-view-same-name`, 9회차 개정)
- 이름 N 을 차지하는 문장(생성·교체·rename into): 같은 이름 N 의 다른 종류 객체 삭제(테이블↔뷰 교체 — `DROP TABLE x` + `CREATE VIEW x`, `DROP VIEW x` + `CREATE TABLE x`·`RENAME TABLE y TO x`)와 N 을 비우는 테이블 rename(`frees`). 빠지면 단독 실행 때 `'db.x' is not VIEW`·`already exists` 로 실패한다(골든 `table-to-view`·`view-to-table`·`view-drop-rename-into`, 8회차 개정). 이름 비우기는 같은 이름 공간끼리만 본다 — 테이블과 뷰는 이름 공간을 공유하고 함수·프로시저는 각자 별개라, 테이블 `p` 삭제 + 프로시저 `p` 추가의 프로시저 카드에 `DROP TABLE p` 를 넣지 않는다(무관한 테이블 삭제 = 데이터 손실, 골든 `card-table-proc-same-name`, 9회차 개정)

`test:mysql` 은 골든 시나리오마다 모든 카드 묶음을 새 BASE DB 에 단독 적용해 오류가 없는지도 확인한다. 단독 적용 뒤에는 카드에 문장이 든 객체의 정의(SHOW CREATE)가 TARGET 과 같은지도 본다 — 카드에 수동 확인·안내 주석 문장이 있는 객체(부분 적용이 의도된 객체), 삭제되는 객체, `manual.json` 테이블은 뺀다(11회차 개정). 수동 확인 시나리오는 `manual.json`(이름순 테이블 목록, 또는 뷰·루틴까지 적는 `{ tables, views, routines }` — routines 는 `종류 이름`, 12회차 개정)을 두어, 적용 뒤 그 객체만 TARGET 과 다르고 테이블은 BASE 그대로(반쯤 적용되지 않음)인지 확인한다(8회차 개정).

**문장 순서** (FK·뷰 의존성 때문에 이 순서를 고정한다)

1. 삭제·변경되는 FK를 `ALTER TABLE … DROP FOREIGN KEY`. FK 가 자동으로 만든 인덱스는 같은 컬럼에 이름 있는 FK 를 다시 추가하면 그 FK 이름으로 바뀌므로(SHOW CREATE 로는 직접 만든 인덱스와 구별할 수 없다), FK 를 다시 추가하는 테이블은 삭제하는 FK 의 컬럼으로 시작하는 BASE 인덱스(5단계에서 바꾸지 않는 INDEX/UNIQUE)를 같은 문장에서 `RENAME INDEX x TO x` 로 고정하고 notes 로 알린다(2026-10-11 3회차 개정). FK 정의가 같아도 FK 의 로컬 컬럼이나 참조 컬럼의 타입·문자셋·콜레이션이 바뀌면(`int→bigint` 를 부모·자식 함께) 그 FK 를 `modify`(fields `columnType`)로 보고 여기서 삭제, 8단계에서 다시 추가한다 — `MODIFY` 만 하면 `FOREIGN_KEY_CHECKS=0` 이어도 error 3780 이다(notes 로 사유 안내, 골든 `fk-type-widen`, 5회차 개정). 컬럼이 테이블 기본 문자셋을 상속하면 컬럼 diff 가 없어도 테이블 `DEFAULT CHARSET`·`COLLATE` 변경으로 실효 문자셋·콜레이션이 바뀌므로 이 '실효 값' 변경으로도 판정한다 — 부모·자식을 `latin1→utf8mb4` 로 `CONVERT TO CHARACTER SET` 하면 기본 FK 검사에서 error 3780 이다(골든 `fk-charset-convert`, 값 보존 확인, 6회차 개정)
2. 삭제되는 뷰를 `DROP VIEW`, 삭제·변경되는 루틴을 `DROP FUNCTION|PROCEDURE IF EXISTS`
3. `RENAME TABLE a TO b` (매핑된 것만). 이름이 얽힌 rename(한 rename 의 새 이름이 다른 rename 의 옛 이름)은 한 문장으로 묶는다. MySQL 은 절을 앞에서부터 원자적으로 적용하므로 비는 이름부터 옮기고(`RENAME TABLE log TO log_2025, log_new TO log`), 순환(맞바꾸기)은 겹치지 않는 임시 이름 `__tdm_tmp_n` 을 거친다(`RENAME TABLE a TO __tdm_tmp_1, b TO a, __tdm_tmp_1 TO b`). 임시 이름은 BASE·TARGET 의 모든 테이블·뷰 이름(`SchemaDiff.objectNames`)과 겹치지 않게 고른다(2026-10-11 2회차 개정).
4. 새 테이블을 `CREATE TABLE`. **FK를 뺀 정의**로 만들고 FK는 8단계에서 추가한다(테이블 간 생성 순서 문제 회피).
5. 변경 테이블마다 `ALTER TABLE` 문 **하나**. 절 순서는 다음과 같다.
   - `DROP CHECK` / `DROP INDEX`(PK면 `DROP PRIMARY KEY`), `DROP COLUMN`. 같은 이름으로 들어오는 rename(x→y, 기존 y 삭제)은 `DROP COLUMN y, RENAME COLUMN x TO y` 순서로 낸다
   - `RENAME COLUMN`(이름만 바뀐 경우), 이름과 정의가 함께 바뀌면 `CHANGE COLUMN old new <정의>`. 한 ALTER 안의 RENAME/CHANGE 는 동시에 적용되므로(MySQL 8.0+) 컬럼 맞바꾸기·연쇄도 임시 이름 없이 그대로 낸다(`RENAME COLUMN a TO b, RENAME COLUMN b TO a`)
   - `MODIFY COLUMN <전체 정의> [FIRST|AFTER x]` (속성 변경, 위치 변경)
   - `ADD COLUMN <정의> [FIRST|AFTER x]`
   - `DROP COLUMN`
   - `ADD PRIMARY KEY` / `ADD [UNIQUE|FULLTEXT|SPATIAL] INDEX`, 인덱스가 변경되면 DROP 후 ADD
   - `RENAME INDEX a TO b`
   - `ALTER INDEX x [IN]VISIBLE` (가시성만 바뀐 경우)
   - `ADD CONSTRAINT … CHECK`
   - 테이블 옵션: `ENGINE=`, `DEFAULT CHARSET= COLLATE=`, `ROW_FORMAT=`, `COMMENT=`
   - 테이블 기본 문자셋·콜레이션이 바뀌면 손실 없는 변환일 때만 이 ALTER **앞에** `ALTER TABLE … CONVERT TO CHARACTER SET cs COLLATE coll` 문장을 따로 둔다(같은 ALTER 안에서는 CONVERT가 컬럼별 문자셋 지정을 덮어쓴다). 손실 없는 변환은 모든 문자열 컬럼이 TARGET에서 테이블 기본값을 상속하고, 테이블과 각 컬럼의 문자셋 변화가 같은 문자셋(콜레이션만 변경)·ascii에서·latin1/ascii/utf8mb3에서 utf8mb4로 중 하나인 경우다. 이때 BASE에서 명시했던 컬럼과 CONVERT가 넓힌 TEXT 계열 컬럼을 이 ALTER에서 `MODIFY`로 다시 정의하고, DEFAULT CHARSET/COLLATE 옵션 절은 생략한다. 본 ALTER가 수동 확인 문장이면 CONVERT도 수동 확인 문장이 된다 행 저장 형식 옵션(`ROW_FORMAT`·`KEY_BLOCK_SIZE`)이 함께 바뀌면 본 ALTER 가 아니라 CONVERT 문장에 `, ROW_FORMAT=…` 로 넣는다 — 인덱스 키 길이 한도(COMPACT 767바이트)를 정하므로 따로 실행하면 `COMPACT`/latin1 → `DYNAMIC`/utf8mb4 의 UNIQUE varchar(255) 는 CONVERT 먼저 error 3886, 반대 방향은 ROW_FORMAT 먼저 error 1071 이다(같은 ALTER 는 두 방향 모두 성공, 8.0/8.4 실측, 골든 `row-format-convert`·`row-format-convert-reverse`, 7회차 개정). CONVERT 직후 키 길이 판정(9회차 일반화, `convert-keys.ts`): CONVERT 는 모든 문자 컬럼을 새 문자셋으로 바꾸므로 BASE B-tree 인덱스마다 키 바이트(문자 컬럼은 prefix 또는 문자 길이 × 새 문자셋 maxlen, 이진 컬럼은 바이트 그대로, 식 키 파트·숫자 등은 0)를 계산해 한도를 넘는지 본다. 한도는 TARGET 행 저장 형식으로 정한다 — ROW_FORMAT 변경은 CONVERT 와 같은 ALTER 에 들어가기 때문이다(DYNAMIC→COMPACT + CONVERT 도 767). 8.4 실측 한도: 키 파트 하나는 DYNAMIC/COMPRESSED 3072바이트·COMPACT/REDUNDANT 767바이트, 인덱스 전체 3072바이트. 넘는 인덱스가 있으면 CONVERT 만 먼저 실행할 때 error 1071 이므로 본 ALTER 를 CONVERT 와 한 ALTER 로 합친다: 삭제(CHECK·인덱스·컬럼) → `CONVERT TO …`(·행 저장 형식) → 컬럼 추가·변경 → 인덱스 추가 → CHECK → 옵션. CONVERT 가 넓힌 TEXT 계열 컬럼만 뒤 ALTER 에서 되돌린다(같은 ALTER 의 `MODIFY body text` 도 mediumtext 로 넓어진다, 8.4 실측). 넓힌 TEXT 컬럼이 rename 되면 본 ALTER 에 `RENAME COLUMN old TO new` 를 남기고 타입 되돌리기만 뒤 ALTER 의 `MODIFY COLUMN new …` 로 한다 — 이름까지 뒤로 미루면 같은 ALTER 의 `ADD INDEX ix_content(content(100))` 가 error 1072 로 실패한다(8.4 실측, 골든 `convert-text-rename-index`, 10회차 개정). TARGET 문자열 컬럼은 모두 테이블 기본값을 상속하므로(CONVERT 조건) 같은 ALTER 의 컬럼 정의를 CONVERT 가 덮어써도 결과가 같다. 8.4 실측 — `DROP INDEX, CONVERT, MODIFY … NOT NULL, ADD INDEX ix(title(191))`(골든 `convert-index-notnull`), `CONVERT, MODIFY … varchar(700)`(인덱스 그대로 컬럼 축소, `convert-column-shrink`), `DROP INDEX, CONVERT, ADD COLUMN, ADD INDEX`(새 컬럼 + 그 인덱스, `convert-index-new-column`), 넓힌 TEXT prefix 인덱스 + 명시 문자셋 컬럼 축소(`convert-text-index`), 기존 `convert-index-prefix` 출력은 그대로다. 합쳐야 하는 컬럼 변경이 파티션 함수 컬럼을 바꾸거나(검증하지 않은 조합), 합친 뒤 TARGET 정의도 한도를 넘는 것으로 계산되면(판정 불가) 두 ALTER 를 수동 확인으로 돌리고 본 ALTER 수동 확인처럼 전파한다. 넘는 인덱스가 없으면 지금처럼 CONVERT 를 따로 먼저 둔다(인덱스 변경도 본 ALTER 에 남긴다 — 8회차의 '바뀌지 않는 BASE 컬럼만 쓰는 인덱스 변경을 CONVERT 로 옮기기' 규칙은 이 판정으로 대체).
   - 그 밖에는 CONVERT를 쓰지 않는다. 이 ALTER에 `DEFAULT CHARSET=…`(·`COLLATE=…`) 옵션 절과, 실제 문자셋·콜레이션이 바뀌는 문자열 컬럼의 `MODIFY`를 넣는다(같은 ALTER의 MODIFY는 새 테이블 기본값을 상속한다). 문자셋이 좁아지는 컬럼이 있으면 문장 notes에 `[데이터 확인]` 안내를 단다.
   - 테이블 콜레이션과 같은 `COLLATE`만 붙은 컬럼은 상속한 값이므로 `COLLATE`를 빼고 출력한다(명시하면 `SHOW CREATE` 출력이 달라진다).
6. 파티션 변경은 테이블별로 별도 `ALTER TABLE` 하나로 처리한다(다른 변경과 섞지 않는다). 예외: 5단계 ALTER 가 BASE 파티션 식이 쓰는 컬럼을 rename·삭제하면(`chat_history.create_at → created_at`) 따로 실행할 때 error 3855 이므로, 전체 재정의(`PARTITION BY …`)·`REMOVE PARTITIONING` 을 그 ALTER 끝에 쉼표 없이 붙여 한 문장으로 낸다(MySQL 8.0/8.4 실측, notes 로 안내, 골든 `partition-key-rename`, 5회차 개정). `RANGE COLUMNS(d)` 처럼 따옴표 없는 이름도 lexer 토큰으로 찾는다.
   - 타입·표현식이 같고 **RANGE/LIST 파티션이 끝에 추가만 됨**: `ADD PARTITION (…)`. 월별 파티션 운영에서 가장 흔한 경우다.
   - 같은 조건에서 파티션이 **삭제됨**: RANGE 맨 앞(보관 기간 정리)이면 `DROP PARTITION p1, p2` 에 `[데이터 확인]` notes. RANGE 중간 삭제는 다음 파티션과 합쳐 `REORGANIZE PARTITION p2, p3 INTO (p3 …)` 로 지운 구간의 행을 보존한다. 뒤쪽(다음 파티션 없음) 삭제는 `DROP PARTITION` 에 `[데이터 확인]` notes 를 단다(2026-10-11 개정)
   - LIST: 사라진 파티션의 값이 TARGET 어디에도 없을 때만 `DROP PARTITION` + `[데이터 확인]`(위치 무관, 첫 파티션 포함). 값이 TARGET 의 다른 파티션에 남으면(병합 `p1 IN(1), p2 IN(2)` → `p2 IN(1,2)`) 연속 구간을 `REORGANIZE PARTITION p1, p2 INTO (…)` 로 묶는다. MySQL 은 LIST REORGANIZE 에서 새 파티션에 없는 값의 행을 오류 없이 지우므로, 그런 값이 있으면 `[데이터 확인] 값 …` notes 를 단다(2026-10-11 2회차 개정)
   - 같은 조건에서 중간 파티션의 경계·구성이 바뀜: `REORGANIZE PARTITION … INTO (…)`. 마지막 파티션 재구성은 범위를 늘릴 수만 있으므로(error 1520 ER_REORG_OUTSIDE_RANGE), 마지막 상한이 줄면(`MAXVALUE` → 유한, 30 → 15) SQL 을 주석 처리한 수동 확인 문장으로 낸다(2026-10-11 3회차 개정). 상한은 같은 종류끼리 튜플 사전식으로 비교한다: 정수, `MAXVALUE`(가장 큼), 따옴표 문자열(같은 꼴의 날짜·시각 또는 소문자+숫자·대문자+숫자 — 바이트 순서와 콜레이션 순서가 같다고 볼 수 있는 것만), 단조 함수 `TO_DAYS`·`TO_SECONDS`·`UNIX_TIMESTAMP('…')`(같은 함수끼리 인자 비교). 확대(`'2026-12-01' → '2027-01-01'`, 월별 정수 `202612 → 202702`)는 그대로 `REORGANIZE`, 축소와 비교할 수 없는 상한(종류·튜플 길이 차이, 대소문자 섞인 문자열, 그 밖의 식)은 새 상한이 MAXVALUE 가 아닌 한 수동 확인으로 낸다(4회차 개정, 5회차 보강 — 골든 `partition-date-bound`)
   - 파티션 COMMENT/ENGINE만 바뀜: DDL 없이 `-- 파티션 메타 변경` 주석
   - HASH/KEY 개수만 바뀜: `ADD PARTITION PARTITIONS n` / `COALESCE PARTITION n`. 이름 있는 HASH/KEY 파티션은 `DROP PARTITION` 이 없으므로 뒤쪽 감소는 `COALESCE PARTITION n`, 뒤쪽 증가는 `ADD PARTITION (PARTITION …)`, 그 밖(이름·정의 변경)은 `PARTITION BY …` 전체 재정의(2026-10-11 2회차 개정)
   - 타입·표현식이 바뀌거나 새로 파티셔닝: `PARTITION BY …` 전체 재정의
   - 파티셔닝 제거: `REMOVE PARTITIONING`
7. 삭제되는 테이블을 `DROP TABLE`
8. 추가·변경되는 FK를 `ALTER TABLE … ADD CONSTRAINT … FOREIGN KEY`
8-b. 추가·변경되는 루틴을 `CREATE FUNCTION|PROCEDURE`(DEFINER 없이 — 실행한 사용자가 DEFINER 가 된다는 notes). 뷰가 함수를 부를 수 있어 뷰 생성보다 앞에 둔다. 문장 하나에 `DELIMITER ;;` / `CREATE …;;` / `DELIMITER ;` 를 넣어 mysql 클라이언트에 그대로 붙여 넣을 수 있게 하고, `sqlMode` 를 알면 앞뒤에 `SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = '…';` / `SET SQL_MODE = @OLD_SQL_MODE;` 를 같은 문장에 넣는다(`delimited: true`). 파싱 실패 루틴은 수동 확인 주석. 특성 `COMMENT` 는 SHOW CREATE 가 SQL_MODE 와 무관하게 일반 escaping 으로 내므로(NO_BACKSLASH_ESCAPES 루틴도 저장값 `C:\new` 를 `'C:\\new'` 로 — 8.4 실측) 파서는 그 문자열을 일반 규칙으로 읽고, 화면용 `printRoutine` 도 일반 escaping 을 쓴다. 생성 문장은 그 SQL_MODE 로 실행되므로 NO_BACKSLASH_ESCAPES 면 `'` 만 `''` 로 두 배로 쓴다(`printRoutine(r, { executable: true })`, 골든 `routine-comment-nbe`, 8회차 개정).
9. 추가·변경되는 뷰를 `CREATE OR REPLACE [ALGORITHM=…] [SQL SECURITY …] VIEW … AS …`(DEFINER 없이 — 루틴과 같은 DEFINER notes). 뷰 본문이 쓰는 객체(`objectReferences` — `FROM`/`JOIN` 뒤 테이블·뷰와 함수 호출, 토큰으로 못 나누면 `` `이름` `` 포함)로 위상 정렬한다. 별칭 `AS `z`` 는 뷰 `z` 참조가 아니다(`a AS select 1 AS z` + `z AS … from a` 는 a 먼저, 골든 `view-order-alias`, 9회차 개정). 카드 묶음도 같은 값(`reads`)을 쓴다.

**특수 처리**

- 부재 기반 파괴 문장(15회차 원칙 전환, 13·14회차의 '불완전한 TARGET' 차단을 대체): TARGET 에 객체·컬럼·파티션·키가 없다는 이유로 나오는 문장 — `DROP TABLE`·`DROP VIEW`·`DROP FUNCTION|PROCEDURE`(삭제되는 테이블의 FK 해제 포함)·`DROP COLUMN`·`DROP PARTITION`·행이 지워지는 파티션 재구성(LIST 값이 사라지는 `REORGANIZE`)·`DROP INDEX`·`DROP PRIMARY KEY`·`DROP FOREIGN KEY`·`DROP CHECK`(17회차 3 개정: 잘린 MD 의 마지막 Index·Constraint 목록이 빠져 인덱스·FK 삭제가 실행되던 문제) — 은 `targetEvidence.level` 이 `complete`(양성 증거)일 때만 실행 문장으로 낸다. `incomplete`·`unknown` 이면 사유(`TARGET 이 완전한 덤프인지 확인할 수 없음: …`)와 함께 수동 확인으로 돌리고 문장에 `evidenceHold` 를 단다(요약 탭이 수를 센다). 막힌 테이블은 수동 확인 전파의 출발점이 되어, 그 테이블을 참조하는 FK·읽는 뷰도 함께 막힌다. 정의가 끊겼을 수 있는 객체(`targetEvidence.objects`, 테이블·뷰·루틴)의 문장도 모두 수동 확인이다. 판정은 `absenceDrops`(absence-drops.ts) 한 함수가 종류(테이블·뷰·함수·프로시저·컬럼·파티션·인덱스·PRIMARY KEY·FK·CHECK)별로 열거하고 가드는 그 목록만 본다. 정의가 바뀌어 DROP→ADD 로 교체하는 인덱스·FK·CHECK·PK(`op: 'modify'`)는 TARGET 에 있는 정의로 다시 만드므로 부재 기반이 아니다. 컬럼 추가·변경, 행을 지우지 않는 파티션 변경(ADD·COALESCE·범위를 유지하는 REORGANIZE·재정의)은 증거와 무관하게 실행한다. 업로드 검증(5.2)이 비스키마 파일을 먼저 거부하지만, 이미 저장된 버전·직접 만든 모델에 대한 심층 방어이기도 하다. `DROP COLUMN` 이 든 테이블은 같은 ALTER 의 `ADD`·`MODIFY` 까지 수동 확인이 된다 — `DROP COLUMN` 절만 따로 떼어 수동 확인으로 두고 나머지를 실행하는 분리는 하지 않는다(16회차 4 검토 결과 현행 유지): ALTER 의 `AFTER`·`FIRST` 위치는 컬럼이 지워진 최종 배치를 기준으로 계산하므로 지우지 않으면 TARGET 과 다른 순서가 되고, 지워질 컬럼을 담은 인덱스의 DROP/ADD·생성 컬럼 식·CHECK·파티션 키·FK(먼저 `DROP FOREIGN KEY` 가 필요)가 같은 ALTER 안에서 함께 바뀌어 남는 절만 실행하면 실패하거나(error 1072·3959 등) TARGET 과 다른 테이블이 된다. 이 의존을 절마다 안전하다고 보일 수 있을 때까지 테이블 단위로 막는다.
- 완전성 증거(15회차 개정, `completeness.ts`): 파서는 구조 사실만 모으고 증거 수준 판정은 `sqlEvidence`·`mdEvidence`·`targetEvidence` 한 모듈에서 한다. 결과는 `SchemaModel.evidence`(`complete`·`incomplete`·`unknown`)이고, 음성 증거가 있으면 `incomplete` 경고를 남긴다(`unknown` 의 `unverified` 경고는 업로드 때 서버가 붙인다).
  - SQL 허용 목록: 첫 단어가 `CREATE` 인 `CREATE TABLE·VIEW·FUNCTION·PROCEDURE`, `SET`(td-export 헤더·트레일러·루틴 SQL_MODE), `DELIMITER`(클라이언트 명령), 주석만 받는다. 그 밖의 문장(`SHOW CREATE TABLE a`·`SELECT`·`ALTER`·`INSERT`·`DROP`·`CREATE INDEX` 등)이 하나라도 있으면 `non-schema`(업로드 거부) — CREATE 토큰이 들어 있어도 첫 단어로 판정한다. td-export 는 `USE`·`DROP … IF EXISTS` 를 내지 않아 허용하지 않는다. `;` 가 빠져 `SET`·`CREATE` 뒤에 붙은 CREATE 는 parse-error 로 남긴다.
  - SQL 증거: (a) 비스키마 문장, 구분자 없이 끝난 마지막 문장(그 객체가 끊긴 객체), 문자열·주석 안에서 끝난 파일은 `incomplete`. (b) 헤더 SET(첫 CREATE 앞의 `SET @OLD_X = @@X` — 루틴마다의 `@OLD_ROUTINE_SQL_MODE` 제외)이 없으면 `unknown` — td-export 0.1.15 형식은 파일 끝을 확인할 수 없어 삭제 문장이 수동 확인이다. (c) 저장한 변수가 모두 복원되고, 헤더 변수 하나 이상을 마지막 CREATE 뒤의 트레일러(`SET X = @OLD_X`)가 되돌려야 하며, 아니면 `incomplete`. (d) 메타 주석(`/* Database : x */`)이 없으면 `unknown`. (a)~(d)를 모두 통과하면 `complete` (0.1.30+).
  - MD 증거: (a) 첫 줄 제목·`## Table List` 가 없거나, Table List 가 비었거나, 스키마 표(테이블은 Columns 표, 뷰는 Information 표 — 머리글·구분 줄·데이터 행 1개 이상)가 있는 섹션이 하나도 없으면 `non-schema`(업로드 거부, `## Changes` 만 든 MD 등). (b) Table List 앵커 중 섹션이 없는 객체, 스키마 표가 없는 섹션, 끝나지 않은 마지막 섹션이 있으면 `incomplete`. 마지막 섹션은 td-export 의 끝 줄(공백 한 칸 `' '`, 0.1.15–0.1.52 모두 `\n \n` 으로 끝난다)로 끝날 때만 끝난 것으로 본다. (c) 끝 줄 `' '` 은 없지만 마지막 내용 줄이 완결된 줄(머리글만큼 칸이 있는 표 행, 형식에 맞는 Index·FK 목록 항목, 코드 블록 닫기)이면 `unknown`(사유 `MD 끝 표식이 없음 — 편집기가 줄 끝 공백을 지웠다면 원본을 올려 주세요`) — 편집기가 줄 끝 공백을 지운 파일과 줄 경계에서 잘린 파일을 구별할 수 없어서다(16회차 1 개정, 15회차에는 `complete` 로 보아 줄 경계 잘림이 DROP COLUMN·DROP INDEX 실행 문장이 됐다). 실출력 MD 를 모든 줄 경계에서 자른 결과는 하나도 `complete` 가 아니다(결정적 회귀 테스트). (d) 그 밖은 `complete`. td-export 0.1.15–0.1.52 실출력 픽스처는 MD 는 모두, SQL 은 0.1.30+ 가 `complete`, 0.1.15 SQL 은 `unknown` 이다(회귀 테스트 `completeness.test.ts`).
  - 골든 시나리오의 `target.sql` 은 td-export 0.1.52 형식 헤더·트레일러를 단 완전한 덤프다(15회차 — 손으로 쓴 SQL 에 증거 주입 플래그를 쓰지 않는다). 생성 DDL(`expected.sql`)은 바뀌지 않았다.

- 순서로 풀 수 없는 rename(`이름 충돌` 로 적용되지 않은 매핑)이나 매핑 충돌(`매핑 충돌` — 다대일·일대다, 17회차 2: 컬럼은 그 TARGET 테이블, 테이블은 관련된 옛·새 이름 테이블 모두 — `a→c`·`b→c` 면 `a`·`b` 의 DROP 과 `c` 의 CREATE)이 있으면 관련 테이블의 모든 문장(FK 삭제·추가, 테이블 rename·생성·삭제, ALTER, 파티션)을 수동 확인 문장으로 바꾼다. 관련 테이블이 얽힌 rename 묶음(맞바꾸기·연쇄)에 들면 묶음의 모든 테이블로, 그 테이블들을 참조하는 FK 를 바꾸는 테이블로도 넓힌다(묶음 RENAME 이 실행되지 않으면 다른 문장이 엉뚱한 테이블의 데이터를 바꾼다, 2026-10-11 3회차 개정). 넓히기는 더 이상 늘지 않을 때까지(고정점) 반복하고(FK 로 번진 테이블이 다시 다른 묶음에 들 수 있다), 막힌 테이블·뷰를 본문에서 읽는 뷰의 삭제·생성도 수동 확인으로 바꾼다. 출발점에는 `manualTables`(FK 보정명 충돌, 아래 재사용 컬럼명 의존성)도 들어간다(4회차 개정). 새로 만드는(add) 테이블도 8단계에서 FK 를 추가하므로, 그 FK 가 막힌 테이블을 참조하면 그 새 테이블의 문장도 막는다. 뷰가 읽는 객체는 본문 토큰에서 `FROM`/`JOIN` 뒤 식별자(`schema`.`table` 은 table — 다른 스키마 한정이면 로컬 객체가 아니다, 11회차 개정)로 판정해 컬럼 별칭·문자열 속 이름에 걸리지 않게 한다(토큰으로 나눌 수 없으면 `` `이름` `` 포함 여부, 5회차 개정). 본 ALTER 가 수동 확인인 테이블(파싱 실패, 생성식 미상, VIRTUAL↔STORED·일반↔VIRTUAL — 그 CONVERT TO 포함)은 그 테이블의 모든 문장(FK 해제·재추가, rename, 파티션 등)을 막는다 — 차단 단위는 "테이블의 모든 문장 + 그 FK 쌍" 이다. 본 ALTER 만 빼고 FK 해제·재추가를 실행하면, 막힌 ALTER 가 만들 컬럼(`pid`→`new_pid`)을 쓰는 FK 재추가가 error 1072 로 실패해 FK 가 사라진다(8.4 실측, 골든 `fk-alter-blocked`, 11회차 개정 — 6회차의 '그 테이블의 다른 문장은 그대로 둔다'를 대체). 그 테이블(옛·새 이름)을 참조하는 바뀌는·새 FK 의 테이블, 그 테이블을 읽는 바뀌는 뷰, 그 테이블이 든 rename 묶음·fk-retype 묶음도 위 고정점 전파로 막는다. 사유는 묶음 사유(fk-retype 등)가 먼저 붙으면 그것을 쓴다(골든 `fk-retype-generated` 출력 그대로). 문자셋 축소는 데이터 확인 안내(notes)일 뿐 수동 확인이 아니므로 시드가 아니다. 막힌 테이블(본 ALTER 가 막힌 테이블 포함)이 fk-retype 묶음(`depends`)에 들면 묶음의 모든 테이블 문장(FK 해제·부모/자식 MODIFY·FK 재추가)을 수동 확인으로 돌린다 — 자식 생성 컬럼 VIRTUAL→STORED 로 자식 ALTER 만 막히면 부모 MODIFY 뒤 FK 재추가가 error 3780 으로 실패해 FK 가 사라진다(8.4 실측, 골든 `fk-retype-generated`, 8회차 개정).
- 삭제되는 컬럼 이름을 겹침 허용 rename 이 다시 쓸 때(`DROP COLUMN y, RENAME COLUMN x TO y`), BASE 에서 그 컬럼을 식 인덱스(`((abs(y)))`)·생성 컬럼 식이 쓰거나 다른(자기 포함) 테이블 FK 가 참조하면 그 테이블과, 바뀌는 자식 테이블의 문장을 수동 확인으로 돌린다(생성 DDL 이 실패하거나 새 컬럼을 가리키게 된다. 식은 따옴표 식별자 토큰으로 비교해 문자열 속 `` `이름` `` 은 세지 않는다 — 5회차 개정). 일반 인덱스·FK 컬럼·CHECK 는 다시 만들어 골든 `remove-rename-column-index` 로 검증되었으므로 막지 않는다(4회차 개정).
- FK 표준 키 검사(9회차 일반화): MySQL 8.4 기본값 `restrict_fk_on_non_standard_key=ON` 에서는 부모에 참조 컬럼과 같은 컬럼·순서의 전체 길이 PRIMARY/UNIQUE(표준 키)가 없으면 FK 추가가 error 6125 로, 그런 FK 가 쓰는 부모 인덱스 삭제가 error 1553 으로 실패한다(8.0 은 둘 다 실행된다, 8.4 실측). TARGET 에 존재할 모든 FK(유지·재생성·신규, 자기 참조 포함) 중 TARGET 부모에 표준 키가 없는 것을, 생성 DDL 이 그 FK 를 추가(새 테이블·새·바뀐·fk-retype 재생성 FK)하거나 부모의 참조 컬럼이 든 인덱스를 바꾸면 자식(바뀌는 경우)과 부모(바뀌는 경우)를 `manualTables` 에 넣어 문장 전체를 수동 확인으로 묶는다. 사유에 '8.4 에서 실패, 8.0 은 실행 가능' 을 적는다. 부모 UNIQUE 를 일반 인덱스로 바꾸면서 자식 FK 를 `ON DELETE CASCADE` 로 바꾸면 FK 해제 → UNIQUE 제거 → FK 재추가가 8.4 에서 error 6125 로 FK 를 잃으므로 둘 다 막는다(골든 `fk-unique-replace`·`fk-unique-replace-cascade`). 표준 키가 TARGET 에 있으면(같은 키 재생성, 이름만 다른 키) 막지 않고, 비표준 FK 라도 어떤 문장도 건드리지 않으면(부모의 무관한 인덱스 추가 등) 막지 않는다. MD 인덱스는 종류(Normal)·키 파트 상세를 모를 수 있어 컬럼이 같으면 표준 키일 수 있다고 본다.
- 비결정 DEFAULT 식 ADD COLUMN(14회차 개정): 기존 테이블에 비결정 함수(`uuid`·`uuid_short`·`rand`·`random_bytes`·`sysdate`·`user`·`current_user`·`session_user`·`system_user`)가 든 DEFAULT 식 컬럼을 추가하는 ALTER 는 binlog 가 켜진 서버(8.4 기본 ROW 포맷 포함)에서 error 1674 로 실패한다(8.4 실측 — `now()`·`curdate()`·`connection_id()`·`database()` 는 성공, `MODIFY`·`ALTER COLUMN … SET DEFAULT`·새 테이블 `CREATE` 는 해당 없음). 그 테이블 문장을 사유와 함께 수동 확인으로 돌린다(골든 `add-column-nondeterministic-default`)
- 생성 컬럼의 VIRTUAL↔STORED 변경과 일반 컬럼↔VIRTUAL 생성 컬럼 전환은 `MODIFY` 로 할 수 없어(MySQL error 3106) 그 ALTER 를 수동 확인 문장으로 낸다. 일반 컬럼↔STORED 생성 컬럼 전환은 `MODIFY` 로 되므로(8.0/8.4 실측, STORED→일반은 저장된 값이 남는다) 그대로 낸다(골든 `generated-stored-convert`, 5회차 개정).
- `parseError`가 있는 객체는 출처 형식(SQL·MD)과 무관하게 DDL 대신 `-- [수동 확인 필요] <객체>: 파싱 불가` 주석 문장(`comment: true`)을 만든다. SQL 출처 새 테이블은 원문 CREATE 를 주석으로 덧붙인다(원문 그대로 실행 가능해 보여도 검증하지 못한 문장이다, 9회차 개정). 생성 문장을 실행하지 않는 객체(파싱 실패 새 함수·TARGET 뷰, 그리고 이유와 무관하게 CREATE 가 수동 확인 주석인 새 테이블 — SQL·MD 파싱 실패, MD 생성식 미상 등. 실제로 만든 문장으로 판정한다, 10회차 개정)는 전파 시드가 된다. 바뀌는 FK 가 그런 테이블을 새로 참조하면(`c.fk` 를 p→g 로) 그 테이블의 FK DROP/ADD 쌍을 함께 막아 FK 를 잃지 않는다(10회차 개정) — 새 테이블은 위 고정점 전파(참조하는 FK 의 테이블, 읽는 뷰)로, 새 루틴·뷰는 그 이름을 본문에서 쓰는(`FROM`/`JOIN` 또는 함수 호출) 뷰를 막는다(골든 `parse-error-new-table`, 9회차 개정).
- partial 출처가 있으면 출력 맨 위에 `-- [MD 기반] 일부 속성(…)은 비교하지 않았습니다` 주석을 단다. 웹의 문장 블록 복사·객체 카드 복사도 `renderDdl(문장들, diff.partial)` 로 같은 안내를 맨 앞에 붙인다(11회차 개정). 실행 문장에 컬럼 rename(`RENAME COLUMN`·`CHANGE COLUMN`)이 있으면 `-- [MD 기반] MD 출처는 CHECK 를 알 수 없어, 실제 DB 에 CHECK 가 있으면 그 컬럼의 RENAME·CHANGE COLUMN 이 오류 3959 로 실패할 수 있습니다` 한 줄을 덧붙인다(4회차 개정).
- partial(MD) TARGET으로 문장을 만들 때
  - 변경·rename·위치 변경 컬럼과 재생성 인덱스의 `unknown` 속성은 짝지어진 BASE 객체 값으로 채운다(새 객체). 예: MD에서 타입만 바뀐 컬럼의 문자셋·기본값, 생성 컬럼 표현식, `[Normal]` 인덱스의 실제 종류(계열이 다르면, 예: BASE FULLTEXT → TARGET `[Normal]`, 채우지 않고 INDEX로 만들며 종류 미확인 안내를 단다).
  - 채우지 못한 속성은 그 문장의 `notes`에 `[MD 기반 미확인] 컬럼 \`c\`: default, charset, collation` 형식으로 적는다. 타입에 해당하지 않는 속성(정수 컬럼의 charset 등)은 적지 않는다.
  - 생성 컬럼 표현식을 채울 수 없으면(새 테이블·새 컬럼, BASE가 생성 컬럼이 아님) 잘못된 SQL 대신, 표현식 자리에 `/* 표현식 미상 */`을 넣은 SQL을 주석 처리한 수동 확인 문장(`comment: true`)을 만든다.
- 식별자는 모두 백틱으로 인용하고 내부 백틱은 이중화한다.
- 주석 줄 안전화(10회차 개정): 백틱 식별자는 줄바꿈을 담을 수 있어(`` `a\nDROP TABLE x;` ``) 이름을 주석 줄에 그대로 넣으면 주석이 끝나고 다음 줄이 실행문이 된다(주입, 8.4 실측). 주석 줄에 들어가는 모든 문자열(머리 주석의 객체 이름, `notes`, 수동 확인 사유, 주석 처리한 SQL)은 `comment-text` 의 `commentLine`/`commentLines` 하나로 만들고, 줄바꿈·CR·그 밖의 제어 문자(탭 제외)를 `\n`·`\r`·`\xHH` 로 이스케이프한다. 주석 처리한 SQL 은 줄마다 `-- ` 를 붙이고 줄 안의 제어 문자만 이스케이프한다. 블록 주석(`/* */`)은 쓰지 않으므로 이름 속 `*/` 는 무해하다. 웹 화면도 같은 함수(`statementHeader`·`commentLine`)로 머리·notes 를 보여 준다. 퍼즈 테스트(`comment-safety`: 개행·CR·`*/`·`;`·백틱·`DELIMITER`·`--`·`#`·NUL 을 담은 이름)가 주석 부분의 토큰 0개·모든 줄 `-- ` 시작·실행 문장의 단일 문장 유지를 확인하고, `test:mysql` 은 시나리오마다 주석 부분 뒤에 `SELECT 1` 을 붙여 서버가 결과 하나만 내는지 본다(골든 `comment-injection-names` — 그런 이름의 테이블·컬럼·인덱스·뷰·함수를 8.4 에서 만들어 SHOW CREATE 한 덤프, mysql 클라이언트로 전체 DDL 적용 뒤 `precious` 유지 확인).
- 입력 값 주입 방지(11회차 개정): MD 셀·줄과 SQL 덤프의 값 중 실행 DDL 에 따옴표 없이 들어가는 것은 두 겹으로 막는다(8.4 실측 — MD Type `int); DROP TABLE p; -- `, Engine·Collate, FK ON DELETE/UPDATE, Extra 의 `on update …`, 표현식 Default, 인덱스 함수식, 뷰 SQL 펜스, SQL 덤프의 인용된 컬럼 `CHARACTER SET 'x; DROP …'` 가 모두 경고 없이 독립 실행문이 됐다).
  - (a) 파싱 단계 화이트리스트(`sql-safety.ts`): 데이터 타입은 lexer 토큰으로 `이름 [(숫자 목록 | 문자열 목록)] [수식 단어 …]` 만(`assertDataType`), 엔진·문자셋·콜레이션·행 형식·`USING` 은 `^\w+$`(`assertWord`), FK 동작은 `REF_ACTIONS`(RESTRICT·CASCADE·SET NULL·SET DEFAULT·NO ACTION), ON UPDATE 는 `^current_timestamp(\(\d*\))?$`(대소문자 무시), 식(Default·인덱스·생성 컬럼·CHECK)과 뷰 본문·컬럼 목록은 토큰으로 나눠 `;`·주석·괄호 불균형·`DELIMITER`·백슬래시 명령(`\g` 등)이 있으면 거부한다(`assertExpression`, SQL 덤프 뷰 본문은 주석만 허용 — SHOW CREATE 출력이 아니어도 문장 경계를 바꾸지 않는다). 뷰 ALGORITHM·SQL SECURITY 는 정해진 값만. SQL 덤프 테이블 옵션 값은 식별자형(ENGINE·CHARSET·COLLATE·ROW_FORMAT 등)이면 `^\w+$`, 문자열이면 `quoteString` 으로 다시 인용, 백틱 이름이면 `quoteIdent`, 그 밖은 식 규칙. 맞지 않으면 그 객체를 parse-error(경고 `parse-error`)로 남기고 생성 문장은 수동 확인 주석이 된다. 이름은 `quoteIdent`, COMMENT 는 `quoteString` 으로 이미 인용한다.
  - (b) 최종 단일 문장 검사(`statement-check.ts`, 출처 무관): `guardStatements` 의 처음과 마지막에 `comment: false` 인 각 문장을 검사해, 일반 문장은 `sql + ';'` 의 `;` 가 하나뿐이고 마지막 토큰이며(줄 주석이 가리면 안 된다) 토큰 밖에 공백·닫힌 블록 주석·버전 주석 표식 말고는 없고, 백슬래시 명령·줄 맨 앞 `DELIMITER`·토큰 밖 제어 문자가 없어야 한다. 루틴(`delimited`)은 mysql 클라이언트처럼 DELIMITER·SQL_MODE 를 따라 나눴을 때 `[SET SQL_MODE] / CREATE … / [SET 복원]` 그대로여야 한다(본문 주석은 허용). 아니면 `[수동 확인 필요] <객체>: 생성 문장이 한 문장이 아님(입력 값 확인 필요)` 주석 문장으로 바꾸고, 처음 검사에서 걸린 테이블·뷰·함수는 생성이 막힌 객체처럼 전파 시드가 된다(그 테이블을 참조하는 FK, 읽는 뷰도 막는다).
  - (c) mysql 클라이언트 경계 일치(12회차 개정): 생성 스크립트를 `mysql db < out.sql`(기본·`--force`)로 흘려 넣을 때 실행 문장 경계가 우리 판정·mysql 클라이언트(add_line 상태기계)·서버에서 같아야 한다(8.4 실측).
    - 4모드 판정: 대상 세션의 `NO_BACKSLASH_ESCAPES` 유무와 버전 주석(`/*!NNNNN …*/`)을 실행하는 서버·건너뛰는 서버의 네 조합 모두에서 한 문장일 때만 실행 문장이다(`'x\';DROP …'`, `/*!99999 ' */`). 루틴은 머리 `SET SQL_MODE` 가 서버가 받는 이름뿐일 때만 그 모드로, 아니면 두 모드로 본다.
    - 평평한 주석(`comment-scan.ts`): 블록 주석·hint·건너뛰는 버전 주석 안에 `/*` 가 없고, 버전 주석이 겹치지 않고, hint(`/*+ … */`) 안에 백슬래시·delimiter 가 없어야 한다 — 클라이언트는 주석 안 `/*!` 에서 조건 주석 플래그를 켜 첫 `*/` 로 주석을 닫지 않고, hint 안의 `\!`·`\g` 를 실행한다. SQL 덤프 뷰 본문(`assertExpression` allowComments)도 같은 규칙이다. 안내 주석 줄(`commentLine`)은 `*/`·`/*` 를 `*\/`·`/\*` 로 무력화한다(주석 처리한 SQL 본문 `commentLines` 는 DBA 가 벗겨 실행할 수 있게 그대로 둔다).
    - 루틴 본문(`routine-body.ts`): 특성 뒤 본문이 서버 기준으로도 문장 하나(`BEGIN … END` 복합문 하나 또는 `;` 없는 단일 문장)여야 한다 — `END; DROP TABLE x` 는 CREATE 뒤에 DROP 을 실행한다. 판단할 수 없는 모양(식별자 begin/end 등)은 수동 확인. 래핑 구분자 `;;` 가 본문 토큰(문자열·주석 밖)으로 나오면 수동 확인.
    - 삭제·재생성 쌍(`replace-pairs.ts`): 같은 이름 객체의 DROP→CREATE(바뀌는 루틴, 테이블↔뷰 교체, 뷰 자리로 들어오는 테이블 rename)는 한쪽이 수동 확인이면 다른 쪽도 수동 확인이다. `guardStatements` 가 더 늘지 않을 때까지(고정점) 다시 넓힌다.
    - 보수적 이름 규칙(심층 방어): 문장 안의 모든 백틱 식별자(테이블·컬럼·인덱스·제약·뷰·루틴·파티션 이름)에 제어 문자(줄바꿈 포함 — 줄 맨 앞 `delimiter` 도 막힌다)·`;`(래핑 구분자 `;;` 포함)·`\`·`/*`·`*/`·`#`·`--` 가 있으면, 인용으로 한 문장이 되더라도 `[수동 확인 필요] <객체>: 이름에 실행 문장으로 내보내지 않는 글자(제어 문자·세미콜론·백슬래시·주석 표식)가 있음 — 이름을 확인한 뒤 직접 실행하세요` 로 돌린다(한 문장 검사를 통과한 문장에만 이 사유를 단다). 처음 검사에서 걸리면 위 전파 시드·삭제·재생성 쌍 고정점으로 의존 문장도 막는다. 골든 `comment-injection-names` 는 이 규칙으로 이름 주입 객체가 모두 수동 확인이 되고, `manual.json` 은 `{ tables, views, routines }` 형식으로 그 객체들을 적는다.
    - NBE 세션 안내(13회차 개정): 실행 문장이 한 문장이어도 문자열 리터럴의 백슬래시 이스케이프(`COMMENT 'C:\\temp'`, `DEFAULT 'a\nb'`, 뷰 본문 문자열)는 `NO_BACKSLASH_ESCAPES` 세션에서 글자 그대로 읽혀 값이 오류 없이 달라진다(8.4 실측). 그런 리터럴이 있는 실행 문장(머리에서 SQL_MODE 를 고정하는 루틴 문장 제외)에 `[NBE 세션 주의] …` 안내(notes)를 붙인다. SQL_MODE 고정 SET 으로 감싸지 않은 이유: 테이블·뷰 문장이 여러 문장이 되어 단일 문장 검사·클라이언트 경계 판정·카드 묶음을 모두 바꿔야 하고, 대상 세션의 다른 모드(STRICT 등)를 모르는 채 고정할 수 없다. 기존 골든은 `column-literal-binary` 한 개만 안내 한 줄이 늘었다. `test:mysql` 은 같은 스크립트를 기본·NBE 세션에 적용해 기본 세션 값만 TARGET 과 같음을 확인한다
    - 테스트: `client-boundary.test`(위 규칙별 고정 사례), `test:mysql` 의 실행 문장 경계 고정 사례(`BOUNDARY_CASES` 10개)를 기본·NO_BACKSLASH_ESCAPES 세션 × `--force` 유무로 mysql 클라이언트에 적용해 `precious` 가 남는지, `--force` 로 끝까지 보낸 실행 문장 수(`--verbose` 가 찍는 문장 중 주석뿐이 아닌 것 — 클라이언트는 주석 줄도 서버로 보내므로 `Questions` 상태값으로는 세지 않는다)가 우리 판정 수와 같은지 본다.
  - lexer 의 `--` 줄 주석은 MySQL 서버 규칙대로 뒤에 공백·탭·개행·제어 문자가 오거나 입력이 끝나면 주석이다(`--\t`, 줄 끝 `--`; `1--1` 은 아니다). mysql 클라이언트는 제어 문자 뒤를 주석으로 보지 않아 (b) 가 토큰 밖 제어 문자를 따로 거부한다.
  - 테스트: 지점별 주입 픽스처(`injection.test`, 모두 parse-error 또는 수동 확인·실행 문장에 DROP 없음), 값 주입 퍼즈(`comment-safety`: MD·SQL 값 칸마다 `;`·주석·`DELIMITER`·`\g`·따옴표·제어 문자 — 모든 실행 문장 단일성), `test:mysql` 은 주입 MD·SQL 의 렌더 DDL 을 mysql 클라이언트로 `--force` 적용해도 sentinel `precious` 가 남는지 본다.
- 출력 형식(`renderDdl`): 문장마다 `-- [+|-|~|>] TABLE name` 머리 주석, `notes` 줄, SQL(`comment`·`delimited`가 아니면 끝에 `;`) 순서로 쓰고 문장 사이에 빈 줄 하나를 둔다.

## 5. 서버 (`apps/server`)

### 5.1 SQLite 스키마

현재 스키마는 마이그레이션 003(스키마 v3, `apps/server/src/db/migrations/003_schema_v3.sql`)이 만들고 004 가 `objects.kind` 를 넓힌다. 001(초기)·002(DMS 매핑)는 이력으로 남아 있고, 003 이 테이블을 다시 만든다. 요점만 적는다(전체 DDL 은 003 파일 참고).

| 테이블 | 핵심 컬럼·제약 |
|---|---|
| `users` | `username TEXT COLLATE NOCASE UNIQUE`, `role CHECK IN ('admin','dba','viewer')`, `disabled INTEGER CHECK IN (0,1)` |
| `sessions` | `token_hash` PK, `user_id` FK CASCADE, 인덱스 `ix_sessions_user`·`ix_sessions_expires` |
| `databases` | `name UNIQUE` |
| `schemas` | `UNIQUE (database_id, name)`, `next_version_no` (다음 버전 번호 카운터) |
| `schema_versions` | 메타만. `UNIQUE (schema_id, version_no)`, `UNIQUE (id, schema_id)` (복합 FK 대상) |
| `schema_version_sources` | `version_id` PK·FK CASCADE, `source_text` (원문 분리) |
| `schema_version_evidence` | `version_id` PK·FK CASCADE, `level`(`complete`·`incomplete`·`unknown`), `evidence_json`(`SchemaModel.evidence`), `judged_by`(`ingest`·`backfill`·`v6`), `judge_rev`(판정 규칙 판, v8), `stale_reason`(예전 파서로 저장된 모델이면 사유, v8) — 버전마다 한 행 (v7, 15회차 개정. v6 의 `schema_version_incomplete` 는 옮긴 뒤 지운다. v8 은 16회차 2) |
| `objects` | `kind CHECK IN ('table','view','function','procedure')`(004), `UNIQUE (schema_id, kind, name)`, `UNIQUE (id, schema_id)`, `next_revision_no` (다음 리비전 번호 카운터) |
| `object_revisions` | 메타 컬럼 뒤 마지막에 `model_json`. `UNIQUE (object_id, revision_no)`, `UNIQUE (id, object_id)`, 커버링 인덱스 `ix_revisions_history (object_id, revision_no, fidelity, parse_error)` |
| `version_objects` | `(version_id, schema_id, object_id, revision_id)`, PK `(version_id, object_id)`. FK `(version_id, schema_id)` → `schema_versions(id, schema_id)` CASCADE, `(object_id, schema_id)` → `objects(id, schema_id)`, `(revision_id, object_id)` → `object_revisions(id, object_id)` |
| `rename_mappings` | `CHECK ((kind='table') = (table_name IS NULL))`, `CHECK (base_version_id <> target_version_id)`, `ux_renames (base, target, kind, coalesce(table_name,''), old_name)`, `ix_renames_target` |
| `rename_mapping_sets` | (005) 수동 rename 을 명시적으로 저장한 쌍(빈 목록 포함). PK `(base_version_id, target_version_id)`, 두 FK 모두 CASCADE, `ix_rename_sets_target`. 005 는 매핑이 있던 쌍으로 채운다 |

- 모든 테이블은 `STRICT` 다. 저장소 코드는 정확한 타입을 쓴다(불리언은 0/1 정수).
- `version_objects` 의 복합 FK 와 PK 로 "버전당 객체 하나에 리비전 하나", "버전·객체·리비전이 같은 Schema·같은 객체 소속" 을 DB 가 강제한다.
- 버전 번호·리비전 번호는 `MAX+1` 이 아니라 카운터(`schemas.next_version_no`, `objects.next_revision_no`)를 같은 트랜잭션 안에서 올려 받는다. 최신 버전을 지우고 다시 올려도 지운 번호를 재사용하지 않는다(캐시·링크 혼동 방지).
- 원문은 `schema_version_sources` 에 보존한다. 목록·메타 조회는 원문 테이블을 조인하지 않는다. 파서를 개선하면 재파싱으로 모델을 다시 만들 수 있다.
- 버전 삭제는 그 버전이 쓰던 리비전·객체 가운데 더 이상 참조되지 않는 것만 정리한다(전역 anti-join 을 하지 않는다).
- 연결 설정: `journal_mode=WAL`, `foreign_keys=ON`, `busy_timeout=5000`, `synchronous=NORMAL`, `journal_size_limit=64MB`. 종료할 때 `PRAGMA optimize`.
- 업로드 1건(버전 + 리비전 + 매핑)은 트랜잭션 하나로 처리한다.
- 마이그레이션은 `PRAGMA user_version` 기반 순차 SQL 파일로 관리한다. 첫 줄이 `-- foreign_keys: off` 인 파일은 트랜잭션 밖에서 외래 키를 끄고 실행한 뒤 `PRAGMA foreign_key_check` 로 검증하고, 끝나면 `VACUUM` 한다. DB 의 `user_version` 이 앱이 아는 최신보다 크면 기동을 거부한다.
- 003 은 사용자 계정을 보존하고(대소문자만 다른 이름은 먼저 만든 것만), 세션과 업로드 데이터를 비운다.
- 004 는 `objects` 만 다시 만들어(`-- foreign_keys: off`, id 보존) kind 에 `function`·`procedure` 를 더한다. 데이터·FK·UNIQUE·STRICT 는 그대로다.
- 루틴은 테이블·뷰와 같은 객체·리비전으로 저장한다(같은 해시는 리비전 재사용). 루틴 객체는 이름 대소문자를 무시하고 찾는다. 루틴이 없는 모델의 `model_hash` 는 루틴 지원 전과 같다. MD 버전을 불러오면 `routinesUnknown: true` 를 붙이고, 버전 목록의 변경 객체 수는 MD 가 낀 쌍에서 루틴을 세지 않는다.
- 기동 시 재판정(15회차 1, 16회차 2 개정): 마이그레이션 직후 JS 단계 `backfillEvidence` 가 판정이 없거나(006 이전), 006 의 표시를 옮겼거나, `judge_rev` 가 앱의 `JUDGE_REV` 보다 낮은 버전을 원문으로 다시 판정한다(버전 하나씩, 멱등). 008 은 기존 행을 판 0 으로 두어 v7 DB 도 한 번 다시 판정한다. 파서·완전성 규칙이 바뀌면 `JUDGE_REV` 를 올린다 — 테스트(`apps/server/test/judge-rev.test.ts`)가 실출력 픽스처와 그 변형(편집기 줄 끝 공백 제거·앞 절반 절단)의 모델 해시·완전성 판정을 판(`judgeRev`)과 함께 스냅샷(`judge-rev.snapshot.json`)으로 두고, 결과가 바뀌었는데 판이 같으면 실패한다(`UPDATE_JUDGE_SNAPSHOT=1` 은 판을 올렸거나 새 픽스처만 늘었을 때만 다시 쓴다, 17회차 5. 파서 지문 자동 계산은 파서 소스·의존 해시가 빌드 방식에 따라 달라져 쓰지 않는다). 판 2: 17회차(원문 없는 버전·모델 JSON 손상 버전도 stale). 재판정은 원문을 지금 파서로 다시 파싱한 모델과 저장 모델을 `modelHash`(객체 순서 무관)로 비교해, 다르면 `stale_reason` 을 단다(예: 옛 MD 파서가 `Order Items` 를 `order items` 로 저장한 버전). 원문을 지금 파서로 읽지 못하면 불완전 + stale 이다. 원문이 없거나 읽을 수 없으면(문자열이 아님) 저장 모델을 검증할 수 없으므로 판정은 unknown(006 의 불완전 표시는 유지) + stale(`원문이 없어 모델을 검증할 수 없음`)이다 — 16회차에는 stale 표시를 건너뛰어 옛 complete 판정이 남고 옛 모델 역방향 diff 에 실행 가능한 CREATE/DROP 이 나왔다(17회차 1). 저장 모델 JSON 이 손상돼 읽을 수 없는 버전은 기동을 막지 않고 그 버전만 stale(`저장된 모델을 읽지 못해 …`)로 표시하고 경고 로그를 남긴다(17회차 6).
- **stale-model 처리 — 저장 모델을 고치지 않고 표시만 한다(16회차 2 결정)**: 그 버전이 BASE·TARGET 인 diff 는 실행 문장을 모두 수동 확인으로 돌리고(`holdAllStatements`, 문장에 `staleHold`), 응답 `staleModels` 로 요약 탭이 경고한다. 같은 원문을 다시 올리면 stale 버전과 duplicate 로 합치지 않고 지금 파서 모델로 새 버전을 만든다 — 그 새 버전끼리 비교하는 것이 사용자가 벗어나는 길이다. 저장 모델을 지금 파서 결과로 바꾸는 방식(교체)은 쓰지 않는다: 객체는 `(schema_id, kind, name)` 으로 식별되고 리비전 이력·`version_objects` 스냅샷·이름에 걸린 수동 rename 매핑(`rename_mappings` 의 `table_name`·`old_name`)·DMS 대응이 모두 이름에 걸려 있어, 이름이 바뀌는 교체는 이력을 끊고 저장한 rename 을 말없이 무효로 만든다. 표시는 데이터를 바꾸지 않으므로 되돌릴 수 있다.
- 백업은 `VACUUM INTO` 로 하는 `npm run backup -w @tdm/server -- <경로>` 를 쓴다. 실행 중에 `.db` 만 복사하면 `-wal` 의 최근 커밋이 빠질 수 있다.

### 5.2 API

| 메서드 | 경로 | 권한 | 설명 |
|---|---|---|---|
| POST | `/api/auth/login` | — | 로그인. 분당 5회 제한 |
| POST | `/api/auth/logout` | 로그인 | |
| GET | `/api/auth/me` | 로그인 | |
| GET/POST/PATCH | `/api/users` | admin | 계정 생성·역할 변경·비활성화·비밀번호 재설정 |
| GET | `/api/tree` | 로그인 | Database → Schema 목록 + 스키마별 최신 버전 번호 |
| POST/PATCH/DELETE | `/api/databases[/:id]` | admin, dba | 삭제 시 확인용으로 이름 입력 필요 |
| GET | `/api/schemas/:id/versions` | 로그인 | 버전 이력(업로더, 메모, 변경 객체 수) |
| POST | `/api/uploads` | admin, dba | multipart: 파일 1~N개 + 파일별 `{databaseId, schemaName, note}`. 파일별 결과를 반환한다 |
| GET | `/api/versions/:id` | 로그인 | 버전 메타 + 모델 + 객체 목록(객체 id, 리비전 번호) |
| GET | `/api/versions/:id/source` | 로그인 | 원본 파일 다운로드 |
| DELETE | `/api/versions/:id` | admin, dba | 버전만 삭제한다. 스냅샷이 서로 독립이라 다른 버전은 영향 없음. 고아 리비전은 정리 |
| GET | `/api/diff?base=&target=` | 로그인 | `SchemaDiff` + 적용된 rename 매핑 + `Statement[]` + 양쪽 프린터 텍스트 |
| PUT | `/api/diff/renames` | admin, dba | rename 매핑 저장/해제 (base, target, 목록) |
| GET | `/api/objects/:id/history` | 로그인 | 리비전 목록과 각 리비전이 처음 나온 버전 |

- **업로드 처리 흐름**
  1. 파일명 `{schema}({endpoint}).sql`, `{schema}({endpoint}).md`(td-export 0.1.15+), `{schema}.md`와 본문 헤더에서 Database/Schema 이름을 **제안**한다.
     - Database는 물리 엔진 인스턴스 하나다. td-export 0.1.20+는 기본 포트(3306)가 아니면 endpoint를 `{host}_{port}`로 쓴다(`:`는 파일명에 못 쓴다). 꼬리가 100~65535 범위의 `_숫자`(3~5자리, 앞자리 0 아님)이면 `{host}:{port}`로 제안한다(`sample-app(10.0.0.15_3309).sql` → `10.0.0.15:3309`). 그 밖에는 endpoint를 그대로 제안한다(`sample-app(10.0.0.15).sql` → `10.0.0.15`, `db_01`·`db_2` → 그대로). 서버 이름 검증(`NameSchema`, trim 후 1~128자)은 `:`를 허용한다.
     - xlsx(`{host}_{port}.xlsx`)는 업로드 대상이 아니다.
  2. 사용자가 확정하고, 없는 Database는 그 자리에서 생성한다.
  3. 서버가 재파싱한다. 이름을 알 수 없는 파싱 실패 문장(`(unknown)` — 스키마 덤프가 아닌 내용 등)이 하나라도 있으면 그 파일을 거부한다(400, 줄 번호 표시). 불완전한 버전을 TARGET 으로 비교하면 빠진 객체가 실행 가능한 DROP 이 되기 때문이다. 객체가 0개이면 td-export SQL 헤더(`/* Database : x */`)가 있을 때만 빈 스키마로 받고 `empty-schema` 경고(객체 0개)를 남긴다 — 새 DB 를 BASE 로 두고 첫 TARGET 의 CREATE 를 받는 용도. 헤더 없는 SQL·MD 의 객체 0개는 거부한다(13회차 개정). 스키마 정의가 아닌 문장·구조(`non-schema` — ALTER 만 든 SQL, 제목·Table List 없는 MD)가 있으면 거부한다. 비스키마 검사는 식별 불가·객체 0개 검사보다 먼저 한다(15회차). 끊긴 파일 등 불완전(`incomplete`)은 저장하되 경고하고, 증거가 없는 파일(td-export 0.1.15 SQL 등 `unknown`)은 저장하되 `unverified` 경고('끝을 확인할 수 없어 이 버전을 TARGET 으로 비교하면 삭제 문장은 수동 확인')를 남긴다. 판정은 버전마다 `schema_version_evidence` 에 남긴다 — diff 는 그 버전이 TARGET 이면 `targetEvidence` 로 부재 기반 파괴 문장을 막고, BASE 가 `incomplete` 이면 요약 탭에 'BASE 가 불완전' 안내를 띄운다(빠진 객체의 CREATE 가 '이미 존재' 오류로 실패할 수 있으나 그 문장 하나의 원자적 실패다). 모델 해시가 같아도 증거가 다르면 duplicate 로 합치지 않는다(14·15회차 개정). 007 이전에 올린 버전(판정 행이 없거나 006 의 표시를 옮긴 행)은 기동 시 마이그레이션 직후 JS 단계(`backfillEvidence`)가 버전 하나씩 한 트랜잭션으로 원문을 다시 판정해 채운다 — 원문이 없으면 006 표시를 유지하거나 `unknown`. 이미 판정한 버전은 다시 보지 않는다(멱등).
  4. 정규화 모델 해시가 직전 버전과 같으면 해당 파일 결과를 `duplicate`로 반환한다(요청 전체는 200, 파일별 상태).
- **업로드 제한**: 파일당 20 MB, UTF-8만 허용(BOM은 제거).
- **업로드 응답**: 파일별로 `ok | duplicate | error`와 파싱 경고(객체, 줄 번호, 사유) 목록을 담는다.
- **diff 결과 캐시**: `(base, target, 전환 매핑, 수동 rename 매핑과 그 방향)` 키로 메모리 LRU에 캐시한다. 버전 내용은 불변이라 무효화 조건은 rename 변경과 Database 이름 변경(응답 메타에 이름이 들어 있어 PATCH 시 diff 캐시를 비운다)이다.
- **수동 rename 의 역방향**: (base, target) 쌍에 수동 매핑을 저장한 적이 없으면(`rename_mapping_sets`, 빈 목록 저장도 저장이다) 역쌍(target, base)의 수동 매핑을 뒤집어 적용한다. column/index 의 `table` 은 새 TARGET 쪽 이름으로, 테이블 대응은 뒤집은 수동 테이블 rename 이 우선이고 없으면 이 방향의 DMS 테이블 rename 을 쓴다. 응답 rename 은 `source: 'manual'`, `reversed: true`. 저장(PUT)은 그 쌍에만 한다. 역쌍 사본을 저장했다가 모두 해제해도 역쌍 매핑이 되살아나지 않는다. 뒤집는 것은 역쌍 diff 에서 실제로 적용된 rename(diff 결과의 rename op)뿐이다 — 저장 검증 이전에 남은 `c→b, a→b` 는 정방향이 `a→b` 만 적용하므로 역방향도 `b→a` 만 쓴다(2026-10-11 개정, 2·3회차 보강). 이때 이 방향의 DMS 매핑도 정방향에서 최종 적용된 것만 쓴다 — DMS `members→member` 를 수동 `members→zcustomer` 로 덮었으면 역방향은 `zcustomer→members` 만 쓰고 DMS `member→members` 는 뒤집지 않는다(4회차 개정).
- **수동 테이블 rename 과 DMS 컬럼 대응**: DMS 컬럼·인덱스 매핑의 `table` 은 DMS 테이블 대응의 TARGET 이름이다. 수동 테이블 rename 이 같은 원본을 다른 이름으로 덮으면(DMS `members→member` 를 수동 `members→customer` 로) 최종 테이블 대응으로 `table` 을 다시 정한다(`customer`). 원본 테이블이 갈 곳이 없으면 그 매핑은 뺀다. PUT 은 이렇게 옮긴 DMS 매핑도 DMS 에서 온 것으로 보고 저장하지 않는다(2026-10-11 3회차 개정).
- **같은 대상 매핑 거부**: 같은 이름으로 가는 매핑(같은 kind·table·to, 예: `c→b`, `a→b`)이 둘 이상이고 그중 수동 매핑이 있으면 PUT 을 400(`같은 이름(b)으로 가는 매핑이 여러 개입니다 …`)으로 거부한다. diff 는 매핑 충돌로 어느 것도 적용하지 않으므로 수동 매핑으로 그런 상태를 만들지 않는다(DMS 매핑 중 수동 매핑으로 덮이지 않은 것도 센다). 목적지 이름은 대소문자를 무시해 비교한다(17회차 2). DMS 매핑끼리의 다대일은 업로드 때 `conflict` 경고로 알리고 diff 가 관련 문장을 수동 확인으로 돌린다. 역쌍 수동 매핑을 뒤집어 쓰는 역방향 비교는 정방향에서 적용된 매핑과 함께 정방향의 매핑 충돌 매핑도 뒤집어 넘긴다 — 빼면 역방향에서 `DROP`·`CREATE` 가 실행 문장이 된다.
- 입력 검증은 서버의 zod 스키마로 한다. core는 의존성이 없으므로 타입만 공유한다.

### 5.3 인증·보안

- **비밀번호**: `scrypt`(N=2^15, salt 16B)로 해시하고 비교는 `timingSafeEqual`로 한다.
- **세션**: 랜덤 32B 토큰의 SHA-256만 DB에 저장한다. 쿠키는 `HttpOnly; Secure; SameSite=Strict`, 만료 12시간 슬라이딩.
- **CSRF**: `SameSite=Strict`에 더해, 상태를 바꾸는 요청에는 `X-Requested-With` 헤더를 요구한다.
- **권한 검사 시점**: 모든 라우트는 로그인·역할을 `onRequest` 에서 확인한다. 익명·권한 없는 요청의 본문(업로드 multipart, JSON)은 파싱하지 않는다(2026-10-11 개정).
- **로그인 경합**: scrypt 검증(비동기) 뒤 세션 발급 직전에 같은 트랜잭션에서 사용자의 `password_hash`·`disabled` 를 다시 읽어 검증 당시와 같을 때만 세션을 만든다(동시에 비밀번호를 재설정하면 옛 비밀번호의 세션이 남지 않는다).
- **보안 헤더**: `@fastify/helmet`으로 CSP `default-src 'self'`를 걸고 인라인 스크립트를 쓰지 않는다.
- **최초 admin**: `npm run create-admin -- <username>`으로 만든다. 비밀번호는 프롬프트로 입력하며 env나 CLI 인자로 받지 않는다.
- **XSS**: DDL·코멘트는 텍스트 노드로만 렌더링한다. `dangerouslySetInnerHTML`은 쓰지 않는다.
- **오류 응답**: 사용자용 메시지만 담고 상세는 서버 로그(pino)에 남긴다.

### 5.4 rename 매핑 UX

- diff 화면에 rename 후보를 배너로 띄운다: "`orders.state` 삭제 + `orders.status` 추가 → 이름 변경일 수 있습니다 [이름 변경으로 처리]".
- 체크하면 매핑을 저장하고 diff와 DDL을 다시 계산한다.
- 매핑은 (base, target) 쌍에 묶이고 언제든 해제할 수 있다.

## 6. 웹 UI (`apps/web`)

시안: [`assets/2026-10-07-ui-mockup.html`](assets/2026-10-07-ui-mockup.html) (승인됨, 브라우저로 열기)

### 6.1 디자인 시스템

- **테마**: Dark와 Light **토글**. 초기값은 `prefers-color-scheme`, 선택값은 `localStorage`에 저장한다.
- **팔레트**: Developer Tool/IDE 계열(slate) + 의미색 add `#22C55E` / del `#F87171` / mod `#FBBF24` / accent `#38BDF8`. Light는 대비 4.5:1 이상인 진한 변형을 쓴다. 모든 색은 CSS 변수 토큰으로 관리한다.
- **폰트**: JetBrains Mono(코드·식별자) + IBM Plex Sans(UI). 셀프 호스팅, `font-display: swap`.
- **밀도**: 8~12px 간격, 본문 13px, 코드 12px/20px.
- **변경 표시**: 색에 더해 항상 `+ − ~` 기호를 함께 붙인다(색각 이상 대응). 삭제 객체는 취소선.
- **아이콘**: Lucide 스타일 SVG. 이모지는 쓰지 않는다.
- **접근성**: 트리는 `role="tree"`로 만들고 화살표 키 탐색, 포커스 링 유지, `prefers-reduced-motion`을 존중한다.

### 6.2 화면 구조 (Layout B)

```
┌ 상단바: 로고 · Database › Schema · [BASE v3 ▾] ⇄ [TARGET v5 ▾] · 버전 이력 · 업로드(admin·dba) · 테마 · 사용자 ┐
├ 좌측 트리 ─────────┬ 탭: 요약 | 객체 diff | DDL ──────────────────────────────────────────────┤
│ 검색, [전체|변경]  │ 요약: 통계 카드 4개 + 변경 객체 표                                       │
│ ▾ prod-db-01       │ 객체 diff: 변경 객체를 GitHub "Files changed"처럼 세로로 나열             │
│   ▾ shop  v5       │   각 객체 = 파일 헤더(+n −m, 변경 막대, 접기) + 본문                      │
│     Tables 3/42    │   모드 [SQL(기본) | 표] · 레이아웃 [Split(기본) | Unified]               │
│      + coupon      │   SQL: hunk 헤더, 양쪽 줄 번호, 단어 하이라이트, 접힌 구간 ↕ 펼치기      │
│      − legacy_log  │   표: 좌 BASE 표 | 우 TARGET 표, 행 정렬, 빈 쪽 빗금, 셀 하이라이트      │
│      ~ orders      │ DDL: [v3→v5 | v5→v3] · 전체 복사 · .sql 다운로드 · 객체별 복사           │
└────────────────────┴───────────────────────────────────────────────────────────────────────────┘
```

- **루틴**: 트리는 Tables / Views 다음에 Routines 그룹(함수·프로시저 아이콘, 루틴이 있을 때만)을 둔다. 요약에 루틴 추가/삭제/변경 수 카드와 변경 행(바뀐 항목)을, 객체 diff 의 SQL 보기는 CREATE 문 diff, 표 보기는 파라미터·RETURNS·특성·SQL_MODE·본문 표를 보여 준다. MD 가 끼면 트리·요약에 'MD 출처라 루틴은 비교하지 않음' 안내를 띄운다.
- **TARGET 완전성(15회차)**: 요약 통계에 'TARGET 완전성' 카드(완전 / 불완전 / 확인 불가)를 두고, 완전이 아니면 사유와 그 때문에 수동 확인으로 돌린 삭제 문장 수(`evidenceHold` 문장 수)를 안내한다.
- **예전 파서로 저장된 버전(16회차 2)**: BASE·TARGET 중 stale 버전이 있으면 요약 통계에 '저장 모델: 예전 파서' 카드를 두고, 어느 쪽 몇 번 버전인지와 수동 확인으로 돌린 문장 수(`staleHold` 문장 수), 같은 원문을 다시 올리면 기존 버전을 고치지 않고 새 버전 번호로 추가되니 새 버전끼리 비교하라는 안내를 보인다(17회차 7). 원문이 없거나 모델을 읽을 수 없는 버전도 같은 경고로 보인다.
- **rename 옛 이름**: 트리는 rename 된 테이블의 옛 이름을 숨긴다. 단 TARGET 에도 있는 이름(맞바꾸기 a↔b·교체의 새 이름)은 보인다(2026-10-11 2회차 개정).
- **트리 동작**: 트리에서 객체를 클릭하면 diff 탭의 해당 객체로 스크롤한다. 변경이 없는 객체를 클릭하면 단일 버전 정의(SQL/표)를 보여준다.
- **URL 상태**: `/db/:dbId/schema/:schemaId?base=3&target=5&tab=diff&obj=orders&mode=sql&layout=split`. 이 링크를 공유하면 같은 화면이 열린다.
- **버전 선택기**: 같은 스키마의 버전 목록(번호·날짜·업로더·메모)을 보여주고, 맨 아래 "다른 Database/Schema와 비교…" 항목을 둔다. 기본값은 직전 버전 → 최신 버전.
- **화면 목록**
  - 로그인
  - 메인(위 구조)
  - 버전 이력: 스키마 버전 타임라인. 각 버전의 변경 객체 수, 원본 다운로드, 삭제(admin·dba)
  - 객체 이력: 리비전 목록. 인접 리비전 diff로 바로 이동. diff 카드의 이력 링크는 루틴 이름을 `routineNameKey` 로 맞춘다 — 서버 객체는 처음 표기, diff 는 TARGET 표기라 `Tax`→`TAX` 도 같은 객체다(13회차 개정)
  - 업로드 모달: 드래그앤드롭 다중 파일. 파일별 감지된 Database/Schema 수정, 미리보기 경고, 메모 입력
  - 계정 관리(admin)
- **MD 출처 배너**: 비교 대상 중 하나라도 MD 출처면 "일부 속성(인덱스 타입·파티션·CHECK 등)은 비교되지 않았습니다"를 표시한다.
- **대용량 대응**: 변경 객체가 50개를 넘으면 객체 diff 목록을 가상 스크롤로 렌더링한다. 300줄을 넘는 객체는 기본으로 접는다.

## 7. 오류 처리

| 상황 | 처리 |
|---|---|
| 파일 인코딩/형식 불명 | 파일 단위 `error`. 다른 파일 업로드는 계속 진행 |
| 객체 하나 파싱 실패 | 해당 객체를 `parseError`로 저장하고 경고 표시. diff는 원문 텍스트로만, DDL은 수동 확인 주석 |
| 왕복(print∘parse) 불일치 | 업로드 경고. 화면에 "원문 보기" 제공 |
| 동일 내용 재업로드 | 파일 결과 `duplicate`. "v5와 동일" 안내 |
| 동시 업로드로 version_no 충돌 | `BEGIN IMMEDIATE` 트랜잭션 안에서 `schemas.next_version_no` 카운터를 올려 받는다 (쓰기가 직렬화되어 충돌하지 않고, 지운 번호도 재사용하지 않는다) |
| 세션 만료 | 401 → 로그인 화면, 원래 URL로 복귀 |
| 서버 오류 | 사용자에게는 일반 메시지와 요청 ID, 로그에는 상세 |

## 8. 테스트

- **실데이터 샘플**: td-export 0.1.15로 `sample-app` 스키마(MySQL, 33개 테이블)에서 추출한 `.sql`·`.md` 사본을 `packages/core/test/fixtures/td-export-0115/`에 둔다(core·server 테스트 공용). 로컬 `samples/` 폴더는 git 추적에서 제외한다.
- **실데이터 샘플 (0.1.30)**: 같은 DB를 td-export 0.1.30으로 다시 뽑은 파일(파일명 `sample-app(10.0.0.15_3309).*`). `.sql`·`.md` 사본을 `packages/core/test/fixtures/td-export-0130/`에 두고, v1 SQL과 diff가 없는지, 같은 덤프의 SQL과 MD diff가 없는지 확인한다. 합성 픽스처 `fixtures/md/v3.sql`·`v3.md`는 MySQL 8.4에서 `SHOW CREATE`·information_schema 출력으로 검증한 0.1.30 형식(따옴표 기본값, `\|`·`<br>`, FULLTEXT/SPATIAL, DESC·prefix·함수식 키 파트, 다중 컬럼·다른 스키마 FK)이다.
  - 포함된 기능: RANGE 파티션(6개 테이블, 월별 + 파티션 COMMENT), `DESC` 인덱스, FULLTEXT, 복합 PK, 컬럼 단위 CHARACTER SET/COLLATE, `ON UPDATE CURRENT_TIMESTAMP`, enum, json, 한글 COMMENT
  - 없는 기능: 뷰, FK, CHECK, generated, SPATIAL, INVISIBLE → 아래 합성 픽스처로 보완
  - 변경 시나리오(v2, v3 …)는 v1 SQL을 복사해 손으로 수정한 파일로 만든다. 각 파일에 바꾼 의도를 주석으로 남긴다.
  - 접속 정보 `mysql.txt`는 `.gitignore`에 넣고 커밋하지 않는다.
- **core (vitest, 핵심)**
  - **파서 픽스처**: MySQL 8.0/8.4 Docker에 다양한 테이블(모든 타입, generated, functional index, FULLTEXT, SPATIAL, 파티션, CHECK, FK, INVISIBLE, 코멘트 내 특수문자)을 만든다. td-export로 `.sql`·`.md`를 뽑아 `packages/core/test/fixtures/`에 커밋한다.
  - **왕복**: 모든 픽스처에서 `print(parse(x)) === normalize(x)`.
  - **골든 테스트**: `base.sql` + `target.sql` → `expected.ddl` 쌍. 시나리오는 컬럼 추가/삭제/타입 변경/순서 변경, 인덱스 추가/삭제/변경/rename/가시성, FK 추가/삭제, 테이블 추가/삭제/rename, 뷰 변경, 파티션, 옵션.
  - **MD**: MD 파싱 결과가 같은 스키마 SQL 파싱 결과와, MD가 알 수 없는 속성을 빼면 일치하는지 확인.
- **DDL 실증 테스트 (`npm run test:mysql`, CI 별도 job)**: MySQL 8.0과 8.4 컨테이너에 base를 적용하고 → 생성된 DDL을 실행하고 → `SHOW CREATE TABLE` 결과를 파싱해 target 모델과 같은지 비교한다. 이게 DDL 정확성의 최종 확인이다. 포트는 `MYSQL80_PORT`·`MYSQL84_PORT` 환경 변수로 바꿀 수 있다(기본 33080·33084, compose 와 테스트가 같은 값을 쓴다, 13회차 개정). CI(`.github/workflows/docker.yml` 의 `test-mysql` 잡)는 compose 대신 같은 태그(`mysql:8.0`·`mysql:8.4`)의 service 컨테이너를 33080·33084 로 띄우고 `MYSQL_IT=1` 로 이 테스트를 직접 실행한다. `version`(→ image·release) 잡은 `test` 와 `test-mysql` 이 모두 통과해야 돈다(14회차 개정).
- **server**: `fastify.inject`로 인증·권한 경계(anon/viewer/dba/admin 표, viewer 의 업로드·rename 저장 403), 업로드 → 버전/리비전 생성, 중복 업로드 duplicate 결과, 버전 삭제 후 리비전 정리를 확인한다.
- **web**: Playwright 스모크 1개(로그인 → 업로드 2회 → diff 확인 → DDL 복사)와 Dark/Light 스크린샷.

## 9. 구현 순서 (계획 단계에서 세분화)

1. `core`: 모델 → SQL 파서 + 프린터 + 왕복 테스트 → 정규화
2. `core`: diff 엔진 → DDL 생성기 → 골든 테스트 → MySQL 실증 테스트
3. `core`: MD 파서
4. `server`: SQLite 스키마/마이그레이션 → 인증 → 업로드 → diff API
5. `web`: 디자인 토큰/테마 → 셸·트리 → 객체 diff(SQL Split/Unified) → 표 모드 → DDL 탭 → 업로드·이력·계정 화면
6. Docker 이미지, README

## 10. 미결 사항 없음 — 결정 기록

| 항목 | 결정 |
|---|---|
| 입력 포맷 | SQL = 원본(full), MD = 보조(partial) |
| 버전 단위 | 스키마 단위. 객체 리비전은 내용 변경 시에만 증가 |
| 사용 형태 | 팀 공용 서버, 자체 계정 admin/dba/viewer |
| rename | 기본 DROP+ADD. 후보를 표시하고 사용자가 매핑 |
| 대상 버전 | MySQL 8.0 / 8.4 (`RENAME COLUMN`, `RENAME INDEX`, `ALTER INDEX … VISIBLE` 사용) |
| 스택 | Node 22 + TS, Fastify, node:sqlite, React + Vite |
| DDL 출력 | 보여주기 + 복사/다운로드만. 실행 없음 |
| UI | Layout B, 객체 diff 기본 SQL Split(GitHub 스타일), 표 모드도 좌우 비교, Dark/Light 토글 |
