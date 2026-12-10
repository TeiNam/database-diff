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
    "c" integer,
    "total" integer GENERATED ALWAYS AS (((a + b) + c)) STORED,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* PostgreSQL database dump complete */
