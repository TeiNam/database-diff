/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE EXTENSION IF NOT EXISTS "pg_trgm" WITH SCHEMA "s" CASCADE;

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL
);


