-- [~] VIEW v
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v";

-- [~] FUNCTION f(integer)
DROP FUNCTION "s"."f"(integer);

-- [~] FUNCTION f(integer)
SET check_function_bodies = false;
CREATE OR REPLACE FUNCTION s.f(p integer)
 RETURNS bigint
 LANGUAGE sql
 IMMUTABLE
AS $function$
    SELECT (p + 1)::bigint
$function$;

-- [~] VIEW v
CREATE VIEW "s"."v" AS
 SELECT s.f(1) AS x;
