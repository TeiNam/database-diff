/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer CONSTRAINT "nn_id" NOT NULL,
    "a" integer CONSTRAINT "nn_a2" NOT NULL,
    "b" integer NOT NULL,
    "c" integer NOT NULL,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* PostgreSQL database dump complete */
