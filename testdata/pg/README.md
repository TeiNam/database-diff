# td-export PostgreSQL 샘플 출력 (v1 → v2)

table-diff-manager 의 PostgreSQL 지원을 만들 때 쓸 테스트 픽스처다. 같은 스키마를 v1 으로 만들어 내보내고, 흔한 마이그레이션(v2)을 적용한 뒤 다시 내보냈다. 출력 파일은 td-export 가 만든 그대로이고 이름도 바꾸지 않았다.

## 도구와 서버

| 항목 | 값 |
|---|---|
| td-export | 0.1.59 (`td-export --version`), 커밋 `ebf9ce2b204d7756c3e9564a0fd9c76db93308a6` (`chore(release): 0.1.59`) |
| 빌드 | `cargo build` (debug), rustc 1.100.1 → `target/debug/td-export` |
| PostgreSQL 13 | 13.23, 이미지 `postgres:13` (`sha256:4689940c6838...`) |
| PostgreSQL 17 | 17.12, 이미지 `postgres:17` (`sha256:97fb53376be3...`) |
| PostgreSQL 18 | 18.7, 이미지 `postgres:18` (`sha256:64c8b0d31e4a...`) |

세 버전 모두 성공했다. 서버 TimeZone 은 컨테이너 기본값 `Etc/UTC` 이고, DB collation 은 `en_US.utf8` 이다.

## 실행한 명령

비밀번호는 실행할 때 `openssl rand` 로 만들었고 환경변수로만 넘겼다. 화면에 출력하거나 파일에 쓰지 않았다(아래 `<redacted>`).

```bash
# 1. td-export 빌드
cd ../table-define-exporter
cargo build

# 2. 컨테이너: 127.0.0.1 에만 포트 공개. -e POSTGRES_PASSWORD 는 값 없이 써서 docker CLI 의 환경변수를 넘긴다
export POSTGRES_PASSWORD="$(openssl rand -hex 24)"
for v in 17 13 18; do
  docker run -d --name "tdm-pg-sample-$v" -e POSTGRES_PASSWORD -e POSTGRES_DB=shop \
    -p "127.0.0.1:554$v:5432" "postgres:$v"
done

# 3. v1 스키마 (17, 13, 18 각각)
docker exec -i tdm-pg-sample-17 psql -X -q -v ON_ERROR_STOP=1 -U postgres -d shop < scripts/v1-setup.sql

# 4. v1 내보내기: scripts/export.sh 17 v1
#    export.sh 는 아래 명령을 --output sql, --output markdown 으로 두 번 실행한다.
#    비밀번호는 docker exec <컨테이너> printenv POSTGRES_PASSWORD 로 읽어 TD_EXPORT_PASSWORD 에 넣는다.
printf '\n\n' | TD_EXPORT_PASSWORD=<redacted> \
  "${TD_EXPORT:-td-export}" \
  --db-type postgresql --endpoint 127.0.0.1 --port 55417 --user postgres --database shop \
  --ssl-mode disable --output sql --output-dir /tmp/pg-samples/td-export-0.1.59/pg17/v1

# 5. v2 마이그레이션과 내보내기
docker exec -i tdm-pg-sample-17 psql -X -q -v ON_ERROR_STOP=1 -U postgres -d shop < scripts/v2-migration.sql
scripts/export.sh 17 v2

# 6. 13 (포트 55413), 18 (포트 55418) 에서 3~5 를 반복

# 7. 정리
docker rm -fv tdm-pg-sample-13 tdm-pg-sample-17 tdm-pg-sample-18
docker ps -a --filter name=tdm-pg-sample    # 결과 없음
```

비대화형으로 돌리는 방법:

- 비밀번호는 플래그로 받지 않는다. `TD_EXPORT_PASSWORD` 환경변수가 있으면 프롬프트를 건너뛴다.
- `--target-db`, `--except-tables` 를 주지 않거나 빈 값을 주면 stdin 에서 묻는다. 빈 줄 두 개(`printf '\n\n'`)를 넣으면 "전체 스키마, 제외 없음" 이 된다. 이 프롬프트 문구는 stdout 에 찍힌다.
- `--db-type postgresql` 은 `postgres` 의 별칭이다.

## 파일 목록

스키마별 파일 이름은 `{schema}(127.0.0.1_554NN@shop).{sql,md}` 이고, `NN` 은 버전 번호(13, 17, 18)다. 내보내기 포트가 기본값(5432)이 아니어서 파일 이름에 포트가 붙는다. 그래서 버전 디렉터리마다 파일 이름이 다르다.

| 파일 (바이트) | pg13/v1 | pg13/v2 | pg17/v1 | pg17/v2 | pg18/v1 | pg18/v2 |
|---|---:|---:|---:|---:|---:|---:|
| `public(…).sql` | 6535 | 6348 | 6535 | 6348 | 6535 | 6518 |
| `public(…).md` | 4944 | 4588 | 4944 | 4588 | 4944 | 4588 |
| `sales(…).sql` | 6837 | 8104 | 6835 | 8102 | 6835 | 8102 |
| `sales(…).md` | 4761 | 5552 | 4753 | 5544 | 4753 | 5544 |
| `sales(…).cross-schema-fk.sql` | 308 | 308 | 308 | 308 | 308 | 308 |

| 스크립트 | 바이트 | 내용 |
|---|---:|---|
| `scripts/v1-setup.sql` | 12431 | v1 스키마 (`public`, `sales`). 어떤 객체가 어떤 기능을 다루는지 주석에 적었다 |
| `scripts/v2-migration.sql` | 4121 | v2 변경 19 가지 (번호 주석) |
| `scripts/export.sh` | 1221 | td-export 실행 (SQL, Markdown) |

