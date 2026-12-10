-- [~] TABLE t
ALTER TABLE "s"."t" DROP CONSTRAINT "uq_a";

-- [~] TABLE t
ALTER TABLE "s"."t" DROP CONSTRAINT "chk_a";

-- [~] TABLE t
ALTER TABLE "s"."t" DROP CONSTRAINT "chk_b";

-- [~] TABLE t
ALTER TABLE "s"."t" ADD CONSTRAINT "chk_b" CHECK ((b > 1));

-- [~] TABLE t
ALTER TABLE "s"."t" ADD CONSTRAINT "uq_b" UNIQUE (b);

-- [~] TABLE t
ALTER TABLE "s"."t" ADD CONSTRAINT "chk_c" CHECK ((a < b));
