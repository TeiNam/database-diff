-- [~] TYPE e
-- 새 enum 값은 이 문장을 커밋한 뒤에야 쓸 수 있습니다 — 한 트랜잭션으로 묶어 실행하면 그 값을 쓰는 뒤 문장이 실패합니다
ALTER TYPE "s"."e" ADD VALUE 'w' BEFORE 'a';

-- [~] TYPE e
-- 새 enum 값은 이 문장을 커밋한 뒤에야 쓸 수 있습니다 — 한 트랜잭션으로 묶어 실행하면 그 값을 쓰는 뒤 문장이 실패합니다
ALTER TYPE "s"."e" ADD VALUE 'v' AFTER 'w';
