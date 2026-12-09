/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Table : t */
CREATE TABLE "s"."t" (
    "id" integer NOT NULL,
    "name" text,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);


/* Table : v1 */
CREATE VIEW "s"."v1" AS
 SELECT id,
    name,
    upper(name) AS upper_name
   FROM s.t;
COMMENT ON VIEW "s"."v1" IS '이름 목록';


/* Table : v2 */
CREATE VIEW "s"."v2" AS
 SELECT id
   FROM s.v1;


/* PostgreSQL database dump complete */
