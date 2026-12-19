-- Phase 7: accounting connections (Sage Business Cloud Accounting SA, Xero) and our own
-- SARS tax invoices and credit notes.

-- Connection details. Secrets are sealed with ENCRYPTION_KEY before they get here.
alter table accounting_connections add column username_enc bytea;   -- Sage SA login
alter table accounting_connections add column password_enc bytea;   -- Sage SA password
alter table accounting_connections add column company_name text;
alter table accounting_connections add column oauth_state text;      -- Xero connect in progress
alter table accounting_connections add column last_error text;
alter table accounting_connections add column last_sync_counts jsonb;
alter table accounting_connections drop constraint if exists accounting_connections_status_check;
alter table accounting_connections add constraint accounting_connections_status_check
  check (status in ('disconnected','connecting','connected','error'));
create unique index accounting_oauth_state on accounting_connections (oauth_state) where oauth_state is not null;

-- Where each order is in the accounting system. The order's own status never waits on it.
alter table orders add column accounting_status text not null default 'not_sent'
  check (accounting_status in ('not_sent','pending','sent','invoiced','failed','not_connected'));
alter table orders add column accounting_invoice_ref text;
alter table orders add column accounting_error text;

-- Our own tax invoices: details that must be on the document, and the link to credit notes.
alter table invoices add column customer_account_id uuid references customer_accounts(id);
alter table invoices add column pdf_sha256 text;
create unique index invoices_one_per_order on invoices (order_id) where order_id is not null;
alter table credit_notes add column reason text not null default '';
alter table credit_notes add column subtotal_cents bigint not null default 0;
alter table credit_notes add column vat_cents bigint not null default 0;

-- Gap-free numbering: one counter row per supplier and document kind, taken with a row lock
-- inside the transaction that issues the document. A rolled-back issue gives the number back.
create table document_counters (
  supplier_id uuid not null references suppliers(id) on delete cascade,
  kind text not null check (kind in ('invoice','credit_note')),
  last_number bigint not null default 0,
  primary key (supplier_id, kind)
);
select voxen_enable_tenant_rls('document_counters');

-- Issued documents never change (0001 already forbids it). This version still lets a whole
-- supplier be deleted (the cascade), which the privacy tools need after the retention period.
drop trigger invoices_immutable on invoices;
drop trigger credit_notes_immutable on credit_notes;
create or replace function voxen_immutable() returns trigger language plpgsql as $$
begin
  if tg_op = 'DELETE' and pg_trigger_depth() > 1 then
    return old; -- cascade from deleting the whole supplier
  end if;
  raise exception '% rows are immutable once issued', tg_table_name using errcode = 'P0001';
end $$;
create trigger invoices_immutable before update or delete on invoices
  for each row execute function voxen_immutable();
create trigger credit_notes_immutable before update or delete on credit_notes
  for each row execute function voxen_immutable();

-- Sync lookups.
create index customer_accounts_external on customer_accounts (supplier_id, external_ref) where external_ref is not null;
create index products_external on products (supplier_id, external_ref) where external_ref is not null;

-- New task type for staff: the accounting system refused or is down.
alter table tasks drop constraint tasks_type_check;
alter table tasks add constraint tasks_type_check check (type in (
  'callback','message','quote_request','credit_request','new_lead',
  'order_change','unconfirmed_order','order_hold','accounting'));
