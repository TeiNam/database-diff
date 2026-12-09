-- [~] SEQUENCE q
ALTER SEQUENCE "s"."q" OWNED BY NONE;

-- [~] TABLE t
ALTER TABLE "s"."t" DROP COLUMN "old_id";

-- [~] TABLE t
ALTER TABLE "s"."t" ADD COLUMN "id2" integer DEFAULT nextval('s.q'::regclass);

-- [~] SEQUENCE q
ALTER SEQUENCE "s"."q" OWNED BY "s"."t"."id2";