## 실패와 예상 밖 동작

실패는 없다. 셋업과 마이그레이션 스크립트가 13, 17, 18 에서 오류 없이 돌았고, td-export 12 번 실행(3 버전 × v1·v2 × SQL·Markdown)이 모두 exit 0 에 WARN 없이 끝났다. 내보낸 SQL 을 빈 DB 에 다시 실행해 봤는데(스키마 파일 → `cross-schema-fk.sql` 순서) 6 세트 모두 성공했다. v2 는 relation 54 개로 원본과 같았다.

### 버전 간 차이

- **13 → 17**: 차이는 두 곳뿐이다.
  - 프로시저 인자에 `IN` 이 붙는다. 13 은 `sp_cancel_order(p_order_id bigint, …)`, 17 과 18 은 `sp_cancel_order(IN p_order_id bigint, …)` 이다.
  - 테이블 하나를 읽는 matview 정의에서 13 은 열에 별칭을 붙이고(`o.ordered_at`) 17 과 18 은 붙이지 않는다(`ordered_at`). SQL 과 Markdown 둘 다 그렇다.
- **17 → 18**: v1 은 바이트 단위로 같다. v2 의 `public(…).sql` 에서만 다르다. NOT NULL 제약 이름이 기본값(`<table>_<column>_not_null`)과 달라지면 PG 18 은 그 이름을 컬럼 정의 안에 적는다.
  - 컬럼 이름 변경 뒤: `"display_name" character varying(100) CONSTRAINT "customers_full_name_not_null" NOT NULL`
  - 테이블 이름 변경 뒤(favorites): `"customer_id" bigint CONSTRAINT "wishlists_customer_id_not_null" NOT NULL` 등 3 개 컬럼
  - Markdown 은 17 과 18 이 같다.

### 출력 형식에서 눈여겨볼 점

SQL:

- FK 는 `CREATE TABLE` 밖으로 빠져 파일 끝 `/* Foreign Keys */` 에 `ALTER TABLE … ADD CONSTRAINT` 로 모인다. 다른 스키마를 참조하는 FK(`sales.orders` → `public.customers`)는 따로 `sales(…).cross-schema-fk.sql` 에 들어간다.
- 파티션 자식 테이블은 부모 절 안에 `CREATE TABLE … PARTITION OF … FOR VALUES …` 로 나온다. 부모 인덱스가 자동으로 만든 자식 인덱스(`order_events_2026_11_order_id_occurred_at_idx` 등)도 부모 인덱스 `ix_order_events_order` 앞에 따로 나온다.
- 파티션 경계는 세션 TimeZone 기준 문자열(`'2026-11-01 00:00:00+00'`)이다.
- serial/bigserial 시퀀스는 파일 위쪽에 `CREATE SEQUENCE … AS integer …` 로 나오고, 테이블 뒤에 `ALTER SEQUENCE … OWNED BY` 가 붙는다. IDENTITY 시퀀스는 컬럼 정의 안에 `(SEQUENCE NAME … START WITH …)` 로 나온다.
- 테이블과 컬럼 이름은 큰따옴표로 감싸지만, 인덱스 DDL 은 `pg_get_indexdef` 형식(`USING btree`, 따옴표 없음)이고 FK 의 `REFERENCES` 대상도 따옴표가 없다.
- matview 는 `WITH NO DATA` 로 나오고 인덱스(`ux_mv_daily_sales_date`)도 함께 나온다.

Markdown:

- `Constraint` 절에는 FK 만 나온다. CHECK(이름 있는 것, 자동 이름, 도메인 CHECK)와 FK 의 `DEFERRABLE INITIALLY DEFERRED` 는 나오지 않는다. 그래서 v2 의 CHECK 추가와 삭제는 Markdown diff 에 보이지 않는다.
- PK 는 Index 목록에 없고 `Key` 열의 `PRI` 로만 보인다. UNIQUE 제약은 Index 목록에 `[Unique]` 로 나온다.
- IDENTITY ALWAYS, IDENTITY BY DEFAULT, serial, 그리고 단독 시퀀스를 쓰는 `nextval()` 기본값(`orders.order_no`)이 모두 `Extra` 에 `auto_increment` 로 나와 서로 구별되지 않는다. IDENTITY 컬럼의 Default 는 비어 있다.
- 타입(enum, domain, composite), 시퀀스, 확장, 함수와 프로시저, 파티션 자식과 경계, `PARTITION BY` 는 Markdown 에 없다. 파티션 부모는 `BASE TABLE` 로 나온다. matview 인덱스와 뷰 주석도 뷰 절에는 없다(뷰 주석은 Table List 에만 나온다).
- 생성 컬럼은 `Nullable` 이 `YES`, Default 가 빈칸, `Extra` 가 `STORED GENERATED ((quantity)::numeric \* unit_price)` 다(`*` 앞에 백슬래시가 붙는다). 주석의 줄바꿈은 `<br>` 로 바뀐다.
- Table List 에서 첫 항목만 `- [` 로 시작하고 나머지는 ` - [` 로 앞에 공백이 하나 있다(원본 Go 구현과 바이트 호환).

v2 에서 PostgreSQL 이 남기는 흔적(출력에 그대로 보인다):

- `full_name` → `display_name` 으로 바꿔도 자동 이름 CHECK 는 `customers_full_name_check` 로 남고, 뷰 정의는 새 컬럼 이름을 따라간다.
- `wishlists` → `favorites` 로 바꿔도 PK와 FK 이름은 `wishlists_pkey`, `wishlists_customer_id_fkey`, `wishlists_product_id_fkey` 로 남는다.
