-- [~] TABLE t
ALTER TABLE "s"."t" ALTER COLUMN "code" DROP DEFAULT;

-- [~] TABLE t
ALTER TABLE "s"."t" ALTER COLUMN "code" TYPE character varying(50);

-- [~] TABLE t
ALTER TABLE "s"."t" ALTER COLUMN "code" SET DEFAULT 'none'::character varying;
