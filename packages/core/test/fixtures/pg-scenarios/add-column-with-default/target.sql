/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "status" text NOT NULL DEFAULT 'new'::text,
    "note" character varying(20),
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
COMMENT ON COLUMN "s"."t"."note" IS '메모';


/* PostgreSQL database dump complete */
