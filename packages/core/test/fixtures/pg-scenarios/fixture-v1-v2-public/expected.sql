-- [~] VIEW v_active_products
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "public"."v_active_products";

-- [>] TABLE favorites
ALTER TABLE "public"."wishlists" RENAME TO "favorites";

-- [~] TABLE customers
ALTER TABLE "public"."customers" RENAME COLUMN "full_name" TO "display_name";

-- [~] TABLE products
ALTER INDEX "public"."ix_products_category_incl" RENAME TO "ix_products_category_covering";

-- [~] FUNCTION fn_product_display_name(character varying, character varying)
SET check_function_bodies = false;
CREATE OR REPLACE FUNCTION public.fn_product_display_name(p_sku character varying, p_name character varying)
 RETURNS text
 LANGUAGE sql
 IMMUTABLE
AS $function$
    SELECT upper(p_sku) || ' / ' || p_name
$function$;

-- [~] TABLE categories
ALTER TABLE "public"."categories" ALTER COLUMN "sort_order" DROP DEFAULT;

-- [~] TABLE categories
ALTER TABLE "public"."categories" ADD CONSTRAINT "uq_categories_parent_name" UNIQUE (parent_id, name);

-- [~] TABLE customers
ALTER TABLE "public"."customers" DROP CONSTRAINT "chk_customers_birth_date";

-- [~] TABLE customers
DROP INDEX "public"."ix_customers_signup_date";

-- [~] TABLE customers
ALTER TABLE "public"."customers" ALTER COLUMN "phone" TYPE character varying(100);

-- [~] TABLE customers
ALTER TABLE "public"."customers" ALTER COLUMN "country_code" DROP NOT NULL;

-- [~] TABLE customers
ALTER TABLE "public"."customers" ADD COLUMN "marketing_opt_in" boolean NOT NULL DEFAULT false;

-- [~] TABLE customers
CREATE INDEX ix_customers_created_at ON public.customers USING btree (created_at DESC);

-- [~] TABLE customers
SET client_encoding = 'UTF8';
COMMENT ON TABLE "public"."customers" IS '고객 마스터 (회원)';

-- [~] TABLE customers
SET client_encoding = 'UTF8';
COMMENT ON COLUMN "public"."customers"."phone" IS '휴대전화 번호 (E.164 형식)';

-- [~] TABLE products
ALTER TABLE "public"."products" DROP CONSTRAINT "products_public_id_key";

-- [~] TABLE products
ALTER TABLE "public"."products" DROP COLUMN "weight_grams";

-- [~] TABLE products
ALTER TABLE "public"."products" ALTER COLUMN "description" SET NOT NULL;

-- [~] TABLE products
ALTER TABLE "public"."products" ALTER COLUMN "stock_qty" DROP DEFAULT;

-- [~] TABLE products
-- 자동 형변환이 없으면 USING 식을 붙여야 합니다
ALTER TABLE "public"."products" ALTER COLUMN "stock_qty" TYPE bigint;

-- [~] TABLE products
ALTER TABLE "public"."products" ALTER COLUMN "stock_qty" SET DEFAULT 0;

-- [~] TABLE products
ALTER TABLE "public"."products" ADD CONSTRAINT "chk_products_cost_nonneg" CHECK ((cost >= (0)::numeric));

-- [~] VIEW v_active_products
CREATE VIEW "public"."v_active_products" AS
 SELECT p.product_id,
    p.sku,
    p.name,
    p.price,
    c.name AS category_name
   FROM public.products p
     LEFT JOIN public.categories c ON c.category_id = p.category_id
  WHERE p.is_active;

-- [~] VIEW v_active_products
SET client_encoding = 'UTF8';
COMMENT ON VIEW "public"."v_active_products" IS '판매 중인 상품';

-- [-] TABLE legacy_notes
DROP TABLE "public"."legacy_notes";
