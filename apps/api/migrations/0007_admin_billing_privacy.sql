-- Phase 8: billing, payment links, call QA reviews, privacy requests, audit detail.

-- Audit: what changed (never secrets or card data).
alter table audit_log add column detail jsonb;
create index audit_log_supplier_at on audit_log (supplier_id, at desc);

-- Subscriptions: one row per supplier, kept in step by Paystack webhooks.
alter table subscriptions add column provider_customer_ref text;
alter table subscriptions add column email_token text;
alter table subscriptions add constraint subscriptions_status_check
  check (status in ('trialing','active','past_due','cancelled'));
create unique index subscriptions_supplier on subscriptions (supplier_id);

-- Usage: minutes are billed in whole seconds; kept as seconds to avoid rounding twice.
alter table usage_records add column seconds_used bigint not null default 0;
alter table usage_records add column orders int not null default 0;

-- Payment links for cash-on-delivery / prepaid customers. Card details never reach
-- Voxen: the customer pays on Paystack's or Yoco's own page.
create table payment_links (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  order_id uuid not null references orders(id) on delete cascade,
  provider text not null check (provider in ('paystack','yoco','fake')),
  provider_ref text not null,
  url text not null,
  amount_cents bigint not null check (amount_cents > 0),
  status text not null default 'open' check (status in ('open','paid','expired','cancelled')),
  paid_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (provider, provider_ref)
);
create index payment_links_order on payment_links (order_id);
select voxen_enable_tenant_rls('payment_links');
create trigger payment_links_updated_at before update on payment_links
  for each row execute function set_updated_at();

alter table orders add column paid_at timestamptz;

-- Webhook events we've already handled (providers retry; handle each once).
create table webhook_events (
  provider text not null,
  event_id text not null,
  received_at timestamptz not null default now(),
  primary key (provider, event_id)
);

-- Automatic QA review of each finished call.
create table call_reviews (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  call_id uuid not null references calls(id) on delete cascade unique,
  reviewer text not null,            -- 'rules' or the LLM model id
  score int check (score between 0 and 100),
  issues jsonb not null default '[]',
  flagged boolean not null default false,
  status text not null default 'open' check (status in ('open','resolved','dismissed')),
  resolved_by uuid references users(id),
  resolution_note text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index call_reviews_open on call_reviews (flagged, status, created_at desc);
select voxen_enable_tenant_rls('call_reviews');
create trigger call_reviews_updated_at before update on call_reviews
  for each row execute function set_updated_at();

-- Privacy (POPIA) requests: who asked, what we did. Kept after the data is gone.
create table privacy_requests (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  kind text not null check (kind in ('lookup','erase')),
  subject_hash text not null,        -- sha256 of the phone/email, never the value itself
  actor text not null,
  summary jsonb not null default '{}',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
select voxen_enable_tenant_rls('privacy_requests');
create trigger privacy_requests_updated_at before update on privacy_requests
  for each row execute function set_updated_at();

-- Retention bookkeeping.
alter table calls add column recording_deleted_at timestamptz;
alter table calls add column transcript_deleted_at timestamptz;
alter table customer_contacts add column erased_at timestamptz;

-- New task type for flagged calls.
alter table tasks drop constraint tasks_type_check;
alter table tasks add constraint tasks_type_check check (type in (
  'callback','message','quote_request','credit_request','new_lead',
  'order_change','unconfirmed_order','order_hold','accounting','qa_review','payment'));
