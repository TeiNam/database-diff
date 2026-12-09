/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : c */
CREATE TABLE "s"."c" (
    "id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME "s"."c_id_seq" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1),
    "p_id" integer NOT NULL,
    "label" text,
    CONSTRAINT "c_pkey" PRIMARY KEY (id)
);
CREATE INDEX ix_c_p ON s.c USING btree (p_id);
COMMENT ON TABLE "s"."c" IS '자식';


/* Table : p */
CREATE TABLE "s"."p" (
    "id" integer NOT NULL,
    CONSTRAINT "p_pkey" PRIMARY KEY (id)
);


/* Foreign Keys */
ALTER TABLE "s"."c" ADD CONSTRAINT "c_p_id_fkey" FOREIGN KEY (p_id) REFERENCES s.p(id);

/* PostgreSQL database dump complete */
