-- v2 마이그레이션: v1-setup.sql 위에 흔한 스키마 변경을 적용한다
-- 실행: psql -v ON_ERROR_STOP=1 -U postgres -d shop -f v2-migration.sql
-- PostgreSQL 13 ~ 18 에서 같은 스크립트로 돈다 (ALTER TYPE ... ADD VALUE 를 트랜잭션 안에서 쓰므로 PG 12+).

\set ON_ERROR_STOP on
BEGIN;

-- 1. 컬럼 추가 (기본값 포함)
ALTER TABLE public.customers ADD COLUMN marketing_opt_in boolean NOT NULL DEFAULT false;

-- 2. 컬럼 삭제
ALTER TABLE public.products DROP COLUMN weight_grams;

-- 3. 컬럼 타입 변경: varchar(50) -> varchar(100), integer -> bigint
ALTER TABLE public.customers ALTER COLUMN phone TYPE varchar(100);
ALTER TABLE public.products ALTER COLUMN stock_qty TYPE bigint;

-- 4. 기본값 설정 / 제거
ALTER TABLE sales.orders ALTER COLUMN currency SET DEFAULT 'KRW';
ALTER TABLE public.categories ALTER COLUMN sort_order DROP DEFAULT;

-- 5. NOT NULL 설정 / 해제
ALTER TABLE public.products ALTER COLUMN description SET NOT NULL;
ALTER TABLE public.customers ALTER COLUMN country_code DROP NOT NULL;

-- 6. 컬럼 이름 변경 (자동 이름 CHECK customers_full_name_check 는 이름이 그대로 남는다)
ALTER TABLE public.customers RENAME COLUMN full_name TO display_name;

-- 7. 테이블 이름 변경 (wishlists_pkey 등 제약 이름은 그대로 남는다)
ALTER TABLE public.wishlists RENAME TO favorites;

-- 8. 인덱스 추가 / 삭제
CREATE INDEX ix_customers_created_at ON public.customers (created_at DESC);
DROP INDEX public.ix_customers_signup_date;

-- 9. 인덱스 이름 변경
ALTER INDEX public.ix_products_category_incl RENAME TO ix_products_category_covering;

-- 10. CHECK 추가 / 삭제
ALTER TABLE public.products ADD CONSTRAINT chk_products_cost_nonneg CHECK (cost >= 0);
ALTER TABLE public.customers DROP CONSTRAINT chk_customers_birth_date;

-- 11. UNIQUE 추가 / 삭제
ALTER TABLE public.categories ADD CONSTRAINT uq_categories_parent_name UNIQUE (parent_id, name);
ALTER TABLE public.products DROP CONSTRAINT products_public_id_key;

-- 12. FK 의 ON DELETE 동작 변경: CASCADE -> RESTRICT (같은 이름으로 다시 만든다)
ALTER TABLE sales.payments
    DROP CONSTRAINT payments_order_id_fkey,
    ADD CONSTRAINT payments_order_id_fkey
        FOREIGN KEY (order_id) REFERENCES sales.orders (order_id) ON DELETE RESTRICT;

-- 13. enum 값 추가
ALTER TYPE sales.order_status ADD VALUE 'refunded';

-- 14. 뷰 정의 변경 (컬럼은 끝에만 덧붙일 수 있다)
CREATE OR REPLACE VIEW sales.v_order_summary AS
SELECT o.order_id,
       o.order_no,
       o.customer_id,
       c.display_name AS customer_name,
       o.status,
       o.total_amount,
       count(i.line_no) AS item_count,
       o.ordered_at
FROM sales.orders o
JOIN public.customers c ON c.customer_id = o.customer_id
LEFT JOIN sales.order_items i ON i.order_id = o.order_id
GROUP BY o.order_id, c.display_name;

-- 15. 함수 본문 변경
CREATE OR REPLACE FUNCTION public.fn_product_display_name(p_sku varchar, p_name varchar)
RETURNS text
LANGUAGE sql
IMMUTABLE
AS $$
    SELECT upper(p_sku) || ' / ' || p_name
$$;

-- 16. 파티션 추가
CREATE TABLE sales.order_events_2027_01 PARTITION OF sales.order_events
    FOR VALUES FROM ('2027-01-01 00:00:00+00') TO ('2027-02-01 00:00:00+00');

-- 17. 테이블 주석 / 컬럼 주석 변경
COMMENT ON TABLE public.customers IS '고객 마스터 (회원)';
COMMENT ON COLUMN public.customers.phone IS '휴대전화 번호 (E.164 형식)';

-- 18. 새 테이블
CREATE TABLE sales.shipments (
    shipment_id  bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    order_id     bigint NOT NULL REFERENCES sales.orders (order_id) ON DELETE CASCADE,
    carrier      varchar(30) NOT NULL,
    tracking_no  varchar(50),
    shipped_at   timestamptz,
    delivered_at timestamptz,
    CONSTRAINT chk_shipments_delivered_after_shipped
        CHECK (delivered_at IS NULL OR delivered_at >= shipped_at)
);
CREATE INDEX ix_shipments_order ON sales.shipments (order_id);
COMMENT ON TABLE sales.shipments IS '배송 정보';

-- 19. 테이블 삭제
DROP TABLE public.legacy_notes;

COMMIT;
