/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "amount" bigint,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* Table : m */
CREATE MATERIALIZED VIEW "s"."m" AS
 SELECT id,
    amount
   FROM s.t
WITH NO DATA;
CREATE UNIQUE INDEX ux_m_id ON s.m USING btree (id);
COMMENT ON MATERIALIZED VIEW "s"."m" IS '집계';


/* Table : m2 */
CREATE MATERIALIZED VIEW "s"."m2" AS
 SELECT count(*) AS n
   FROM s.t
WITH NO DATA;



/* PostgreSQL database dump complete */
