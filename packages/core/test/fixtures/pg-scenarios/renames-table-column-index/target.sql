/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : new_t */
CREATE TABLE "s"."new_t" (
    "id" integer NOT NULL,
    "new_c" text,
    "y" integer,
    "x" text,
    CONSTRAINT "old_t_pkey" PRIMARY KEY (id)
);
CREATE INDEX ix_new ON s.new_t USING btree (new_c);


/* PostgreSQL database dump complete */
