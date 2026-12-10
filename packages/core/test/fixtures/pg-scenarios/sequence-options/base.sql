/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE SEQUENCE "s"."q1" AS integer START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;
CREATE SEQUENCE "s"."q3" AS bigint START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1;
CREATE SEQUENCE "s"."q4" AS integer START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 CACHE 1;

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "old_n" integer DEFAULT nextval('s.q4'::regclass),
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);
ALTER SEQUENCE "s"."q4" OWNED BY "s"."t"."old_n";


