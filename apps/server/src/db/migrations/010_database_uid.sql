-- 스키마 v10: Database 고유 식별자(uid). 인스턴스 사이에서 Database 를 내보내고 가져올 때 이름이 아니라 uid 로 같은 Database 를 찾는다.
-- ADD COLUMN 에는 UNIQUE 를 붙일 수 없어 기본값 '' 으로 추가한 뒤 기존 행을 채우고 UNIQUE 인덱스를 만든다. uid 는 소문자 hex 32자다
ALTER TABLE databases ADD COLUMN uid TEXT NOT NULL DEFAULT '';
UPDATE databases SET uid = lower(hex(randomblob(16)));
CREATE UNIQUE INDEX ux_databases_uid ON databases (uid);
