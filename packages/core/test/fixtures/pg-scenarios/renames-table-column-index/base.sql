/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : old_t */
CREATE TABLE "s"."old_t" (
    "id" integer NOT NULL,
    "old_c" text,
    "x" integer,
    "y" text,
    CONSTRAINT "old_t_pkey" PRIMARY KEY (id)
);
CREATE INDEX ix_old ON s.old_t USING btree (old_c);


