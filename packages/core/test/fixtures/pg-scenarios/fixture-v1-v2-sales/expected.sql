-- [~] TABLE payments
ALTER TABLE "sales"."payments" DROP CONSTRAINT "payments_order_id_fkey";

-- [~] VIEW v_order_summary
-- 다시 만들면 이 뷰의 권한(GRANT)이 사라집니다 — td-export 는 권한을 내지 않으니 따로 다시 주세요
DROP VIEW "sales"."v_order_summary";

-- [~] TYPE order_status
-- 새 enum 값은 이 문장을 커밋한 뒤에야 쓸 수 있습니다 — 한 트랜잭션으로 묶어 실행하면 그 값을 쓰는 뒤 문장이 실패합니다
ALTER TYPE "sales"."order_status" ADD VALUE 'refunded' AFTER 'cancelled';

-- [+] TABLE shipments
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

-- [+] TABLE shipments
CREATE INDEX ix_shipments_order ON sales.shipments USING btree (order_id);

-- [+] TABLE shipments
SET client_encoding = 'UTF8';
COMMENT ON TABLE "sales"."shipments" IS '배송 정보';

-- [~] TABLE order_events
CREATE TABLE "sales"."order_events_2027_01" PARTITION OF "sales"."order_events" FOR VALUES FROM ('2027-01-01 00:00:00+00') TO ('2027-02-01 00:00:00+00');

-- [~] TABLE orders
ALTER TABLE "sales"."orders" ALTER COLUMN "currency" SET DEFAULT 'KRW'::bpchar;

-- [~] VIEW v_order_summary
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

-- [+] TABLE shipments
ALTER TABLE "sales"."shipments" ADD CONSTRAINT "shipments_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE CASCADE;

-- [~] TABLE payments
ALTER TABLE "sales"."payments" ADD CONSTRAINT "payments_order_id_fkey" FOREIGN KEY (order_id) REFERENCES sales.orders(order_id) ON DELETE RESTRICT;
