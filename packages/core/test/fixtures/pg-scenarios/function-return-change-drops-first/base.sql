/* Database : s */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "s";

/* Extensions, Types, Sequences & Functions */
CREATE OR REPLACE FUNCTION s.f(p integer)
 RETURNS integer
 LANGUAGE sql
 IMMUTABLE
AS $function$
    SELECT p + 1
$function$;

/* Table : v */
CREATE VIEW "s"."v" AS
 SELECT s.f(1) AS x;


