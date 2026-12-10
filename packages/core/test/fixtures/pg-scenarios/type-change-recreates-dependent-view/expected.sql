-- [~] VIEW v_total
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v_total";

-- [~] VIEW v_amount
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v_amount";

-- [~] TABLE t
-- 자동 형변환이 없으면 USING 식을 붙여야 합니다
ALTER TABLE "s"."t" ALTER COLUMN "amount" TYPE numeric(12,2);

-- [~] VIEW v_amount
CREATE VIEW "s"."v_amount" AS
 SELECT id,
    amount
   FROM s.t;

-- [~] VIEW v_total
CREATE VIEW "s"."v_total" AS
 SELECT sum(amount) AS total
   FROM s.v_amount;

-- [~] VIEW v_total
SET client_encoding = 'UTF8';
COMMENT ON VIEW "s"."v_total" IS '합계';
