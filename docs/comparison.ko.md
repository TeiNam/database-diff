# 비교 범위와 한계

[English](comparison.md) · **한국어** · [README 로 돌아가기](../README.ko.md)

따로 적지 않으면 MySQL 기준입니다. PostgreSQL 은 [아래 절](#postgresql)에 따로 있습니다. DDL은 화면에 보여 주고 복사·다운로드만 하며, 앱이 실행하지 않습니다.

## 주요 기능

- **버전 관리**: Database(물리 엔진 인스턴스) → Schema 단위로 정의서를 업로드해 버전을 쌓습니다. 내용이 직전 버전과 같으면 새 버전을 만들지 않습니다.
- **ALTER 적용**: 저장된 SQL 버전에 ALTER 스크립트를 붙여 넣거나 올려, td-export를 다시 뽑지 않고 다음 버전을 만듭니다 (컬럼·인덱스·FK·테이블 옵션·CREATE/DROP/RENAME TABLE·루틴. 결과는 CI에서 실제 MySQL 8.0/8.4와 비교해 검증합니다). 범위와 한계는 [ALTER 적용](apply-alter.ko.md)을 참고하세요.
- **비교**: 요약, 객체별 diff(SQL Split/Unified, Excel 같은 표 보기), 변경 객체만 거르는 트리.
- **HTML 리포트**: 지금 보는 비교(요약과 객체 diff, 고른 보기 방식)를 HTML 파일 하나로 내려받습니다. 이 도구에 접속하지 않고 열 수 있고, 공유·보관·인쇄(브라우저 인쇄로 PDF)할 수 있습니다.
- **DDL 생성**: 테이블·컬럼·인덱스·FK·뷰·파티션·저장 함수/프로시저 변경을 ALTER/CREATE/DROP으로 만들고, 반대 방향(되돌리기) DDL도 함께 제공합니다. rename은 화면에서 매핑합니다. 맞바꾸기·연쇄(a↔b, a→b→c, 테이블 교체)는 한 `RENAME TABLE` 문장이나 한 ALTER 의 `RENAME COLUMN` 절로 만들고, 한 방향에 저장한 수동 rename 은 반대 방향 비교에 뒤집어 반영합니다.
- **DB 전환 매핑**: As-Is → To-Be Schema 쌍에 AWS DMS table-mapping JSON 을 올리면, 전환 탭에 테이블·컬럼 대응과 상태를 보여 주고 같은 매핑을 rename 으로 객체 diff·DDL 에 반영합니다. 같은 대상에 대한 수동 rename 매핑이 우선합니다.
- **이력**: 버전 이력, 객체별 변경 이력, 원본 파일 다운로드.
- **계정**: admin / dba / viewer 세 역할. 다크·라이트 테마.

## 입력 파일

| 항목 | 내용 |
|---|---|
| 지원 버전 | td-export 0.1.15 이상의 MySQL 출력. 시험에는 0.1.52 까지의 출력을 씁니다 (파일마다 형식을 판별, 0.1.30 ~ 0.1.36 사이 MySQL 출력은 같음) |
| 완전성 확인 | TARGET 에 없다는 이유로 나오는 객체·컬럼·파티션 삭제 문장은 TARGET 이 완전한 덤프임을 확인할 수 있을 때만 실행 SQL 로 냅니다: td-export 0.1.30+ SQL(헤더·트레일러) 또는 구조가 완결된 MD. td-export 0.1.15 SQL 은 트레일러가 없어 파일 끝을 확인할 수 없으므로 그 문장은 수동 확인 주석으로 나옵니다 (0.1.30+ 로 다시 추출하면 실행 SQL 로 나옵니다) |
| 루틴 | td-export 0.1.52+ `.sql` 출력의 MySQL 함수·프로시저(`DELIMITER ;;` 구간). 테이블·뷰처럼 저장·비교합니다(DEFINER 는 비교하지 않고 SQL_MODE 는 비교). `.md` 출력에는 루틴이 없어 한쪽이라도 `.md` 버전이면 루틴은 비교하지 않습니다(화면에 안내). 트리거·이벤트는 td-export 가 아직 내보내지 않아 범위 밖입니다 |
| 형식 | `.sql`(권장, 손실 없음), `.md`(일부 정보 손실 — 화면에 표시) |
| 이름 제안 | `schema(host).sql` → Database `host`, `schema(host_port).sql`(0.1.30) → Database `host:port`. 예전 방식 이름(`host_port`)의 Database가 이미 있으면 그쪽을 고릅니다 |
| DMS 매핑 | AWS DMS table-mapping JSON: `selection` include/exclude(`%` 와일드카드), `transformation` 의 schema·table·column rename, `remove-column`. 그 밖의 action 은 경고로만 보여 주고 반영하지 않습니다. 룰 20,000개·20MB 까지 |

td-export 사용법은 [rdbms-table-definer](https://github.com/TeiNam/rdbms-table-definer)를 참고하세요.

## PostgreSQL

PostgreSQL 스키마도 MySQL 과 같게 저장·비교하고 DDL 을 만듭니다. MySQL 동작과 응답은 바뀌지 않습니다. PostgreSQL 의 Database 는 PostgreSQL database 하나(`endpoint:port/database`)이고, Schema 는 그 database 의 스키마입니다.

| 항목 | 내용 |
|---|---|
| 내보내기 | td-export 0.1.54+ 가 PostgreSQL `.sql` 을 스키마별 파일로 냅니다. 0.1.37–0.1.53 의 PostgreSQL 출력은 이유와 함께 거부합니다(0.1.54 이상으로 다시 내보내세요). 그보다 오래된 PostgreSQL 출력은 PostgreSQL 로 알아보지 못하고 MySQL 정의서로 읽습니다 |
| 받는 파일 | 스키마 `.sql` 만 받습니다. PostgreSQL `.md`(CHECK·타입·시퀀스·함수·파티션이 없음)와 `.cross-schema-fk.sql` 은 이유와 함께 거부합니다 |
| 비교 객체 | 테이블(파티션 부모·하위 파티션·외부 테이블 포함), 컬럼, 제약(PK·UNIQUE·CHECK·EXCLUDE·FK), 인덱스, 코멘트, 뷰, 머티리얼라이즈드 뷰, 함수, 프로시저, 시퀀스, 타입(enum·domain·composite·range), 확장. 반대 방향 DDL 과 테이블·컬럼·인덱스 rename 반영은 MySQL 과 같습니다. CI 에서 만든 DDL 을 실제 PostgreSQL 13·17·18 에 실행해 확인합니다 |
| Database 와 Schema | Database 의 dialect 는 첫 업로드가 정하고 바꿀 수 없습니다. 다른 종류를 올리면 거부합니다. Schema 이름은 파일 머리의 `/* Database : x */` 스키마 이름과 같아야 합니다(정의 글에 스키마 이름이 들어 있기 때문). 이름 제안: `schema(endpoint_port@database).sql` → Database `endpoint:port/database`. 비교는 같은 dialect, 같은 스키마 이름의 버전끼리만 합니다 |
| 완전성 | TARGET 에 없다는 이유로 나오는 삭제 문장은 TARGET 끝에 `/* PostgreSQL database dump complete */` 가 있을 때만 실행 SQL 입니다. 이 표시는 td-export 0.1.61 부터 씁니다. 0.1.54–0.1.60 은 쓰지 않아, 이 릴리스로 낸 파일에서는 없어진 객체의 삭제가 늘 `[수동 확인 필요]` 주석으로 나오고 다시 내보내라는 안내가 붙습니다. 0.1.61 이상으로 다시 내보내면 SQL 로 나옵니다. 잘린 덤프는 완전하다고 보지 않습니다 |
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
