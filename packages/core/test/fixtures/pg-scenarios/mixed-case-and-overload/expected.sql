-- [~] FUNCTION f(integer)
SET check_function_bodies = false;
CREATE OR REPLACE FUNCTION s.f(p integer)
 RETURNS integer
 LANGUAGE sql
AS $function$ SELECT p * 2 $function$;

-- [~] TABLE Orders
ALTER TABLE "s"."Orders" ADD COLUMN "Note" text;

-- [~] TABLE orders
ALTER TABLE "s"."orders" ADD COLUMN "note" integer;

-- [-] FUNCTION f(text)
DROP FUNCTION "s"."f"(text);
