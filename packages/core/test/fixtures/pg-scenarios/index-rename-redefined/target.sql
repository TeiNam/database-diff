/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "a" integer,
    "b" integer,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
CREATE INDEX ix_new ON s.t USING btree (a, b);
CREATE UNIQUE INDEX ux_b ON s.t USING btree (b);


/* PostgreSQL database dump complete */
