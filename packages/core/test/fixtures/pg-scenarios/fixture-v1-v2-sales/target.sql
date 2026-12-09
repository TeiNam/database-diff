/* Database : sales */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';
SET check_function_bodies = false;
CREATE SCHEMA IF NOT EXISTS "sales";

/* Extensions, Types, Sequences & Functions */
CREATE SEQUENCE "sales"."order_no_seq" AS bigint START WITH 100000 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1;
CREATE SEQUENCE "sales"."orders_order_id_seq" AS bigint START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1;
CREATE TYPE "sales"."order_status" AS ENUM ('pending', 'paid', 'shipped', 'cancelled', 'refunded');
CREATE DOMAIN "sales"."money_amount" AS numeric(12,2) CONSTRAINT "chk_money_amount_nonneg" CHECK ((VALUE >= (0)::numeric));
CREATE OR REPLACE FUNCTION sales.fn_order_total(p_order_id bigint)
 RETURNS numeric
 LANGUAGE plpgsql
 STABLE
AS $function$
DECLARE
    v_total numeric;
BEGIN
    SELECT COALESCE(sum(line_total), 0)
      INTO v_total
      FROM sales.order_items
     WHERE order_id = p_order_id;
    RETURN v_total;
END;
$function$;
CREATE OR REPLACE PROCEDURE sales.sp_cancel_order(IN p_order_id bigint, IN p_reason text DEFAULT NULL::text)
 LANGUAGE plpgsql
AS $procedure$
BEGIN
    UPDATE sales.orders
       SET status = 'cancelled',
           memo = COALESCE(p_reason, memo)
     WHERE order_id = p_order_id;
END;
$procedure$;

/* Table : order_events */
CREATE TABLE "sales"."order_events" (
    "event_id" uuid NOT NULL DEFAULT gen_random_uuid(),
    "order_id" bigint NOT NULL,
    "occurred_at" timestamp with time zone NOT NULL,
    "event_type" character varying(30) NOT NULL,
    "payload" jsonb,
    CONSTRAINT "order_events_pkey" PRIMARY KEY (event_id, occurred_at)
) PARTITION BY RANGE (occurred_at);
CREATE TABLE "sales"."order_events_2026_11" PARTITION OF "sales"."order_events" FOR VALUES FROM ('2026-11-01 00:00:00+00') TO ('2026-12-01 00:00:00+00');
CREATE TABLE "sales"."order_events_2026_12" PARTITION OF "sales"."order_events" FOR VALUES FROM ('2026-12-01 00:00:00+00') TO ('2027-01-01 00:00:00+00');
CREATE TABLE "sales"."order_events_2027_01" PARTITION OF "sales"."order_events" FOR VALUES FROM ('2027-01-01 00:00:00+00') TO ('2027-02-01 00:00:00+00');
CREATE INDEX order_events_2026_11_order_id_occurred_at_idx ON sales.order_events_2026_11 USING btree (order_id, occurred_at DESC);
CREATE INDEX order_events_2026_12_order_id_occurred_at_idx ON sales.order_events_2026_12 USING btree (order_id, occurred_at DESC);
CREATE INDEX order_events_2027_01_order_id_occurred_at_idx ON sales.order_events_2027_01 USING btree (order_id, occurred_at DESC);
CREATE INDEX ix_order_events_order ON sales.order_events USING btree (order_id, occurred_at DESC);
COMMENT ON TABLE "sales"."order_events" IS '주문 이벤트 (월별 파티션)';


/* Table : order_items */
CREATE TABLE "sales"."order_items" (
    "order_id" bigint NOT NULL,
    "line_no" smallint NOT NULL,
    "product_id" integer NOT NULL,
    "quantity" integer NOT NULL,
    "unit_price" numeric(12,2) NOT NULL,
    "line_total" numeric(14,2) GENERATED ALWAYS AS (((quantity)::numeric * unit_price)) STORED,
    CONSTRAINT "order_items_pkey" PRIMARY KEY (order_id, line_no),
    CONSTRAINT "chk_order_items_unit_price" CHECK ((unit_price >= (0)::numeric)),
    CONSTRAINT "order_items_quantity_check" CHECK ((quantity > 0))
);
COMMENT ON TABLE "sales"."order_items" IS '주문 상세';
COMMENT ON COLUMN "sales"."order_items"."line_total" IS '수량 x 단가 (생성 컬럼)';


