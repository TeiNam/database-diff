-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "c" integer;

-- [~] TABLE t
ALTER TABLE "s"."t" DROP COLUMN "total";

-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "total" integer GENERATED ALWAYS AS (((a + b) + c)) STORED;
