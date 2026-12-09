-- [~] FUNCTION f(integer)
SET check_function_bodies = false;
CREATE OR REPLACE FUNCTION s.f(p integer)
 RETURNS integer
 LANGUAGE sql
 IMMUTABLE
AS $function$
    SELECT p + 2
$function$;
