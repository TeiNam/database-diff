/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE SEQUENCE "s"."q" AS integer START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "id2" integer DEFAULT nextval('s.q'::regclass),
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
ALTER SEQUENCE "s"."q" OWNED BY "s"."t"."id2";


/* PostgreSQL database dump complete */
