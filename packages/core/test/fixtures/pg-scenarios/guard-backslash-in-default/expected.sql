-- [~] TABLE t
-- [수동 확인 필요] 함께 실행해야 하는 묶음의 다른 문장이 수동 확인이라 이 문장도 실행하지 않습니다
-- ALTER TABLE "s"."t" ALTER COLUMN "qty" DROP DEFAULT

-- [~] TABLE t
-- 자동 형변환이 없으면 USING 식을 붙여야 합니다
-- [수동 확인 필요] 함께 실행해야 하는 묶음의 다른 문장이 수동 확인이라 이 문장도 실행하지 않습니다
-- ALTER TABLE "s"."t" ALTER COLUMN "qty" TYPE bigint

-- [~] TABLE t
-- [수동 확인 필요] 안전하게 실행할 수 없는 글이 들어 있습니다
-- ALTER TABLE "s"."t" ALTER COLUMN "qty" SET DEFAULT 0 \! echo x

-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "memo" text;
