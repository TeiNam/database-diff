-- [+] EXTENSION citext
CREATE EXTENSION IF NOT EXISTS "citext" WITH SCHEMA "s" CASCADE;

-- [+] EXTENSION hstore
CREATE SCHEMA IF NOT EXISTS "ext";

-- [+] EXTENSION hstore
CREATE EXTENSION IF NOT EXISTS "hstore" WITH SCHEMA "ext" CASCADE;

-- [-] EXTENSION pg_trgm
-- [수동 확인 필요] 확장은 데이터베이스 전체에서 쓰므로 다른 스키마가 쓰지 않는지 확인한 뒤 지우세요
-- DROP EXTENSION "pg_trgm"