/* Table : orders */
CREATE TABLE "sales"."orders" (
    "order_id" bigint NOT NULL DEFAULT nextval('sales.orders_order_id_seq'::regclass),
    "order_no" bigint NOT NULL DEFAULT nextval('sales.order_no_seq'::regclass),
    "customer_id" bigint NOT NULL,
    "status" sales.order_status NOT NULL DEFAULT 'pending'::sales.order_status,
    "currency" character(3) NOT NULL DEFAULT 'KRW'::bpchar,
    "total_amount" sales.money_amount NOT NULL DEFAULT 0,
    "discount_rate" numeric(5,4) NOT NULL DEFAULT 0,
    "ordered_at" timestamp with time zone NOT NULL DEFAULT now(),
    "expires_on" date NOT NULL DEFAULT (CURRENT_DATE + 30),
    "delivery_window" interval,
    "preferred_time" time without time zone,
    "memo" text,
    "metadata" jsonb,
    CONSTRAINT "orders_pkey" PRIMARY KEY (order_id),
    CONSTRAINT "uq_orders_order_no" UNIQUE (order_no),
    CONSTRAINT "orders_discount_rate_check" CHECK (((discount_rate >= (0)::numeric) AND (discount_rate <= (1)::numeric)))
);
CREATE INDEX ix_orders_customer_ordered ON sales.orders USING btree (customer_id, ordered_at DESC);
CREATE INDEX ix_orders_pending ON sales.orders USING btree (ordered_at) WHERE (status = 'pending'::sales.order_status);
CREATE INDEX ix_orders_metadata ON sales.orders USING gin (metadata jsonb_path_ops);
ALTER SEQUENCE "sales"."orders_order_id_seq" OWNED BY "sales"."orders"."order_id";
COMMENT ON TABLE "sales"."orders" IS '주문 헤더';
COMMENT ON COLUMN "sales"."orders"."order_no" IS '주문 번호 (sales.order_no_seq)';
COMMENT ON COLUMN "sales"."orders"."expires_on" IS '결제 기한 (주문일 + 30일)';


/* Table : payments */
CREATE TABLE "sales"."payments" (
    "payment_id" uuid NOT NULL DEFAULT gen_random_uuid(),
    "order_id" bigint NOT NULL,
    "refund_of_payment_id" uuid,
    "amount" sales.money_amount NOT NULL,
    "method" character varying(20) NOT NULL,
    "paid_at" timestamp with time zone,
    "raw_response" jsonb,
    "approved_by_ip" inet,
    CONSTRAINT "payments_pkey" PRIMARY KEY (payment_id)
);
COMMENT ON TABLE "sales"."payments" IS '결제 내역';


/* Table : shipments */
CREATE TABLE "sales"."shipments" (
    "shipment_id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME "sales"."shipments_shipment_id_seq" START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 9223372036854775807 CACHE 1),
    "order_id" bigint NOT NULL,
    "carrier" character varying(30) NOT NULL,
    "tracking_no" character varying(50),
    "shipped_at" timestamp with time zone,
    "delivered_at" timestamp with time zone,
    CONSTRAINT "shipments_pkey" PRIMARY KEY (shipment_id),
    CONSTRAINT "chk_shipments_delivered_after_shipped" CHECK (((delivered_at IS NULL) OR (delivered_at >= shipped_at)))
);
CREATE INDEX ix_shipments_order ON sales.shipments USING btree (order_id);
COMMENT ON TABLE "sales"."shipments" IS '배송 정보';


/* Table : mv_daily_sales */
CREATE MATERIALIZED VIEW "sales"."mv_daily_sales" AS
 SELECT date_trunc('day'::text, ordered_at)::date AS sales_date,
    count(*) AS order_count,
    sum(total_amount::numeric) AS revenue
   FROM sales.orders o
  WHERE status <> 'cancelled'::sales.order_status
  GROUP BY (date_trunc('day'::text, ordered_at)::date)
WITH NO DATA;
CREATE UNIQUE INDEX ux_mv_daily_sales_date ON sales.mv_daily_sales USING btree (sales_date);
COMMENT ON MATERIALIZED VIEW "sales"."mv_daily_sales" IS '일별 매출 집계';


/* Table : v_order_summary */
CREATE VIEW "sales"."v_order_summary" AS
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


/* Foreign Keys */
ALTER TABLE "sales"."order_events" ADD CONSTRAINT "order_events_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE;
ALTER TABLE "sales"."order_items" ADD CONSTRAINT "order_items_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE;
ALTER TABLE "sales"."payments" ADD CONSTRAINT "payments_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE RESTRICT;
ALTER TABLE "sales"."payments" ADD CONSTRAINT "payments_refund_of_payment_id_fkey" FOREIGN KEY (refund_of_payment_id) REFERENCES sales.payments(payment_id) DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE "sales"."shipments" ADD CONSTRAINT "shipments_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE;

/* PostgreSQL database dump complete */
