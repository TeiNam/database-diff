/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : c */
CREATE TABLE "s"."c" (
    "id" integer NOT NULL,
    "p_id" integer,
    CONSTRAINT "c_pkey" PRIMARY KEY (id)
);


/* Table : p */
CREATE TABLE "s"."p" (
    "id" integer NOT NULL,
    CONSTRAINT "p_pkey" PRIMARY KEY (id)
);


/* Foreign Keys */
ALTER TABLE "s"."c" ADD CONSTRAINT "c_p_id_fkey" FOREIGN KEY (p_id) REFERENCES s.p(id) ON DELETE RESTRICT;

/* PostgreSQL database dump complete */
