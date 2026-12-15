-- Phase 5: WhatsApp and email confirmations, staff alerts, job queue extras.

-- Turns on tenant row-level security for a new table (same policy as 0002).
create or replace function voxen_enable_tenant_rls(t text) returns void language plpgsql as $$
begin
  execute format('alter table %I enable row level security', t);
  execute format('create policy tenant_isolation on %I using (supplier_id = current_supplier_id()) with check (supplier_id = current_supplier_id())', t);
  execute format('grant select, insert, update, delete on %I to voxen_app', t);
end $$;

-- Job queue: idempotent enqueue and a clear "gave up" marker.
alter table jobs add column dedupe_key text;
alter table jobs add column failed_at timestamptz;
create unique index jobs_dedupe on jobs (dedupe_key) where dedupe_key is not null;

-- Email fallback for customers without WhatsApp.
alter table customer_contacts add column email text;

-- Confirmation and dispatch tracking.
alter table orders add column confirmed_at timestamptz;
alter table orders add column confirmed_via text check (confirmed_via in ('whatsapp','email','staff','phone'));
alter table orders add column dispatched_at timestamptz;
-- Short reference people can read out: VX-00042.
alter table orders add column order_number bigint;
create sequence if not exists order_number_seq;
alter table orders alter column order_number set default nextval('order_number_seq');
update orders set order_number = nextval('order_number_seq') where order_number is null;
create unique index orders_number on orders (supplier_id, order_number);
grant usage on sequence order_number_seq to voxen_app;

-- Messages: both directions, with the error when a send fails.
alter table messages add column direction text not null default 'outbound' check (direction in ('outbound','inbound'));
alter table messages add column contact_id uuid references customer_contacts(id);
alter table messages add column body text;
alter table messages add column error text;
alter table messages alter column template drop not null;
create unique index messages_provider_id on messages (provider_id) where provider_id is not null;
create index messages_order on messages (order_id);

-- More task types for staff.
alter table tasks drop constraint tasks_type_check;
alter table tasks add constraint tasks_type_check check (type in (
  'callback','message','quote_request','credit_request','new_lead',
  'order_change','unconfirmed_order','order_hold'));

-- Tenant code may queue jobs (confirmations, alerts) but only read back the
-- columns it needs for idempotent enqueue, never other suppliers' payloads.
grant insert on jobs to voxen_app;
grant select (id, dedupe_key) on jobs to voxen_app;
