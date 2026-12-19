-- Phase 6: dashboard sign-in, sessions, lost sales.

alter table users add column google_sub text unique;
alter table users add column last_login_at timestamptz;

-- Dashboard sessions. The cookie holds a random token; we store only its hash.
create table sessions (
  id text primary key,                 -- sha256(token)
  user_id uuid not null references users(id) on delete cascade,
  active_supplier uuid references suppliers(id) on delete cascade,
  second_factor_ok boolean not null default false,
  expires_at timestamptz not null,
  last_seen_at timestamptz not null default now(),
  user_agent text,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index sessions_user on sessions (user_id);

-- One-time sign-in links (magic link email, team invites).
create table login_tokens (
  id text primary key,                 -- sha256(token)
  user_id uuid not null references users(id) on delete cascade,
  purpose text not null check (purpose in ('magic_link','invite')),
  expires_at timestamptz not null,
  used_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

-- A caller wanted something we couldn't sell (out of stock). Feeds "lost sales".
create table lost_sales (
  id uuid primary key default gen_random_uuid(),
  supplier_id uuid not null references suppliers(id) on delete cascade,
  product_id uuid not null references products(id) on delete cascade,
  qty int not null,
  customer_account_id uuid references customer_accounts(id),
  order_id uuid references orders(id) on delete set null,
  substitute_taken boolean not null default false,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index lost_sales_time on lost_sales (supplier_id, created_at);
select voxen_enable_tenant_rls('lost_sales');
create trigger lost_sales_updated_at before update on lost_sales for each row execute function set_updated_at();
create trigger sessions_updated_at before update on sessions for each row execute function set_updated_at();
create trigger login_tokens_updated_at before update on login_tokens for each row execute function set_updated_at();

-- Fast lists for the dashboard.
create index orders_status_time on orders (supplier_id, status, created_at desc);
create index calls_time on calls (supplier_id, started_at desc);
create index tasks_open on tasks (supplier_id, status, created_at desc);
