-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "status" text NOT NULL DEFAULT 'new'::text;

-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "note" character varying(20);

-- [~] TABLE t
SET client_encoding = 'UTF8';
COMMENT ON COLUMN "s"."t"."note" IS '메모';
