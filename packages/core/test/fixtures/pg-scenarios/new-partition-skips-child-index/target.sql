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
CREATE TABLE "s"."ev_2" PARTITION OF "s"."ev" FOR VALUES FROM ('2026-02-01') TO ('2026-03-01');
CREATE INDEX ev_1_ts_idx ON s.ev_1 USING btree (ts);
CREATE INDEX ev_2_ts_idx ON s.ev_2 USING btree (ts);
CREATE INDEX ix_ev_ts ON s.ev USING btree (ts);


/* PostgreSQL database dump complete */
