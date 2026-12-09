-- [>] TABLE new_t
ALTER TABLE "s"."old_t" RENAME TO "new_t";

-- [>] TABLE new_t
ALTER TABLE "s"."new_t" RENAME COLUMN "old_c" TO "new_c";

-- [>] TABLE new_t
ALTER TABLE "s"."new_t" RENAME COLUMN "x" TO "__tdm_tmp_1";

-- [>] TABLE new_t
ALTER TABLE "s"."new_t" RENAME COLUMN "y" TO "x";

-- [>] TABLE new_t
ALTER TABLE "s"."new_t" RENAME COLUMN "__tdm_tmp_1" TO "y";

-- [>] TABLE new_t
ALTER INDEX "s"."ix_old" RENAME TO "ix_new";
