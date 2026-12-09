sales 
=============

## Table List
- [mv_daily_sales (일별 매출 집계)](#mv_daily_sales)
 - [order_events (주문 이벤트 (월별 파티션))](#order_events)
 - [order_items (주문 상세)](#order_items)
 - [orders (주문 헤더)](#orders)
 - [payments (결제 내역)](#payments)
 - [shipments (배송 정보)](#shipments)
 - [v_order_summary ()](#v_order_summary)
 
## mv_daily_sales
**Information**
|Table type|Charset|Collate|
|---|---|---|
|MATERIALIZED VIEW|||

**View Create SQL**

```sql
 SELECT date_trunc('day'::text, o.ordered_at)::date AS sales_date,
    count(*) AS order_count,
    sum(o.total_amount::numeric) AS revenue
   FROM sales.orders o
  WHERE o.status <> 'cancelled'::sales.order_status
  GROUP BY (date_trunc('day'::text, o.ordered_at)::date);
```
 
## order_events
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|주문 이벤트 (월별 파티션)|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|event_id|uuid|NO|gen_random_uuid()|||PRI|||
|order_id|bigint|NO||||MUL|||
|occurred_at|timestamp with time zone|NO||||PRI|||
|event_type|character varying(30)|NO|||||||
|payload|jsonb|YES|NULL||||||

**Index**
- [Normal]ix_order_events_order(order_id, occurred_at DESC)

**Constraint**
- order_events_order_id_fkey FOREIGN KEY (order_id) Reference orders.order_id ON DELETE CASCADE ON UPDATE NO ACTION

 
## order_items
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|주문 상세|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|order_id|bigint|NO||||PRI|||
|line_no|smallint|NO||||PRI|||
|product_id|integer|NO|||||||
|quantity|integer|NO|||||||
|unit_price|numeric(12,2)|NO|||||||
|line_total|numeric(14,2)|YES|||||STORED GENERATED ((quantity)::numeric \* unit_price)|수량 x 단가 (생성 컬럼)|

**Constraint**
- order_items_order_id_fkey FOREIGN KEY (order_id) Reference orders.order_id ON DELETE CASCADE ON UPDATE NO ACTION

 
## orders
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|주문 헤더|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|order_id|bigint|NO|nextval('sales.orders_order_id_seq'::regclass)|||PRI|auto_increment||
|order_no|bigint|NO|nextval('sales.order_no_seq'::regclass)|||UNI|auto_increment|주문 번호 (sales.order_no_seq)|
|customer_id|bigint|NO||||MUL|||
|status|sales.order_status|NO|'pending'::sales.order_status||||||
|currency|character(3)|NO|'KRW'::bpchar||||||
|total_amount|sales.money_amount|NO|0||||||
|discount_rate|numeric(5,4)|NO|0||||||
|ordered_at|timestamp with time zone|NO|now()|||MUL|||
|expires_on|date|NO|(CURRENT_DATE + 30)|||||결제 기한 (주문일 + 30일)|
|delivery_window|interval|YES|NULL||||||
|preferred_time|time without time zone|YES|NULL||||||
|memo|text|YES|NULL||||||
|metadata|jsonb|YES|NULL|||MUL|||

**Index**
- [Normal]ix_orders_customer_ordered(customer_id, ordered_at DESC)
- [GIN]ix_orders_metadata(metadata jsonb_path_ops)
- [Normal]ix_orders_pending(ordered_at) WHERE (status = 'pending'::sales.order_status)
- [Unique]uq_orders_order_no(order_no)

**Constraint**
- orders_customer_id_fkey FOREIGN KEY (customer_id) Reference public.customers.customer_id ON DELETE NO ACTION ON UPDATE NO ACTION

 
## payments
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|결제 내역|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|payment_id|uuid|NO|gen_random_uuid()|||PRI|||
|order_id|bigint|NO|||||||
|refund_of_payment_id|uuid|YES|NULL||||||
|amount|sales.money_amount|NO|||||||
|method|character varying(20)|NO|||||||
|paid_at|timestamp with time zone|YES|NULL||||||
|raw_response|jsonb|YES|NULL||||||
|approved_by_ip|inet|YES|NULL||||||

**Constraint**
- payments_order_id_fkey FOREIGN KEY (order_id) Reference orders.order_id ON DELETE RESTRICT ON UPDATE NO ACTION
- payments_refund_of_payment_id_fkey FOREIGN KEY (refund_of_payment_id) Reference payments.payment_id ON DELETE NO ACTION ON UPDATE NO ACTION

 
## shipments
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|배송 정보|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|shipment_id|bigint|NO||||PRI|auto_increment||
|order_id|bigint|NO||||MUL|||
|carrier|character varying(30)|NO|||||||
|tracking_no|character varying(50)|YES|NULL||||||
|shipped_at|timestamp with time zone|YES|NULL||||||
|delivered_at|timestamp with time zone|YES|NULL||||||

**Index**
- [Normal]ix_shipments_order(order_id)

**Constraint**
- shipments_order_id_fkey FOREIGN KEY (order_id) Reference orders.order_id ON DELETE CASCADE ON UPDATE NO ACTION

 
## v_order_summary
**Information**
|Table type|Charset|Collate|
|---|---|---|
|VIEW|||

**View Create SQL**

```sql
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
```
 
