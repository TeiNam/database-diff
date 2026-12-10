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
AS $function$ SELECT p $function$;
CREATE OR REPLACE FUNCTION s.f(p text)
 RETURNS text
 LANGUAGE sql
AS $function$ SELECT p $function$;

/* Table : Orders */
CREATE TABLE "s"."Orders" (
    "Id" integer NOT NULL,
    CONSTRAINT "Orders_pkey" PRIMARY KEY ("Id")
);


/* Table : orders */
CREATE TABLE "s"."orders" (
    "id" integer NOT NULL,
    CONSTRAINT "orders_pkey" PRIMARY KEY (id)
);


