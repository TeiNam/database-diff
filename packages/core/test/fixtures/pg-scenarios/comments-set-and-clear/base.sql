/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "name" text,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
COMMENT ON COLUMN "s"."t"."id" IS '아이디';
COMMENT ON COLUMN "s"."t"."name" IS 'old';


/* Table : v */
CREATE VIEW "s"."v" AS
 SELECT id
   FROM s.t;
COMMENT ON VIEW "s"."v" IS '옛 뷰';


