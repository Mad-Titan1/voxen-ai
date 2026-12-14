-- Row-level security per supplier.
--
-- The API connects as the schema owner and, inside every tenant-scoped
-- transaction, runs:
--   set local role voxen_app;
--   select set_config('app.supplier_id', '<uuid>', true);
-- voxen_app is not the owner and has no BYPASSRLS, so every query it runs is
-- filtered by these policies. With no supplier set, it sees nothing.
do $$
begin
  if not exists (select 1 from pg_roles where rolname = 'voxen_app') then
    create role voxen_app nologin;
  end if;
exception
  -- Roles are cluster-wide: parallel test databases can race to create it.
  when duplicate_object or unique_violation then null;
end $$;

do $$
begin
  execute format('grant voxen_app to %I', current_user);
exception
  when unique_violation or internal_error or object_in_use then null; -- parallel test databases
end $$;
grant usage on schema public to voxen_app;

create or replace function current_supplier_id() returns uuid language sql stable as $$
  select nullif(current_setting('app.supplier_id', true), '')::uuid
$$;

do $$
declare t text;
begin
  for t in select c.table_name from information_schema.columns c
           join information_schema.tables tb using (table_schema, table_name)
           where c.table_schema = 'public' and c.column_name = 'supplier_id' and tb.table_type = 'BASE TABLE'
  loop
    execute format('alter table %I enable row level security', t);
    execute format('create policy tenant_isolation on %I using (supplier_id = current_supplier_id()) with check (supplier_id = current_supplier_id())', t);
    execute format('grant select, insert, update, delete on %I to voxen_app', t);
  end loop;
end $$;

-- suppliers: a tenant may read and update only its own row.
alter table suppliers enable row level security;
create policy tenant_self on suppliers using (id = current_supplier_id()) with check (id = current_supplier_id());
grant select, update on suppliers to voxen_app;

-- invoices/credit notes: no update/delete even for the tenant.
revoke update, delete on invoices, credit_notes from voxen_app;
-- audit_log is append-only for tenants.
revoke update, delete on audit_log from voxen_app;
