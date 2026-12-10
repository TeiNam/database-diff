-- [~] TABLE c
ALTER TABLE "s"."c" DROP CONSTRAINT "c_code_fkey";

-- [~] TABLE p
ALTER TABLE "s"."p" DROP CONSTRAINT "p_pkey";

-- [~] TABLE p
ALTER TABLE "s"."p" DROP CONSTRAINT "p_code_key";

-- [~] TABLE p
ALTER TABLE "s"."p" ADD CONSTRAINT "p_pkey" PRIMARY KEY (code);

-- [~] TABLE c
ALTER TABLE "s"."c" ADD CONSTRAINT "c_code_fkey" FOREIGN KEY (code) REFERENCES s.p(code);
