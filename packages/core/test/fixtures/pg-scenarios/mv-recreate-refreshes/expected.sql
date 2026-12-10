-- [~] MATERIALIZED VIEW m
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP MATERIALIZED VIEW "s"."m";

-- [~] TABLE t
-- 자동 형변환이 없으면 USING 식을 붙여야 합니다
ALTER TABLE "s"."t" ALTER COLUMN "amount" TYPE bigint;

-- [~] MATERIALIZED VIEW m
CREATE MATERIALIZED VIEW "s"."m" AS
 SELECT id,
    amount
   FROM s.t
WITH NO DATA;

-- [~] MATERIALIZED VIEW m
CREATE UNIQUE INDEX ux_m_id ON s.m USING btree (id);

-- [~] MATERIALIZED VIEW m
SET client_encoding = 'UTF8';
COMMENT ON MATERIALIZED VIEW "s"."m" IS '집계';

-- [~] MATERIALIZED VIEW m
REFRESH MATERIALIZED VIEW "s"."m";

-- [+] MATERIALIZED VIEW m2
CREATE MATERIALIZED VIEW "s"."m2" AS
 SELECT count(*) AS n
   FROM s.t
WITH NO DATA;

-- [~] MATERIALIZED VIEW m2
REFRESH MATERIALIZED VIEW "s"."m2";
