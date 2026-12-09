-- [~] TABLE t
ALTER TABLE "s"."t" RENAME CONSTRAINT "nn_a" TO "nn_a2";

-- [~] TABLE t
ALTER TABLE "s"."t" RENAME CONSTRAINT "nn_b" TO "t_b_not_null";
