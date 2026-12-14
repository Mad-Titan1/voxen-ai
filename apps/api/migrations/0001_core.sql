-- Voxen core schema. All money is integer cents (ZAR). All timestamps UTC.
create extension if not exists pgcrypto;
create extension if not exists pg_trgm;
create extension if not exists fuzzystrmatch;

create or replace function set_updated_at() returns trigger language plpgsql as $$
begin new.updated_at = now(); return new; end $$;

-- ---------- platform (not tenant-scoped) ----------
create table suppliers (
  id uuid primary key default gen_random_uuid(),
  name text not null,
  trading_name text,
  vat_number text,
  address text,
  timezone text not null default 'Africa/Johannesburg',
  plan text not null default 'trial',
  status text not null default 'active' check (status in ('active','suspended','closed')),
  settings jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table users (
  id uuid primary key default gen_random_uuid(),
  email text not null unique,
  name text,
  totp_secret_enc bytea,
  totp_enabled boolean not null default false,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table platform_admins (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null unique references users(id) on delete cascade,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table outbound_opt_outs (
  id uuid primary key default gen_random_uuid(),
  phone_e164 text not null unique,
  opted_out_at timestamptz not null default now(),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table jobs (
  id uuid primary key default gen_random_uuid(),
  queue text not null,
  payload jsonb not null,
  run_at timestamptz not null default now(),
  attempts int not null default 0,
  max_attempts int not null default 10,
  last_error text,
  locked_until timestamptz,
  done_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index jobs_ready on jobs (queue, run_at) where done_at is null;

-- ---------- tenant tables (every one has supplier_id) ----------
create table memberships (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  user_id uuid not null references users(id) on delete cascade,
  role text not null check (role in ('owner','sales','dispatch','accounts')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, user_id)
);

create table phone_numbers (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  e164 text not null unique,
  provider text not null,
  livekit_dispatch_rule text,
  active boolean not null default true,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table routes (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  name text not null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table route_days (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  route_id uuid not null references routes(id) on delete cascade,
  weekday smallint not null check (weekday between 1 and 7), -- ISO: 1 = Monday
  cut_off_time time not null, -- on the day before delivery
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (route_id, weekday)
);

create table price_lists (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  name text not null,
  is_default boolean not null default false,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create unique index one_default_price_list on price_lists (supplier_id) where is_default;

create table customer_accounts (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  account_code text not null,
  business_name text not null,
  vat_number text,
  billing_address text,
  delivery_address text,
  route_id uuid references routes(id),
  price_list_id uuid references price_lists(id),
  credit_limit_cents bigint not null default 0,
  balance_cents bigint not null default 0,
  overdue_cents bigint not null default 0,
  terms text,
  payment_type text not null default 'account' check (payment_type in ('account','cod')),
  external_ref text,
  status text not null default 'active' check (status in ('active','on_hold','closed')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, account_code)
);
create index customer_accounts_name_trgm on customer_accounts using gin (business_name gin_trgm_ops);

create table customer_contacts (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  customer_account_id uuid not null references customer_accounts(id) on delete cascade,
  name text not null,
  phone_e164 text,
  whatsapp_opt_in boolean not null default false,
  can_order boolean not null default true,
  can_hear_balance boolean not null default false,
  preferred_language text not null default 'en-ZA' check (preferred_language in ('en-ZA','af-ZA','zu-ZA')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index customer_contacts_phone on customer_contacts (supplier_id, phone_e164);

create table products (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  sku text not null,
  description text not null,
  brand text,
  pack_size text,
  unit text not null default 'each',
  vat_applicable boolean not null default true,
  active boolean not null default true,
  external_ref text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, sku)
);
create index products_desc_trgm on products using gin (description gin_trgm_ops);

create table product_spoken_names (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  phrase text not null,
  language text not null check (language in ('en-ZA','af-ZA','zu-ZA')),
  source text not null default 'staff' check (source in ('staff','learned')),
  approved boolean not null default true,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (product_id, phrase, language)
);
create index spoken_names_trgm on product_spoken_names using gin (phrase gin_trgm_ops);

create table price_list_items (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  price_list_id uuid not null references price_lists(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  price_excl_vat_cents bigint not null check (price_excl_vat_cents >= 0),
  min_qty int not null default 1 check (min_qty >= 1),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (price_list_id, product_id, min_qty)
);

create table stock_levels (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  warehouse text not null default 'main',
  on_hand int not null default 0,
  reserved int not null default 0,
  synced_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (product_id, warehouse)
);

create table substitutions (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  substitute_product_id uuid not null references products(id) on delete cascade,
  rank int not null default 1,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (product_id, substitute_product_id),
  check (product_id <> substitute_product_id)
);

create table specials (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  discount_type text not null check (discount_type in ('percent_off_bp','amount_off_cents','fixed_price_cents')),
  value bigint not null check (value >= 0),
  starts_at timestamptz not null,
  ends_at timestamptz not null,
  pitch_text text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  check (ends_at > starts_at)
);

create table suggestion_rules (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  type text not null check (type in ('usual','frequently_bought_with','special','new_line')),
  config jsonb not null default '{}'::jsonb,
  active boolean not null default true,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table calls (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  direction text not null default 'inbound' check (direction in ('inbound','outbound')),
  from_e164 text,
  to_e164 text,
  customer_account_id uuid references customer_accounts(id),
  language_detected text,
  started_at timestamptz not null default now(),
  ended_at timestamptz,
  duration_s int,
  recording_url text,
  summary text,
  outcome text check (outcome in ('order','enquiry','message','transfer','abandoned')),
  qa_flagged boolean not null default false,
  cost_cents bigint,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table call_turns (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  call_id uuid not null references calls(id) on delete cascade,
  speaker text not null check (speaker in ('caller','agent','tool')),
  text_original text,
  text_english text,
  language text,
  started_ms int,
  latency_ms int,
  tool_name text,
  tool_payload jsonb,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index call_turns_call on call_turns (call_id, started_ms);

create table orders (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  customer_account_id uuid references customer_accounts(id),
  contact_id uuid references customer_contacts(id),
  call_id uuid references calls(id),
  status text not null default 'draft' check (status in ('draft','awaiting_confirmation','confirmed','on_hold','sent_to_accounting','picked','dispatched','cancelled')),
  hold_reason text,
  delivery_date date,
  delivery_type text check (delivery_type in ('delivery','collection')),
  subtotal_cents bigint not null default 0,
  vat_cents bigint not null default 0,
  total_cents bigint not null default 0,
  verified_caller boolean not null default false,
  external_ref text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index orders_customer on orders (customer_account_id, created_at desc);

create table order_lines (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  order_id uuid not null references orders(id) on delete cascade,
  product_id uuid not null references products(id),
  qty int not null check (qty >= 1),
  unit_price_excl_vat_cents bigint not null check (unit_price_excl_vat_cents >= 0),
  vat_rate_bp int not null check (vat_rate_bp >= 0),
  line_total_cents bigint not null,
  spoken_text text,
  match_confidence real,
  source text not null default 'spoken' check (source in ('spoken','usual','suggestion','special')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index order_lines_order on order_lines (order_id);

create table holds (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  order_id uuid not null references orders(id) on delete cascade,
  reason text not null check (reason in ('credit','overdue','unverified','unclear_line','accounting_down')),
  resolved_by uuid references users(id),
  resolved_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table tasks (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  type text not null check (type in ('callback','message','quote_request','credit_request','new_lead')),
  customer_account_id uuid references customer_accounts(id),
  contact_id uuid references customer_contacts(id),
  call_id uuid references calls(id),
  body text not null,
  status text not null default 'open' check (status in ('open','done','cancelled')),
  assigned_to uuid references users(id),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table messages (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  channel text not null check (channel in ('whatsapp','email')),
  template text not null,
  "to" text not null,
  status text not null default 'queued',
  provider_id text,
  order_id uuid references orders(id),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table accounting_connections (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  provider text not null check (provider in ('sage_za','xero')),
  access_token_enc bytea,
  refresh_token_enc bytea,
  token_expires_at timestamptz,
  tenant_ref text,
  last_sync_at timestamptz,
  status text not null default 'disconnected',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, provider)
);

create table invoices (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  order_id uuid references orders(id),
  number bigint not null,
  kind text not null default 'full' check (kind in ('full','abridged')),
  issued_at timestamptz not null default now(),
  subtotal_cents bigint not null,
  vat_cents bigint not null,
  total_cents bigint not null,
  snapshot jsonb not null, -- immutable copy of everything printed
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, number)
);

create table credit_notes (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  invoice_id uuid not null references invoices(id),
  number bigint not null,
  issued_at timestamptz not null default now(),
  total_cents bigint not null,
  snapshot jsonb not null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, number)
);

create table subscriptions (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  provider text not null default 'paystack',
  plan_code text,
  provider_ref text,
  status text not null default 'trialing',
  current_period_end timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table usage_records (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  month date not null,
  minutes_used numeric(12,2) not null default 0,
  calls int not null default 0,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (supplier_id, month)
);

create table prompt_versions (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  language text not null,
  body text not null,
  created_by uuid references users(id),
  active boolean not null default false,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table audit_log (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid references suppliers(id) on delete cascade,
  actor text not null,
  action text not null,
  entity text not null,
  entity_id uuid,
  at timestamptz not null default now(),
  ip inet,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

-- updated_at triggers on every table
do $$
declare t text;
begin
  for t in select table_name from information_schema.columns
           where table_schema = 'public' and column_name = 'updated_at'
  loop
    execute format('create trigger %I_updated_at before update on %I for each row execute function set_updated_at()', t, t);
  end loop;
end $$;

-- issued invoices and credit notes can never change
create or replace function forbid_change() returns trigger language plpgsql as $$
begin raise exception '% rows are immutable once issued', tg_table_name; end $$;
create trigger invoices_immutable before update or delete on invoices for each row execute function forbid_change();
create trigger credit_notes_immutable before update or delete on credit_notes for each row execute function forbid_change();
