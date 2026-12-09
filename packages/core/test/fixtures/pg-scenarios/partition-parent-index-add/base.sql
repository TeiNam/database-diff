/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : ev */
CREATE TABLE "s"."ev" (
    "id" integer NOT NULL,
    "ts" date NOT NULL
) PARTITION BY RANGE (ts);
CREATE TABLE "s"."ev_1" PARTITION OF "s"."ev" FOR VALUES FROM ('2026-01-01') TO ('2026-02-01');


