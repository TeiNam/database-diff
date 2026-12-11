# Database Diff

![TypeScript](https://img.shields.io/badge/TypeScript-7.0-blue.svg)
![Rust](https://img.shields.io/badge/Rust-1.100-orange.svg)
![WebAssembly](https://img.shields.io/badge/WebAssembly-wasm32-654FF0.svg)
![React](https://img.shields.io/badge/React-19.3-61DAFB.svg)
![axum](https://img.shields.io/badge/axum-0.8-000000.svg)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB.svg)
![SQLite](https://img.shields.io/badge/SQLite-3-003B57.svg)
![MySQL](https://img.shields.io/badge/MySQL-8.0%20%7C%208.4-4479A1.svg)
![PostgreSQL](https://img.shields.io/badge/PostgreSQL-13--18-4169E1.svg)
![Docker](https://img.shields.io/badge/Docker-Ready-2496ED.svg)
![GitHub Actions](https://img.shields.io/badge/GitHub%20Actions-CI/CD-2088FF.svg)
![License](https://img.shields.io/badge/License-PolyForm%20Noncommercial%20%7C%20Internal%20Use-orange.svg)

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20A%20Coffee-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/teinam)

[English](README.md) | 한국어

[td-export](https://github.com/TeiNam/table-define-exporter)로 추출한 MySQL·PostgreSQL 스키마 정의서(`.sql`/`.md`, PostgreSQL 은 `.sql` 만)를 버전으로 쌓아 두고 관리하는 팀용 웹 도구입니다. 두 버전 사이에 무엇이 바뀌었는지 보여 주고, 그 변경을 만드는 MySQL 8.0/8.4 또는 PostgreSQL DDL을 생성합니다. DDL은 화면에 보여 주고 복사·다운로드만 하며, DB에 직접 실행하지 않습니다. PostgreSQL 지원과 한계는 [PostgreSQL](#postgresql)을 참고하세요. 아래 절은 따로 적지 않으면 MySQL 기준입니다.

## 주요 기능

- **버전 관리**: Database(물리 엔진 인스턴스) → Schema 단위로 정의서를 업로드해 버전을 쌓습니다. 내용이 직전 버전과 같으면 새 버전을 만들지 않습니다.
- **ALTER 적용**: 저장된 SQL 버전에 ALTER 스크립트를 붙여 넣거나 올려, td-export를 다시 뽑지 않고 다음 버전을 만듭니다 (컬럼·인덱스·FK·테이블 옵션·CREATE/DROP/RENAME TABLE·루틴. 결과는 CI에서 실제 MySQL 8.0/8.4와 비교해 검증합니다). 범위와 한계는 [ALTER 적용](#alter-적용)을 참고하세요.
- **비교**: 요약, 객체별 diff(SQL Split/Unified, Excel 같은 표 보기), 변경 객체만 거르는 트리.
- **HTML 리포트**: 지금 보는 비교(요약과 객체 diff, 고른 보기 방식)를 HTML 파일 하나로 내려받습니다. 이 도구에 접속하지 않고 열 수 있고, 공유·보관·인쇄(브라우저 인쇄로 PDF)할 수 있습니다.
- **DDL 생성**: 테이블·컬럼·인덱스·FK·뷰·파티션·저장 함수/프로시저 변경을 ALTER/CREATE/DROP으로 만들고, 반대 방향(되돌리기) DDL도 함께 제공합니다. rename은 화면에서 매핑합니다. 맞바꾸기·연쇄(a↔b, a→b→c, 테이블 교체)는 한 `RENAME TABLE` 문장이나 한 ALTER 의 `RENAME COLUMN` 절로 만들고, 한 방향에 저장한 수동 rename 은 반대 방향 비교에 뒤집어 반영합니다.
- **DB 전환 매핑**: As-Is → To-Be Schema 쌍에 AWS DMS table-mapping JSON 을 올리면, 전환 탭에 테이블·컬럼 대응과 상태를 보여 주고 같은 매핑을 rename 으로 객체 diff·DDL 에 반영합니다. 같은 대상에 대한 수동 rename 매핑이 우선합니다.
- **이력**: 버전 이력, 객체별 변경 이력, 원본 파일 다운로드.
- **계정**: admin / dba / viewer 세 역할. 다크·라이트 테마.

## 입력 파일

| 항목 | 내용 |
|---|---|
| 지원 버전 | td-export 0.1.15 ~ 0.1.52의 MySQL 출력 (파일마다 형식을 판별, 0.1.30 ~ 0.1.36 사이 MySQL 출력은 같음) |
| 완전성 확인 | TARGET 에 없다는 이유로 나오는 객체·컬럼·파티션 삭제 문장은 TARGET 이 완전한 덤프임을 확인할 수 있을 때만 실행 SQL 로 냅니다: td-export 0.1.30+ SQL(헤더·트레일러) 또는 구조가 완결된 MD. td-export 0.1.15 SQL 은 트레일러가 없어 파일 끝을 확인할 수 없으므로 그 문장은 수동 확인 주석으로 나옵니다 (0.1.30+ 로 다시 추출하면 실행 SQL 로 나옵니다) |
| 루틴 | td-export 0.1.52+ `.sql` 출력의 MySQL 함수·프로시저(`DELIMITER ;;` 구간). 테이블·뷰처럼 저장·비교합니다(DEFINER 는 비교하지 않고 SQL_MODE 는 비교). `.md` 출력에는 루틴이 없어 한쪽이라도 `.md` 버전이면 루틴은 비교하지 않습니다(화면에 안내). 트리거·이벤트는 td-export 가 아직 내보내지 않아 범위 밖입니다 |
| 형식 | `.sql`(권장, 손실 없음), `.md`(일부 정보 손실 — 화면에 표시) |
| 이름 제안 | `schema(host).sql` → Database `host`, `schema(host_port).sql`(0.1.30) → Database `host:port`. 예전 방식 이름(`host_port`)의 Database가 이미 있으면 그쪽을 고릅니다 |
| DMS 매핑 | AWS DMS table-mapping JSON: `selection` include/exclude(`%` 와일드카드), `transformation` 의 schema·table·column rename, `remove-column`. 그 밖의 action 은 경고로만 보여 주고 반영하지 않습니다. 룰 20,000개·20MB 까지 |

td-export 사용법은 [table-define-exporter](https://github.com/TeiNam/table-define-exporter)를 참고하세요.

## PostgreSQL

PostgreSQL 스키마도 MySQL 과 같게 저장·비교하고 DDL 을 만듭니다. MySQL 동작과 응답은 바뀌지 않습니다. PostgreSQL 의 Database 는 PostgreSQL database 하나(`endpoint:port/database`)이고, Schema 는 그 database 의 스키마입니다.

| 항목 | 내용 |
|---|---|
| 내보내기 | td-export 0.1.54+ 가 PostgreSQL `.sql` 을 스키마별 파일로 냅니다. 0.1.37–0.1.53 의 PostgreSQL 출력은 이유와 함께 거부합니다(0.1.54 이상으로 다시 내보내세요). 그보다 오래된 PostgreSQL 출력은 PostgreSQL 로 알아보지 못하고 MySQL 정의서로 읽습니다 |
| 받는 파일 | 스키마 `.sql` 만 받습니다. PostgreSQL `.md`(CHECK·타입·시퀀스·함수·파티션이 없음)와 `.cross-schema-fk.sql` 은 이유와 함께 거부합니다 |
| 비교 객체 | 테이블(파티션 부모·하위 파티션·외부 테이블 포함), 컬럼, 제약(PK·UNIQUE·CHECK·EXCLUDE·FK), 인덱스, 코멘트, 뷰, 머티리얼라이즈드 뷰, 함수, 프로시저, 시퀀스, 타입(enum·domain·composite·range), 확장. 반대 방향 DDL 과 테이블·컬럼·인덱스 rename 반영은 MySQL 과 같습니다. CI 에서 만든 DDL 을 실제 PostgreSQL 13·17·18 에 실행해 확인합니다 |
| Database 와 Schema | Database 의 dialect 는 첫 업로드가 정하고 바꿀 수 없습니다. 다른 종류를 올리면 거부합니다. Schema 이름은 파일 머리의 `/* Database : x */` 스키마 이름과 같아야 합니다(정의 글에 스키마 이름이 들어 있기 때문). 이름 제안: `schema(endpoint_port@database).sql` → Database `endpoint:port/database`. 비교는 같은 dialect, 같은 스키마 이름의 버전끼리만 합니다 |
| 완전성 | TARGET 에 없다는 이유로 나오는 삭제 문장은 TARGET 끝에 `/* PostgreSQL database dump complete */` 가 있을 때만 실행 SQL 입니다. td-export 0.1.54–0.1.59 는 이 표시를 쓰지 않아, 이 릴리스로 낸 파일에서는 없어진 객체의 삭제가 늘 `[수동 확인 필요]` 주석으로 나오고 다시 내보내라는 안내가 붙습니다. 끝 표시를 쓰는 td-export 릴리스로 다시 내보내면 SQL 로 나옵니다. 잘린 덤프는 완전하다고 보지 않습니다 |
| 비교하지 않는 것 | 다른 스키마를 참조하는 FK 와 다른 스키마 identity 시퀀스를 쓰는 기본값(`.cross-schema-fk.sql`), 컬럼 순서(PostgreSQL 은 순서를 바꿀 수 없어 새 컬럼은 끝에 붙입니다), td-export 가 내지 않는 것: 트리거·RLS 정책·권한·OWNER·집계 함수·연산자·캐스트·UNLOGGED·저장 파라미터·TABLESPACE·INHERITS·시퀀스 현재값·확장 VERSION·릴레이션 밖 객체의 코멘트. 다른 스키마와의 의존은 확인하지 않아, 다른 스키마의 뷰가 쓰는 컬럼을 바꾸는 DDL 은 PostgreSQL 이 오류로 멈춥니다 |
| 수동 확인 | 안전하게 만들 수 없는 변경은 이유를 쓴 `[수동 확인 필요]` 주석으로 남깁니다: enum 값 삭제·순서 변경, 도메인 기반 타입·composite 속성·range 정의 변경, serial ↔ identity, identity 시퀀스 이름이 BASE 와 다른 컬럼, 파티션 키 변경, 일반·파티션·외부 테이블 사이 전환, 외부 테이블 서버·옵션 변경(이 셋은 그 테이블의 다른 문장도 함께 수동), 확장의 스키마 변경과 확장 지우기(늘 수동), PG18 `NOT NULL … NO INHERIT` 변경, 일반 컬럼을 생성 컬럼으로 바꾸기와 생성 컬럼이 쓰는 컬럼의 타입 변경, TARGET 이 완전하다고 확인되지 않을 때 없어진 객체의 DROP 과 그와 함께 지우고 다시 만들어야 하는 문장(이름이 다른 PK·UNIQUE 키로 바꾸기, 지울 뷰가 읽는 컬럼의 타입 변경·삭제), 테이블·컬럼 이름 바꾸기 매핑이 이름 충돌·매핑 충돌로 무시된 테이블의 문장, 안전하게 실행할 수 없는 글(따옴표 밖 `\`, 여러 문장, psql 이 문장 끝으로 보지 않는 괄호·BEGIN 이 남는 문장, 제어 문자, ALTER 문장의 따옴표·괄호 밖 쉼표, 타입 변경의 USING, RESTART·옵션 사이의 OWNED BY·정수가 아닌 값처럼 생성기가 내지 않는 시퀀스·identity 옵션 등)이 든 문장과 그 문장에 묶인 문장 전체 |
| 실행 SQL 의 알림 | ASCII 밖 글자가 든 문장은 첫 줄(다른 머리보다 앞)이 `SET client_encoding = 'UTF8';` 입니다. UHC·SJIS 같은 클라이언트 전용 인코딩의 psql 도 서버와 같은 곳에서 문장을 끊습니다(실행 뒤 세션 인코딩은 UTF8 로 남습니다). 스크립트는 `psql -v ON_ERROR_STOP=1 -f …` 로 돌리세요. ON_ERROR_STOP 없이 한 트랜잭션(`-1`)으로 돌리면 앞 문장의 오류로 머리 `SET` 도 실패할 수 있습니다. 함수·프로시저 문장 앞에는 `SET check_function_bodies = false;`, `'…'` 안에 `\` 가 든 문장 앞에는 `SET standard_conforming_strings = on;` 가 붙습니다. 타입 변경에는 `USING` 을 붙이지 않고(자동 형변환이 없으면 붙여야 한다는 알림), `numeric` scale·시간 정밀도가 줄면 값이 반올림된다는 알림이 붙습니다. DEFAULT 없는 NOT NULL 컬럼 추가는 행이 있으면 실패한다는 알림이 붙습니다. 뷰·함수를 지우고 다시 만들면 권한(GRANT·EXECUTE)이 처음 상태로 돌아간다는 알림이 붙습니다(td-export 는 권한을 내지 않습니다). MV 는 만든 뒤 따로 된 `REFRESH MATERIALIZED VIEW` 문장이 붙습니다 |
| 믿을 수 있는 입력 | 안전 검사는 정의 글에 끼운 명령·절을 막지만, 덤프의 정의(제약·식·뷰·함수 본문)는 TARGET 정의로 그대로 적용합니다. 믿을 수 있는 출처의 정의서만 올리고, 실행 전에 DDL 을 읽으세요 |
| MySQL 전용 | ALTER 적용, DMS 전환 매핑과 전환 탭. MySQL 버전과 PostgreSQL 버전의 비교는 지원하지 않습니다 |

업로드 거부(아래 메시지와 받지 않는 PostgreSQL 파일)는 HTTP 오류가 아닙니다: `POST /uploads` 는 200 으로 답하고 그 파일에 `{ status: 'error', message }` 를 줍니다. 나머지는 서버가 400 으로 답합니다.

업로드 거부 메시지:

- `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요` / `이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요`
- `PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({x})과 같아야 합니다`

400 오류:

- `MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다`
- `PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({a} ↔ {b})`
- `ALTER 적용은 MySQL 버전에서만 할 수 있습니다`
- `DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다`

## ALTER 적용

ALTER 문 몇 개 때문에 실제 DB에 적용하고 td-export로 다시 뽑는 대신, 저장된 버전에 ALTER 스크립트를 적용합니다. admin이나 dba가 Schema의 버전 이력에서 **ALTER 적용**을 누르고 기준 버전을 고른 뒤, `.sql` 파일을 고르거나 스크립트를 붙여 넣습니다. **미리보기**는 적용한 문장 수와 바뀌는 객체를 보여 주고, 문장이 실패하면 대신 그 문장의 번호·줄·이유가 담긴 메시지를 보여 줍니다. **저장**하면 다음 버전이 만들어지고 이력에 `ALTER 적용 (기준 vN)` 배지가 붙으며, 배지를 누르면 스크립트를 볼 수 있습니다. 이 버전의 원본 파일 다운로드는 스크립트가 아니라 결과를 td-export 형식으로 출력한 덤프이고, 파일 이름은 올린 스크립트 파일의 이름입니다(붙여 넣었으면 `alter.sql`). 스크립트 안의 테이블·컬럼·인덱스 rename은 두 버전 사이의 rename 매핑으로 저장됩니다.

적용은 서버에서 core(`tdm-core`)가 저장된 스키마 모델 위에서 하며, 같은 문장을 MySQL 8.0/8.4가 처리하는 방식(타입·기본값 정규화, 자동 인덱스·제약 이름, 연쇄 변경)을 따릅니다. 서버에 MySQL이 필요 없고, 이 도구는 DDL을 실행하지 않습니다. 덤프에는 Schema의 기본 문자셋·콜레이션이 없는데 MySQL은 이를 문자셋 없는 `CREATE TABLE`과 문자열을 반환하는 함수에 쓰므로, 대화상자에서 입력받습니다(처음에는 `utf8mb4` / `utf8mb4_0900_ai_ci`, 그 뒤로는 마지막 ALTER 적용에 쓴 값).

| 항목 | 내용 |
|---|---|
| 받는 문장 | `ALTER TABLE`(컬럼·인덱스·PK/FK·테이블 옵션·`RENAME`), `CREATE INDEX`, `DROP INDEX`, `CREATE`/`DROP`/`RENAME TABLE`, `CREATE`/`DROP FUNCTION`·`PROCEDURE`, `DROP VIEW`. `SET FOREIGN_KEY_CHECKS`·`SET SQL_MODE`는 반영합니다. `SET SQL_MODE` 없이 만든 루틴에는 기준 버전 루틴이 가장 많이 쓴 SQL_MODE(td-export가 루틴마다 남기는 서버의 값)를, 기록이 없으면 MySQL 기본 모드를 붙입니다. `SET NAMES`·`SET CHARACTER SET`과 `character_set_client`·`character_set_connection`·`character_set_results`·`collation_connection` 변수는 세션 문자셋으로 따라갑니다(처음은 UTF-8이고, mysqldump·phpMyAdmin 머리·꼬리처럼 `@@` 변수로 저장했다 되돌리는 것도 따라갑니다). 문자셋이 UTF-8이 아니거나 알 수 없는 동안에는 ASCII 밖 글자(한글 이름·COMMENT·기본값 등)가 든 DDL을 거부합니다. 스키마를 바꾸지 않는 문장은 무시합니다: 테이블 정의에 영향이 없는 그 밖의 세션 `SET`, 서버 변수 `SET GLOBAL`·`SET PERSIST`, 트랜잭션 제어(`START TRANSACTION`·`BEGIN`·`COMMIT`·`ROLLBACK`), `LOCK`·`UNLOCK TABLES`, 데이터 문장(`INSERT`·`UPDATE`·`DELETE`·`REPLACE`·`TRUNCATE`), `GRANT`·`REVOKE`, 주석, 현재 Schema의 `USE`. 이후 테이블 정의를 바꾸는 세션 변수(`default_storage_engine` 등)와 식으로 쓴 `SET SQL_MODE`는 거부합니다. 스크립트 하나에 1,000,000자까지 |
| 기준 버전 | SQL 출처 버전만: 올린 td-export `.sql`이거나 앞선 ALTER 적용으로 만든 버전. `.md` 버전은 모델 정보가 부분적이고, 예전 파서로 저장된 버전(stale)은 모델이 현재 파서와 달라 둘 다 거부합니다 — stale이면 같은 덤프를 다시 올린 버전을 기준으로 쓰세요. 새 버전의 완전성 판정은 출력한 덤프에서 다시 하지 않고 기준 버전의 판정을 물려받습니다(위 입력 파일의 "완전성 확인" 참고) |
| InnoDB만 | InnoDB가 아닌 `ENGINE`을 쓰는 `CREATE TABLE`·`ALTER TABLE`, 다른 엔진 테이블을 바꾸는 문장은 거부합니다. `DROP TABLE`·`RENAME TABLE`은 받습니다 |
| 범위 밖 | "받는 문장"에 없는 문장은 모두 거부합니다. 특히 `CREATE`/`ALTER VIEW`(`DROP VIEW`는 받음), `CREATE TABLE … LIKE`·`CREATE TABLE … SELECT`, `CHECK` 추가, 생성 컬럼 정의(`GENERATED ALWAYS AS`, `AS (…)`), 식 기본값, 파티션 절, `CONVERT TO CHARACTER SET`과 테이블 `CHARACTER SET`·`COLLATE` 옵션, FK로 이어진 컬럼의 타입 변경, 트리거·이벤트, 다른 Schema를 붙인 이름, MySQL이 다시 써서 저장하는 기본값(표준이 아닌 날짜·시간 꼴, MySQL이 반올림하거나 지수 표기로 찍는 `FLOAT`·`DOUBLE` 값), 뒤 문장을 다르게 읽게 하는 SQL_MODE(`ANSI`·`TRADITIONAL`·`REAL_AS_FLOAT`·`ANSI_QUOTES`). 추측해서 적용하지 않고, 이유와 td-export로 다시 뽑아 올리라는 안내를 붙여 거부합니다 |
| 테이블 한도 | MySQL 한도인 테이블당 키 64개(오류 1069)·컬럼 1,017개(오류 1117)를 그대로 적용합니다. FK가 64개를 넘는 테이블은 재추출 안내와 함께 거부합니다: MySQL에는 한도가 없지만 이 도구는 문장마다 테이블의 FK를 모두 다시 확인하므로, 요청 하나의 계산량을 묶으려는 한도입니다 |
| FK 자동 인덱스 | 덤프에는 MySQL이 FK 때문에 자동으로 만든 인덱스가 표시되지 않아 이름으로 추정합니다. FK와 같은 이름의 인덱스는 자동으로 보고(직접 만든 `KEY f`를 `CONSTRAINT f`와 함께 쓴 경우도 이렇게 잘못 봅니다) 나머지는 직접 만든 것으로 봅니다. FK 이름이 `<테이블>_ibfk_N` 꼴이고 인덱스 이름이 FK의 첫 컬럼인 경우도 직접 만든 것으로 보므로, FK 컬럼으로 시작하는 복합 인덱스 추가나 FK 이름 정리를 그대로 적용합니다. 한계: 그 인덱스가 실제로는 MySQL이 FK와 함께 자동으로 만든 것이면(FK만 써서 만든 라이브 스키마), 같은 컬럼에 키나 FK를 더하는 문장에서 MySQL은 그 인덱스를 지우거나 바꾸지만 이 도구는 남깁니다. FK가 이미 지워져 남은 자동 인덱스와, 파생 버전 사이(한 번의 ALTER 적용에서 만든 자동 인덱스도 다음 적용에서는 이름으로 다시 추정)도 같습니다 |
| MySQL 검사 | MySQL의 모든 검사를 재현하지는 않습니다(키 길이·행 크기 한도 등). 그래서 이 도구가 받은 스크립트도 실제 DB에서는 거부될 수 있습니다. 결과를 MySQL과 맞추려고, CI와 `npm run test:mysql -w @tdm/core`에서 시나리오 87개(MySQL 8.0은 8.4 전용 시나리오 하나를 빼고 86개)의 스크립트를 실제 MySQL 8.0.46과 8.4.11에 실행해 이 도구의 결과와 비교합니다 |
| 저장 전 확인 | 저장(과 미리보기) 전에 서버가 출력한 덤프를 다시 읽어 적용 결과와 객체마다 비교합니다. 스크립트가 건드리지 않은 객체는 기준 버전과 비교하므로, 기준에 파싱하지 못한 객체가 있어도 그 객체를 건드리지 않는 ALTER 스크립트는 적용할 수 있습니다. 어긋나면 스크립트가 아니라 이 도구의 결함이라, 어긋난 객체와 요청 ID를 알려 주며 거부하고 서버 로그에도 남깁니다 |

주요 규칙과 거부하는 문장은 [설계 문서](docs/superpowers/specs/2026-10-13-alter-apply-design.md)에 있습니다.

## 내보내기·가져오기

이 도구가 설치된 두 곳 사이에서 Database를 옮깁니다. 예를 들어 운영 서버에서 프로젝트 현장의 임시 설치본으로 옮겨 작업한 뒤 다시 가져옵니다. admin이나 dba가 Database 하나 이상을 `.tdm` 파일(암호로 암호화한 SQLite 파일)로 내보내고, 반대편에서 가져옵니다. [데스크톱 앱](#데스크톱-앱)도 같은 파일을 씁니다.

| 항목 | 내용 |
|---|---|
| 내보내기 | 홈의 Database 행에서 **내보내기**를 누르고 담을 Database를 체크합니다. 고른 Database가 다른 Database와 매핑으로 이어져 있으면 대화상자가 **함께 내보내기**를 제안합니다. **암호**에 암호를 정하고 **암호 확인**에 한 번 더 입력합니다. **내보내기 (n개)** 버튼은 Database를 하나 이상 체크하고, 암호가 아래 규칙에 맞고, 두 칸이 같을 때 켜지며, 누르면 파일을 내려받습니다. 파일 이름은 Database 하나면 `{이름}-{YYYYMMDD-HHmm}.tdm`, 여러 개면 `tdm-{n}db-{YYYYMMDD-HHmm}.tdm`입니다(서버 로컬 시간). 선택한 Database의 모든 Schema, 버전(원본·모델·완전성 근거·파생 정보), 객체와 리비전, rename 매핑과 DMS 전환 매핑이 들어갑니다. 파일 밖 Database와의 매핑은 참조(Database uid, Database 이름, Schema 이름, 버전 번호 또는 리비전)로 남깁니다 |
| 파일 암호 | 8자 이상이며 영문 대소문자·숫자·특수기호만 쓸 수 있습니다. 한글과 공백은 쓸 수 없습니다. 파일은 AES-256-GCM으로 암호화되고, 키는 암호에서 scrypt로 만듭니다. 암호는 파일과 다른 경로로 전달하세요. 잊으면 이 파일은 열 수 없습니다 |
| 담기지 않는 것 | 세션, 비밀번호 해시(빈 값), 역할(모두 `viewer`). 업로더의 사용자 이름만 귀속 표시용으로 남습니다. 계정은 옮기지 않습니다. 가져올 때 업로더는 같은 사용자 이름(대소문자 무시)의 계정이 되고, 없으면 가져오는 사용자가 됩니다. 업로드 시각과 버전 번호는 그대로 유지됩니다 |
| 같은 Database | Database는 내부 uid로 알아봅니다. uid는 Database를 만들 때 부여되어 내보내기·가져오기를 거쳐도 유지되며 화면에는 보이지 않습니다. 이름이 같아도 uid가 다르면 다른 Database입니다 |
| 단계 | Database 목록 위의 **Database 가져오기**를 누르고 **파일 선택**으로 `.tdm` 파일을 고른 뒤, 내보낼 때 정한 암호를 **파일 암호**에 입력합니다. 미리보기는 파일과 규칙에 맞는 암호가 모두 있으면(파일을 고를 때나 암호 칸을 벗어날 때) 자동으로 나타나며, 실제로 바꾸지 않는 시험 실행입니다. Database마다 만들어지는 것·덧붙는 것·지워지는 것, 빠질 매핑, 경고, 거부 사유를 보여 줍니다. 암호가 틀리면 미리보기 대신 **암호가 틀렸거나 파일이 손상되었습니다**가 나옵니다. 미리보기 뒤 암호를 고치면 다시 미리보기할 때까지 **가져오기** 버튼이 꺼집니다. **가져오기** 버튼은 같은 파일과 암호를 다시 보내며(서버는 두 단계 사이에 아무것도 보관하지 않습니다) 파일 전체를 한 트랜잭션으로 적용하고, 대화상자에 Database별 결과와 **가져왔습니다**가 나옵니다. 거부된 Database가 있거나 새 이름이 필요한 Database가 있으면 아무것도 적용하지 않습니다(409) |
| 만들기 | 같은 uid의 Database가 없을 때입니다. 다른 Database가 그 이름을 이미 쓰고 있으면 **새 이름**을 입력합니다 |
| 이어 붙이기 | 같은 uid가 있을 때의 기본값(**이어 붙이기**)입니다. 서버 Database의 이름은 그대로입니다. Schema는 이름으로 짝을 짓고, 서버에 없는 Schema는 통째로 복사합니다. 이미 있는 Schema는 버전 목록을 (버전 번호, 원본 SHA-256, 모델 해시)로 비교합니다. 서버 목록이 파일 목록의 앞부분이면 더 새로운 버전만 덧붙입니다. 파일 목록이 서버 목록의 앞부분이면(파일이 뒤처졌거나 같음) 오류가 아니라 "이미 최신"입니다. 그 밖에는 이력이 갈라진 것이므로 Database를 거부합니다(덮어쓰기를 사용). 덧붙일 첫 버전의 번호가 서버의 다음 버전 번호보다 낮을 때도 거부합니다. 서버에서 지운 버전이 되살아나는 것을 막기 위해서입니다. 내용이 같은 리비전은 재사용합니다. rename 매핑은 새 버전이 관련되거나 서버에 그 쌍의 매핑이 없을 때 가져오고, 양쪽에 같은 쌍이 있는데 내용이 다르면 서버 것을 두고 경고합니다. DMS 매핑은 (From Schema, To Schema) 쌍마다 같은 "목록의 앞부분" 규칙을 따릅니다 |
| 덮어쓰기 | 서버 Database의 내용을 파일의 내용으로 바꿉니다. **덮어쓰기**를 고르고 **확인할 이름**에 서버 Database 이름을 입력해야 하며, 서버 Database의 이름은 그대로 둡니다 |
| 매핑 다시 잇기 | 같은 파일 안의 상대는 바로 잇고, 파일 밖의 상대는 서버에서 (uid, Schema 이름, 버전 번호 또는 리비전)으로 찾습니다. 찾지 못하면 그 매핑만 빠지고 미리보기에 나옵니다(거부가 아닙니다). 덮어쓸 때는 이 Database와 서버의 다른 Database 사이 매핑을 유지하고, 새 내용에 같은 Schema와 버전이 있으면 다시 잇습니다. 나머지는 빠지는 매핑으로 나열됩니다 |
| 파일 검사 | 먼저 암호로 파일을 풀고, 푼 파일을 검사합니다. 이 도구의 파일이어야 하고(`PRAGMA application_id`), 무결성·외래 키 검사를 통과해야 하며 뷰와 트리거가 없어야 합니다. 저장된 해시는 다시 계산합니다. PostgreSQL Database 는 버전마다 객체 모델이 그 버전에 저장된 원문을 파서로 읽은 것과 같아야 하며, 다르면 파일 전체를 거부합니다(**가져온 파일의 PostgreSQL 모델이 원문과 다릅니다 — 내보낸 그대로의 .tdm 을 쓰세요**). 이전 앱 버전의 파일은 가져올 때 마이그레이션하고, 더 새로운 앱 버전의 파일은 거부합니다(앱을 업데이트하세요). 이번 릴리스에서 스키마가 v11로 올랐으므로 양쪽 모두 이 버전 이상이어야 합니다 |
| 제한 | 파일당 512MB, admin과 dba만 사용할 수 있습니다 |

## Docker로 실행

```bash
docker compose -f docker/compose.yaml up -d --build      # http://127.0.0.1:3000 (이 호스트에서만)
docker compose -f docker/compose.yaml exec -it app \
  tdm-server create-admin admin                                 # 최초 관리자 (비밀번호 프롬프트)
```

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

환경변수(`HOST`, `PORT`, `DATA_DIR`, `COOKIE_SECURE`, `WEB_DIST`, `TRUST_PROXY`)와 API 목록은 [crates/tdm-server/README.ko.md](crates/tdm-server/README.ko.md)에 있습니다.

## 데스크톱 앱

데스크톱 앱은 같은 서버와 웹을 PC 한 대에서 자체 창으로 실행합니다. Docker나 Node.js가 필요 없고 로그인하지 않습니다. 창은 늘 `127.0.0.1`의 로컬 admin으로 열립니다. 데이터는 그 PC에 남습니다([데이터 폴더](#데이터-폴더) 참고). [서버를 켜 둔](#서버-켜기) 동안에는 같은 네트워크의 동료도 쓸 수 있습니다.

### 내려받기와 첫 실행

[GitHub Releases](https://github.com/TeiNam/database-diff/releases)의 `desktop-vX.Y.Z` Release에서 설치 파일을 내려받습니다. 서버판 버전 `vX.Y.Z`(Docker 이미지)와 같은 커밋으로 빌드하며, 이 Release가 latest입니다. 설치 파일에 서명이 없어 처음 실행할 때 OS가 경고합니다.

| OS | 파일 | 처음 실행 |
|---|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` | dmg를 열고 **Database Diff**를 응용 프로그램(Applications) 폴더로 끌어 놓습니다. 처음에는 macOS가 열지 않습니다. 경고를 닫고 **시스템 설정 > 개인정보 보호 및 보안**에서 Database Diff 안내 옆의 **그래도 열기**를 누르세요(열려고 한 뒤 약 1시간 동안 보입니다). 또는 `xattr -dr com.apple.quarantine "/Applications/Database Diff.app"`을 한 번 실행합니다 |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` | SmartScreen의 **Windows의 PC 보호** 창에서 **추가 정보**를 누른 뒤 **실행**을 누릅니다. 스마트 앱 컨트롤(Smart App Control)이 켜진 PC에서는 설치 파일이 막히고, 앱별로 허용할 방법이 없습니다. 현재 사용자에게만 설치하므로 관리자 권한이 필요 없습니다 |

Windows 앱에는 Microsoft Edge WebView2 런타임이 필요합니다. Windows 11과 업데이트된 대부분의 Windows 10에는 이미 있고, 없으면 설치 파일이 내려받습니다(인터넷 연결 필요). 인터넷이 안 되는 PC에서는 먼저 [developer.microsoft.com/microsoft-edge/webview2](https://developer.microsoft.com/microsoft-edge/webview2/)의 **Evergreen Standalone Installer**(x64)로 WebView2를 설치하세요.

### 서버 켜기

서버를 켜기 전에는 이 PC에서만 앱에 접속할 수 있습니다. 네트워크에 공유하려면 상단의 **서버**를 누르고 포트(기본 3000)를 정한 뒤 **켜기**를 누릅니다. 켜지면 네트워크 인터페이스마다 접속 주소가 보입니다. 다른 사람은 **계정 관리**에서 만든 계정으로 로그인합니다. 계정 관리는 서버가 켜져 있을 때만 상단에 보입니다. 여기서 admin 계정은 만들 수 없고, admin은 네트워크로 로그인할 수 없습니다.

> **위험**: 서버는 암호화되지 않은 HTTP를 씁니다. 같은 네트워크의 누구나 로그인 화면에 접속할 수 있고, 로그인 비밀번호·세션 쿠키·`.tdm` 파일 암호·DDL이 암호화되지 않은 채 오가므로 네트워크의 다른 사람이 볼 수 있습니다. 믿을 수 있는 네트워크에서만 켜세요.

- 앱은 늘 서버가 꺼진 채로 시작합니다. 서버를 끄거나 앱을 끝내면 포트가 닫히고 모든 사람이 로그아웃됩니다.
- 서버가 켜져 있으면 창을 닫아도 앱이 메뉴 막대(macOS)나 알림 영역(Windows)에 남고, **열기**·**서버 끄기**·**종료** 메뉴가 있습니다. 서버가 꺼져 있으면 창을 닫을 때 앱도 끝납니다. 창이 없을 때 **서버 끄기**를 눌러도 앱이 끝납니다.
- 방화벽: 서버를 처음 켤 때 Windows Defender 방화벽이 앱을 허용할지 묻습니다. 개인 네트워크에서 허용하세요. 관리자 권한이 필요하고, 회사 정책이 막을 수 있습니다. macOS는 방화벽이 켜져 있을 때만 묻고, 업데이트한 뒤 다시 물을 수 있습니다. 서버가 꺼져 있는 동안에는 `127.0.0.1`에만 열어 두므로 확인 창이 뜨지 않습니다.

### 데이터 폴더

| OS | 폴더 |
|---|---|
| macOS | `~/Library/Application Support/io.github.teinam.database-diff-manager/` |
| Windows | `%LOCALAPPDATA%\io.github.teinam.database-diff-manager\` |

폴더에는 데이터베이스(`tdm.db`), 설정(`desktop.json`: 서버 포트와 로컬 포트), 로그(`logs/`)가 있습니다. 데이터를 백업하려면 앱을 끝낸 뒤 `tdm.db`를 복사하고, `tdm.db-wal`·`tdm.db-shm`이 있으면 함께 복사하세요. 최근 변경이 `tdm.db-wal`에 남아 있을 수 있습니다. 데스크톱 앱에는 백업 명령이 없습니다.

앱이 뜨지 않으면 `<데이터 폴더>/logs/tdm.<UTC 날짜>.log`를 보세요. 로그 파일 날짜는 UTC입니다. 날마다 UTC 0시에 새 파일을 만들고 최근 7개만 남깁니다.

macOS에서는 앱에서 내려받은 파일을 묻지 않고 다운로드 폴더에 저장하고, 같은 이름의 파일이 있으면 이름에 ` (1)` 같은 번호를 붙입니다.

## 백업

데이터는 WAL 모드의 SQLite 파일 하나입니다. 서버가 실행 중이면 최근 커밋이 아직 `tdm.db-wal` 에 있을 수 있으므로 **`.db` 파일만 복사하면 안 됩니다** — 데이터가 빠지거나 깨진 사본이 될 수 있습니다. 대신 백업 명령을 쓰세요. `VACUUM INTO` 로 한 시점의 일관된 스냅샷을 만들며, 서버가 실행 중이어도 안전합니다.

```bash
# Docker
docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-$(date +%Y%m%d).db
docker compose -f docker/compose.yaml cp app:/data/backup-$(date +%Y%m%d).db .   # 볼륨 밖으로 꺼내기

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

손상된 DB·손으로 꾸민 파일 같은 가장자리까지 모든 차이는 [docs/server-0.2-differences.md](docs/server-0.2-differences.md)에 있습니다.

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

## 구조

| 패키지 | 역할 |
|---|---|
| `packages/core` | 파서·프린터·diff·DDL 생성·ALTER 적용. Rust core를 WebAssembly로 빌드해 넣고 TypeScript 타입·래퍼를 둠 (런타임 의존성 0, 웹에서 씀) — [README](packages/core/README.md) |
| `crates/` | Rust core(`tdm-core`)와 WebAssembly 바인딩(`tdm-core-wasm`). `npm run build:wasm`이 `packages/core`에 넣음 |
| `crates/tdm-server` | Rust API 서버(axum + SQLite), 인증, 업로드, 빌드된 웹 서빙. `tdm-core`를 직접 부름 — [README](crates/tdm-server/README.ko.md) |
| `apps/web` | React 화면 (트리, GitHub 스타일 diff, DDL, 업로드, 이력, 계정) |
| `apps/desktop` | Tauri 데스크톱 앱. `tdm-server`와 웹을 창 하나에서 돌리고 트레이·데이터 폴더를 맡음. 따로 둔 Cargo workspace(`src-tauri`) — [데스크톱 앱](#데스크톱-앱) |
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

`main`으로 가는 PR마다 타입 검사·테스트·빌드와 MySQL·PostgreSQL DDL 테스트를 돌립니다. `main`에 푸시될 때(PR 머지)는 룰셋이 최신 브랜치에서 이 검사를 통과한 PR만 머지시키므로 테스트를 건너뛰고, 제품 버전을 계산하고, `linux/amd64` 이미지를 한 번 띄워 healthy가 되는지 확인한 다음 그 버전을 붙인 Docker 이미지(`linux/amd64`, `linux/arm64`)를 GHCR에 올리고, 마지막에 `vX.Y.N` 태그를 만듭니다(GitHub Release는 데스크톱판만 만듭니다). 같은 커밋을 다시 실행하면 그 커밋의 태그를 재사용하고, `latest`는 그 커밋이 아직 `main`의 HEAD일 때만 옮깁니다. `X.Y` 이미지 태그는 그 버전이 원격 `vX.Y.*` 태그 중 가장 큰 패치일 때만 옮기고, `X.Y.Z`와 짧은 SHA 태그는 항상 올립니다. 원격의 `vX.Y.Z` 태그가 다른 커밋을 가리키면(실패한 잡만 재실행하는 사이 다른 커밋이 그 버전을 먼저 출시한 경우) image·태그 잡이 push 전에 실패하니, 워크플로 전체를 다시 실행해 버전을 새로 계산하세요. `main`으로 가는 PR과 다른 브랜치의 `workflow_dispatch` 실행은 테스트만 돕니다. `main`은 룰셋으로 보호되어, `main` 기준으로 최신이고 `test`·`test-mysql`·`test-postgres` 검사를 통과한 PR로만 머지할 수 있습니다. `main`에서 `workflow_dispatch`로 직접 실행하면 릴리즈 전에 테스트를 다시 돌립니다. 문서(`*.md`, `docs/`)만 바뀐 푸시에는 실행하지 않습니다.

**버전 규칙**: `major.minor`는 `apps/web/package.json`에서 가져오고, 패치 번호는 같은 `vX.Y.*` 태그 중 가장 큰 값 + 1입니다(처음은 0). 계산은 `scripts/next-version.mjs`가 합니다. 마이너·메이저를 올리려면 `apps/web/package.json`의 version을 바꾸면 됩니다. 상단·푸터에 보이는 버전은 빌드 때 넣은 값(`APP_VERSION`)이고, 로컬 빌드는 git 태그로 정합니다(`scripts/local-version.mjs`). 태그가 붙은 커밋이면 `0.1.2`, 태그 뒤로 커밋이 3개 더 있으면 `0.1.2-dev+3.44e9b27`(커밋하지 않은 변경이 있으면 끝에 `.dirty`), git이나 태그가 없으면(예: 로컬 `docker compose` 빌드) `<package.json 버전>-dev`로 표시됩니다. `v*` 태그를 직접 푸시하면(형식은 `vX.Y.Z`) 새 버전을 만들지 않고 그 태그 버전으로 이미지를 빌드합니다.

**데스크톱 앱**: `docker` 워크플로가 `main`(또는 푸시한 `v*` 태그)에서 서버판 태그를 만든 뒤 같은 버전으로 `desktop` 워크플로를 부르므로, 서버판 버전이 나올 때마다 데스크톱판이 릴리즈됩니다. `desktop` 워크플로는 웹을 한 번 빌드하고, 데스크톱 crate의 `cargo fmt --check`·clippy·테스트를 돌린 뒤(루트 workspace에 들어 있지 않음), macOS dmg는 `macos-26`에서, Windows 설치 파일은 `windows-latest`에서 빌드합니다. 두 파일은 `desktop-vX.Y.Z` Release에 올리고, 이 Release를 latest로 둡니다. 다시 실행하면 파일을 바꿔 올립니다. 직접 실행(`workflow_dispatch`)할 수도 있습니다. `main`에서는 그 커밋의 `vX.Y.Z` 태그로 버전을 정하고(태그가 없으면 실패합니다), 다른 브랜치나 태그에서는 버전 `0.0.0`으로 빌드해 워크플로 아티팩트로만 남깁니다.

---

Made by [TeiNam](https://github.com/TeiNam)

## 라이선스

Copyright (c) 2026 teinam. 아래 두 라이선스 가운데 **맞는 쪽 하나**를 골라 쓸 수 있습니다.

- [PolyForm Noncommercial License 1.0.0](./LICENSE) — **비상업적** 목적: 개인 사용, 학습, 연구, 취미 프로젝트, 그리고 자선 단체·교육 기관·공공 연구 기관·정부 기관의 사용. 이 목적이라면 나눠 줄 수도 있습니다.
- [PolyForm Internal Use License 1.0.0](./LICENSE-INTERNAL-USE) — 회사 **내부 업무**에 쓰고 고치는 것 (예: DBA 팀이 자기 스키마를 관리). 다시 배포할 수는 없습니다.

어느 쪽으로도 판매, 상업적 재배포, 유료 제품·호스팅 서비스로 남에게 제공하는 것은 허용하지 않습니다. 그 밖의 용도는 작성자에게 문의하세요([GitHub](https://github.com/TeiNam)). 이 소프트웨어는 어떤 보증도 하지 않습니다. 법적 효력은 영어 원문(LICENSE, LICENSE-INTERNAL-USE)만 가집니다.
