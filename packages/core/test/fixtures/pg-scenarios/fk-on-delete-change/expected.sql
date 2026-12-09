-- [~] TABLE c
ALTER TABLE "s"."c" DROP CONSTRAINT "c_p_id_fkey";

-- [~] TABLE c
ALTER TABLE "s"."c" ADD CONSTRAINT "c_p_id_fkey" FOREIGN KEY (p_id) REFERENCES s.p(id) ON DELETE RESTRICT;
