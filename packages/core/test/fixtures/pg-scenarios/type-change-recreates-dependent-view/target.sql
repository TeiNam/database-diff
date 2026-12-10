/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "amount" numeric(12,2),
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* Table : u */
CREATE TABLE "s"."u" (
    "id" integer NOT NULL
);


/* Table : v_amount */
CREATE VIEW "s"."v_amount" AS
 SELECT id,
    amount
   FROM s.t;


/* Table : v_total */
CREATE VIEW "s"."v_total" AS
 SELECT sum(amount) AS total
   FROM s.v_amount;
COMMENT ON VIEW "s"."v_total" IS '합계';


/* Table : v_u */
CREATE VIEW "s"."v_u" AS
 SELECT id
   FROM s.u;


/* PostgreSQL database dump complete */
