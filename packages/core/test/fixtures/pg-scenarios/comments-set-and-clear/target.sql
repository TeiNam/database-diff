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
COMMENT ON TABLE "s"."t" IS 'it''s 표';
COMMENT ON COLUMN "s"."t"."name" IS 'new';


/* Table : v */
CREATE VIEW "s"."v" AS
 SELECT id
   FROM s.t;


/* PostgreSQL database dump complete */
