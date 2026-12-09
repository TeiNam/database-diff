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
AS $function$ SELECT p * 2 $function$;

/* Table : Orders */
CREATE TABLE "s"."Orders" (
    "Id" integer NOT NULL,
    "Note" text,
    CONSTRAINT "Orders_pkey" PRIMARY KEY ("Id")
);


/* Table : orders */
CREATE TABLE "s"."orders" (
    "id" integer NOT NULL,
    "note" integer,
    CONSTRAINT "orders_pkey" PRIMARY KEY (id)
);


/* PostgreSQL database dump complete */
