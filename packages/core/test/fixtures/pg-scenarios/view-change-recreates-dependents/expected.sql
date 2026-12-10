-- [~] VIEW v2
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v2";

-- [~] VIEW v1
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "s"."v1";

-- [~] VIEW v1
CREATE VIEW "s"."v1" AS
 SELECT id,
    name,
    upper(name) AS upper_name
   FROM s.t;

-- [~] VIEW v1
SET client_encoding = 'UTF8';
COMMENT ON VIEW "s"."v1" IS '이름 목록';

-- [~] VIEW v2
CREATE VIEW "s"."v2" AS
 SELECT id
   FROM s.v1;
