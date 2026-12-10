-- [~] TABLE t
ALTER INDEX "s"."ix_a" RENAME TO "ix_b";

-- [~] TABLE t
ALTER TABLE "s"."t" RENAME CONSTRAINT "chk_old" TO "chk_new";
