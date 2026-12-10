-- [~] VIEW v
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v";

-- [~] FUNCTION f(integer)
-- 지우고 다시 만들면 EXECUTE 권한이 처음 상태로 돌아갑니다(새 함수·프로시저는 PUBLIC 이 EXECUTE 할 수 있습니다) — td-export 는 권한을 내지 않으니 REVOKE·GRANT 를 따로 다시 하세요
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
