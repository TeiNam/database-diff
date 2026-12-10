public 
=============

## Table List
- [categories (상품 분류 (계층형))](#categories)
 - [customers (고객 마스터 (회원))](#customers)
 - [favorites (찜 목록)](#favorites)
 - [products (판매 상품)](#products)
 - [v_active_products (판매 중인 상품)](#v_active_products)
 
## categories
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|상품 분류 (계층형)|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|category_id|integer|NO||||PRI|auto_increment||
|parent_id|integer|YES|NULL|||MUL|||
|name|character varying(50)|NO|||||||
|slug|character varying(60)|NO||||UNI|||
|sort_order|smallint|NO|||||||

**Index**
- [Unique]uq_categories_parent_name(parent_id, name)
- [Unique]ux_categories_slug(slug)

**Constraint**
- categories_parent_id_fkey FOREIGN KEY (parent_id) Reference categories.category_id ON DELETE SET NULL ON UPDATE NO ACTION

 
## customers
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|고객 마스터 (회원)|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|customer_id|bigint|NO||||PRI|auto_increment|고객 ID (IDENTITY ALWAYS)|
|username|public.citext|NO||||UNI||로그인 ID (대소문자 무시)|
|email|character varying(255)|NO|||||||
|display_name|character varying(100)|NO||||||고객 이름|
|phone|character varying(100)|YES|NULL|||||휴대전화 번호 (E.164 형식)|
|status|public.user_status|NO|'active'::public.user_status||||||
|country_code|character(2)|YES|'KR'::bpchar||||||
|shipping_address|public.address|YES|NULL||||||
|tags|text[]|NO|'{}'::text[]||||||
|preferences|jsonb|NO|'{}'::jsonb|||MUL||고객 환경설정 JSON<br>예: {"lang": "ko"} - it's optional|
|last_login_ip|inet|YES|NULL||||||
|is_verified|boolean|NO|false||||||
|birth_date|date|YES|NULL||||||
|signup_date|date|NO|CURRENT_DATE||||||
|created_at|timestamp with time zone|NO|now()|||MUL|||
|updated_at|timestamp without time zone|YES|NULL||||||
|marketing_opt_in|boolean|NO|false||||||

**Index**
- [Normal]ix_customers_created_at(created_at DESC)
- [GIN]ix_customers_preferences(preferences)
- [Unique]uq_customers_username(username)
- [Unique]ux_customers_email_lower(lower((email)::text))

 
## favorites
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|찜 목록|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|customer_id|bigint|NO||||PRI|||
|product_id|integer|NO||||PRI|||
|added_at|timestamp with time zone|NO|now()||||||

**Constraint**
- wishlists_customer_id_fkey FOREIGN KEY (customer_id) Reference customers.customer_id ON DELETE CASCADE ON UPDATE NO ACTION
- wishlists_product_id_fkey FOREIGN KEY (product_id) Reference products.product_id ON DELETE CASCADE ON UPDATE NO ACTION

 
## products
**Information**
|Table type|Engine|Row format|Collate|Comment|
|---|---|---|---|---|
|BASE TABLE|||en_US.utf8|판매 상품|

**Columns**
|Name|Type|Nullable|Default|Charset|Collation|Key|Extra|Comment|
|---|---|---|---|---|---|---|---|---|
|product_id|integer|NO|nextval('public.products_product_id_seq'::regclass)|||PRI|auto_increment||
|public_id|uuid|NO|gen_random_uuid()||||||
|category_id|integer|YES|NULL|||MUL|||
|sku|character varying(40)|NO||||UNI|||
|name|character varying(200)|NO|||||||
|description|text|NO|||||||
|price|numeric(12,2)|NO||||MUL||판매가 (원)|
|cost|numeric(12,2)|YES|NULL||||||
|stock_qty|bigint|NO|0||||||
|attributes|json|YES|NULL||||||
|thumbnail|bytea|YES|NULL||||||
|related_ids|integer[]|YES|NULL||||||
|is_active|boolean|NO|true||||||
|created_at|timestamp with time zone|NO|now()||||||

**Index**
- [Normal]ix_products_active_price(price) WHERE is_active
- [Normal]ix_products_category_covering(category_id) INCLUDE (name, price)
- [Normal]ix_products_category_price(category_id, price DESC NULLS LAST)
- [Unique]ux_products_sku(sku)

**Constraint**
- products_category_id_fkey FOREIGN KEY (category_id) Reference categories.category_id ON DELETE SET NULL ON UPDATE NO ACTION

 
## v_active_products
**Information**
|Table type|Charset|Collate|
|---|---|---|
|VIEW|||

**View Create SQL**

```sql
 SELECT p.product_id,
    p.sku,
    p.name,
    p.price,
    c.name AS category_name
   FROM public.products p
     LEFT JOIN public.categories c ON c.category_id = p.category_id
  WHERE p.is_active;
```
 
