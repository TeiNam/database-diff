/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE SEQUENCE "s"."q1" AS integer START WITH 1 INCREMENT BY 5 MINVALUE 1 MAXVALUE 2147483647 CACHE 20 CYCLE;
CREATE SEQUENCE "s"."q2" AS bigint START WITH 100 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1;

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "n" bigint DEFAULT nextval('s.q2'::regclass),
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
ALTER SEQUENCE "s"."q2" OWNED BY "s"."t"."n";


/* PostgreSQL database dump complete */
