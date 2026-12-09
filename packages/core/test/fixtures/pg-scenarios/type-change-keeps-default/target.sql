/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "code" character varying(50) NOT NULL DEFAULT 'none'::character varying,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* PostgreSQL database dump complete */
