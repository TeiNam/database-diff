-- [~] TABLE t
ALTER INDEX "s"."ix_b" RENAME TO "ux_b";

-- [~] TABLE t
ALTER INDEX "s"."ix_old" RENAME TO "ix_new";

-- [~] TABLE t
DROP INDEX "s"."ux_b";

-- [~] TABLE t
DROP INDEX "s"."ix_new";

-- [~] TABLE t
CREATE UNIQUE INDEX ux_b ON s.t USING btree (b);

-- [~] TABLE t
CREATE INDEX ix_new ON s.t USING btree (a, b);
