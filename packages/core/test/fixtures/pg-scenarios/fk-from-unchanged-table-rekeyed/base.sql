/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : c */
CREATE TABLE "s"."c" (
    "id" integer NOT NULL,
    "code" text,
    CONSTRAINT "c_pkey" PRIMARY KEY (id)
);


/* Table : p */
CREATE TABLE "s"."p" (
    "id" integer NOT NULL,
    "code" text NOT NULL,
    CONSTRAINT "p_pkey" PRIMARY KEY (id),
    CONSTRAINT "p_code_key" UNIQUE (code)
);


/* Foreign Keys */
ALTER TABLE "s"."c" ADD CONSTRAINT "c_code_fkey" FOREIGN KEY (code) REFERENCES s.p(code);
