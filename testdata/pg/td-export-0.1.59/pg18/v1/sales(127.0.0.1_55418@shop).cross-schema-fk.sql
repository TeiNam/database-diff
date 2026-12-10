/* Cross-schema : sales — 모든 스키마 파일을 실행한 뒤 실행 */
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SET search_path = '';

ALTER TABLE "sales"."orders" ADD CONSTRAINT "orders_customer_id_fkey" FOREIGN KEY (customer_id) REFERENCES public.customers(customer_id);
