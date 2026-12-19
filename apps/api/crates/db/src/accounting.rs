//! Accounting connections, sync upserts, and our own tax invoices and credit notes.
//!
//! Everything except the `system_*` functions runs on a tenant transaction.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

// ---------- connections ----------

#[derive(Debug, Clone)]
pub struct Connection {
    pub id: Uuid,
    pub supplier_id: Uuid,
    pub provider: String,
    pub status: String,
    pub access_token_enc: Option<Vec<u8>>,
    pub refresh_token_enc: Option<Vec<u8>>,
    pub token_expires_at: Option<DateTime<Utc>>,
    pub tenant_ref: Option<String>,
    pub company_name: Option<String>,
    pub username_enc: Option<Vec<u8>>,
    pub password_enc: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ConnectionSummary {
    /// sage_za | xero
    pub provider: String,
    /// disconnected | connecting | connected | error
    pub status: String,
    pub company_name: Option<String>,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    #[schema(value_type = Option<Object>)]
    pub last_sync_counts: Option<Value>,
}

/// The connection that is in use (connected or in error), if any.
///
/// # Errors
/// Database error.
pub async fn active_connection(conn: &mut PgConnection) -> Result<Option<Connection>, sqlx::Error> {
    sqlx::query_as!(
        Connection,
        r#"select id, supplier_id, provider, status, access_token_enc, refresh_token_enc, token_expires_at,
                  tenant_ref, company_name, username_enc, password_enc
           from accounting_connections where status in ('connected','error')
           order by updated_at desc limit 1"#
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn connections(conn: &mut PgConnection) -> Result<Vec<ConnectionSummary>, sqlx::Error> {
    sqlx::query_as!(
        ConnectionSummary,
        "select provider, status, company_name, last_sync_at, last_error, last_sync_counts
         from accounting_connections order by provider"
    )
    .fetch_all(conn)
    .await
}

/// Saves a Sage login (sealed) as connected.
///
/// # Errors
/// Database error.
pub async fn save_sage(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    username_enc: &[u8],
    password_enc: &[u8],
    company_id: &str,
    company_name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into accounting_connections (supplier_id, provider, username_enc, password_enc, tenant_ref, company_name, status, last_error)
         values ($1, 'sage_za', $2, $3, $4, $5, 'connected', null)
         on conflict (supplier_id, provider) do update set username_enc = excluded.username_enc,
           password_enc = excluded.password_enc, tenant_ref = excluded.tenant_ref,
           company_name = excluded.company_name, status = 'connected', last_error = null, updated_at = now()",
        supplier_id,
        username_enc,
        password_enc,
        company_id,
        company_name
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Starts a Xero connection: remembers the OAuth `state` until Xero sends the person back.
///
/// # Errors
/// Database error.
pub async fn start_oauth(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    provider: &str,
    state: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into accounting_connections (supplier_id, provider, oauth_state, status)
         values ($1, $2, $3, 'connecting')
         on conflict (supplier_id, provider) do update set oauth_state = excluded.oauth_state,
           status = case when accounting_connections.status = 'connected' then 'connected' else 'connecting' end,
           updated_at = now()",
        supplier_id,
        provider,
        state
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Finds and clears an OAuth state (single use). Owner connection: the callback has no session.
///
/// # Errors
/// Database error.
pub async fn system_take_oauth_state(
    pool: &PgPool,
    state: &str,
) -> Result<Option<(Uuid, Uuid, String)>, sqlx::Error> {
    let row = sqlx::query!(
        "update accounting_connections set oauth_state = null, updated_at = now()
         where oauth_state = $1 and updated_at > now() - interval '30 minutes'
         returning id, supplier_id, provider",
        state
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.id, r.supplier_id, r.provider)))
}

/// Saves new OAuth tokens (sealed). Xero rotates refresh tokens, so this runs after every refresh.
///
/// # Errors
/// Database error.
#[allow(clippy::too_many_arguments)]
pub async fn save_tokens(
    conn: &mut PgConnection,
    id: Uuid,
    access_enc: &[u8],
    refresh_enc: &[u8],
    expires_at: DateTime<Utc>,
    tenant_ref: Option<&str>,
    company_name: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update accounting_connections set access_token_enc = $2, refresh_token_enc = $3, token_expires_at = $4,
           tenant_ref = coalesce($5, tenant_ref), company_name = coalesce($6, company_name),
           status = 'connected', last_error = null, updated_at = now()
         where id = $1",
        id,
        access_enc,
        refresh_enc,
        expires_at,
        tenant_ref,
        company_name
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn set_connection_error(
    conn: &mut PgConnection,
    id: Uuid,
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update accounting_connections set status = 'error', last_error = $2, updated_at = now() where id = $1",
        id,
        error
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn record_sync(
    conn: &mut PgConnection,
    id: Uuid,
    counts: &Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update accounting_connections set last_sync_at = now(), last_sync_counts = $2,
           status = 'connected', last_error = null, updated_at = now() where id = $1",
        id,
        counts
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Forgets the secrets. The history (external refs on orders) stays.
///
/// # Errors
/// Database error.
pub async fn disconnect(conn: &mut PgConnection, provider: &str) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "update accounting_connections set status = 'disconnected', access_token_enc = null, refresh_token_enc = null,
           username_enc = null, password_enc = null, oauth_state = null, token_expires_at = null, updated_at = now()
         where provider = $1",
        provider
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Suppliers whose catalogue and customers are due a sync.
///
/// # Errors
/// Database error.
pub async fn system_due_syncs(pool: &PgPool, every_minutes: i32) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "select supplier_id from accounting_connections
         where status = 'connected' and (last_sync_at is null or last_sync_at < now() - make_interval(mins => $1))",
        every_minutes
    )
    .fetch_all(pool)
    .await
}

// ---------- orders ----------

/// Records where an order is in the accounting system.
///
/// # Errors
/// Database error.
pub async fn set_order_accounting(
    conn: &mut PgConnection,
    order_id: Uuid,
    status: &str,
    external_ref: Option<&str>,
    invoice_ref: Option<&str>,
    error: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update orders set accounting_status = $2, external_ref = coalesce($3, external_ref),
           accounting_invoice_ref = coalesce($4, accounting_invoice_ref), accounting_error = $5, updated_at = now()
         where id = $1",
        order_id,
        status,
        external_ref,
        invoice_ref,
        error
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct OrderForAccounting {
    pub id: Uuid,
    pub order_number: Option<i64>,
    pub status: String,
    pub accounting_status: String,
    pub accounting_error: Option<String>,
    pub external_ref: Option<String>,
    pub accounting_invoice_ref: Option<String>,
    pub customer_account_id: Option<Uuid>,
    pub customer_ext_ref: Option<String>,
    pub customer_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub dispatched_at: Option<DateTime<Utc>>,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
}

/// # Errors
/// Database error.
pub async fn order_for_accounting(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<OrderForAccounting>, sqlx::Error> {
    sqlx::query_as!(
        OrderForAccounting,
        r#"select o.id as "id!", o.order_number, o.status as "status!", o.accounting_status as "accounting_status!",
                  o.accounting_error, o.external_ref,
                  o.accounting_invoice_ref, o.customer_account_id, a.external_ref as "customer_ext_ref?",
                  a.business_name as "customer_name?", o.created_at as "created_at!", o.dispatched_at,
                  o.subtotal_cents as "subtotal_cents!", o.vat_cents as "vat_cents!", o.total_cents as "total_cents!"
           from orders o left join customer_accounts a on a.id = o.customer_account_id where o.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Clone)]
pub struct LineForAccounting {
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub product_ext_ref: Option<String>,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub vat_rate_bp: i32,
    pub line_total_cents: i64,
}

/// # Errors
/// Database error.
pub async fn lines_for_accounting(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<LineForAccounting>, sqlx::Error> {
    sqlx::query_as!(
        LineForAccounting,
        r#"select p.sku, p.description, p.pack_size, p.external_ref as "product_ext_ref?",
                  l.qty, l.unit_price_excl_vat_cents, l.vat_rate_bp, l.line_total_cents
           from order_lines l join products p on p.id = l.product_id
           where l.order_id = $1 order by l.created_at, l.id"#,
        order_id
    )
    .fetch_all(conn)
    .await
}

// ---------- sync upserts (all idempotent; "changed" means a value really changed) ----------

/// Finds our customer for an accounting-system customer: by its id there, then by account code.
///
/// # Errors
/// Database error.
pub async fn find_customer(
    conn: &mut PgConnection,
    ext_ref: &str,
    code: Option<&str>,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "select id from customer_accounts where external_ref = $1
         union all
         select id from customer_accounts where $2::text is not null and account_code = $2 and external_ref is null
         limit 1",
        ext_ref,
        code
    )
    .fetch_optional(conn)
    .await
    .map(Option::flatten)
}

pub struct CustomerUpdate<'a> {
    pub ext_ref: &'a str,
    pub name: &'a str,
    pub vat_number: Option<&'a str>,
    pub balance_cents: Option<i64>,
    pub overdue_cents: Option<i64>,
    pub credit_limit_cents: Option<i64>,
}

/// Returns true when something changed.
///
/// # Errors
/// Database error.
pub async fn update_customer(
    conn: &mut PgConnection,
    id: Uuid,
    u: &CustomerUpdate<'_>,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "update customer_accounts set external_ref = $2, business_name = $3, vat_number = coalesce($4, vat_number),
           balance_cents = coalesce($5, balance_cents), overdue_cents = coalesce($6, overdue_cents),
           credit_limit_cents = coalesce($7, credit_limit_cents), updated_at = now()
         where id = $1 and (external_ref is distinct from $2 or business_name is distinct from $3
           or ($4::text is not null and vat_number is distinct from $4)
           or ($5::bigint is not null and balance_cents is distinct from $5)
           or ($6::bigint is not null and overdue_cents is distinct from $6)
           or ($7::bigint is not null and credit_limit_cents is distinct from $7))",
        id,
        u.ext_ref,
        u.name,
        u.vat_number,
        u.balance_cents,
        u.overdue_cents,
        u.credit_limit_cents
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// # Errors
/// Database error (for example a duplicate account code).
pub async fn insert_customer(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    code: &str,
    u: &CustomerUpdate<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into customer_accounts (supplier_id, account_code, business_name, vat_number, balance_cents, overdue_cents, credit_limit_cents, external_ref)
         values ($1, $2, $3, $4, coalesce($5::bigint, 0), coalesce($6::bigint, 0), coalesce($7::bigint, 0), $8) returning id",
        supplier_id,
        code,
        u.name,
        u.vat_number,
        u.balance_cents,
        u.overdue_cents,
        u.credit_limit_cents,
        u.ext_ref
    )
    .fetch_one(conn)
    .await
}

/// Adds a contact with this phone to the customer unless one exists. Returns true when added.
///
/// # Errors
/// Database error.
pub async fn ensure_contact(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    account_id: Uuid,
    name: &str,
    phone_e164: &str,
    email: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "insert into customer_contacts (supplier_id, customer_account_id, name, phone_e164, email)
         select $1, $2, $3, $4, $5
         where not exists (select 1 from customer_contacts where customer_account_id = $2 and phone_e164 = $4)",
        supplier_id,
        account_id,
        name,
        phone_e164,
        email
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// # Errors
/// Database error.
pub async fn find_product(
    conn: &mut PgConnection,
    ext_ref: &str,
    code: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "select id from products where external_ref = $1
         union all
         select id from products where sku = $2 and external_ref is null
         limit 1",
        ext_ref,
        code
    )
    .fetch_optional(conn)
    .await
    .map(Option::flatten)
}

/// Returns true when something changed.
///
/// # Errors
/// Database error.
pub async fn update_product(
    conn: &mut PgConnection,
    id: Uuid,
    ext_ref: &str,
    description: &str,
    active: bool,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "update products set external_ref = $2, description = case when $3 = '' then description else $3 end,
           active = $4, updated_at = now()
         where id = $1 and (external_ref is distinct from $2 or ($3 <> '' and description is distinct from $3) or active is distinct from $4)",
        id,
        ext_ref,
        description,
        active
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// # Errors
/// Database error.
pub async fn insert_product(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    sku: &str,
    description: &str,
    ext_ref: &str,
    active: bool,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into products (supplier_id, sku, description, external_ref, active) values ($1, $2, $3, $4, $5) returning id",
        supplier_id,
        sku,
        description,
        ext_ref,
        active
    )
    .fetch_one(conn)
    .await
}

/// Sets the 1-unit price on the default price list. Returns true when it changed.
///
/// # Errors
/// Database error.
pub async fn sync_default_price(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    cents: i64,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "insert into price_list_items (supplier_id, price_list_id, product_id, price_excl_vat_cents, min_qty)
         select $1, pl.id, $2, $3, 1 from price_lists pl where pl.is_default
         on conflict (price_list_id, product_id, min_qty) do update set price_excl_vat_cents = excluded.price_excl_vat_cents, updated_at = now()
           where price_list_items.price_excl_vat_cents is distinct from excluded.price_excl_vat_cents",
        supplier_id,
        product_id,
        cents
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// Sets stock on hand from the accounting system. Returns true when it changed.
///
/// # Errors
/// Database error.
pub async fn sync_stock(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    on_hand: i32,
) -> Result<bool, sqlx::Error> {
    let n = sqlx::query!(
        "insert into stock_levels (supplier_id, product_id, warehouse, on_hand, synced_at) values ($1, $2, 'main', $3, now())
         on conflict (product_id, warehouse) do update set on_hand = excluded.on_hand, synced_at = now(), updated_at = now()
           where stock_levels.on_hand is distinct from excluded.on_hand",
        supplier_id,
        product_id,
        on_hand
    )
    .execute(&mut *conn)
    .await?
    .rows_affected();
    // Even unchanged, note that we checked.
    sqlx::query!(
        "update stock_levels set synced_at = now() where product_id = $1 and warehouse = 'main'",
        product_id
    )
    .execute(conn)
    .await?;
    Ok(n > 0)
}

// ---------- our own invoices ----------

/// Takes the next number for `kind` (invoice | credit_note). The counter row stays locked
/// until the transaction ends, so numbers are sequential with no gaps: a rollback gives
/// the number back.
///
/// # Errors
/// Database error.
pub async fn next_number(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    kind: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into document_counters (supplier_id, kind, last_number) values ($1, $2, 1)
         on conflict (supplier_id, kind) do update set last_number = document_counters.last_number + 1
         returning last_number",
        supplier_id,
        kind
    )
    .fetch_one(conn)
    .await
}

pub struct NewInvoice<'a> {
    pub supplier_id: Uuid,
    pub order_id: Uuid,
    pub customer_account_id: Option<Uuid>,
    pub number: i64,
    pub issued_at: DateTime<Utc>,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
    pub snapshot: &'a Value,
    pub pdf_sha256: &'a str,
}

/// # Errors
/// Database error (a second invoice for the same order is refused).
pub async fn insert_invoice(
    conn: &mut PgConnection,
    i: &NewInvoice<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into invoices (supplier_id, order_id, customer_account_id, number, kind, issued_at, subtotal_cents, vat_cents, total_cents, snapshot, pdf_sha256)
         values ($1, $2, $3, $4, 'full', $5, $6, $7, $8, $9, $10) returning id",
        i.supplier_id,
        i.order_id,
        i.customer_account_id,
        i.number,
        i.issued_at,
        i.subtotal_cents,
        i.vat_cents,
        i.total_cents,
        i.snapshot,
        i.pdf_sha256
    )
    .fetch_one(conn)
    .await
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct InvoiceRow {
    pub id: Uuid,
    pub number: i64,
    pub issued_at: DateTime<Utc>,
    pub order_id: Option<Uuid>,
    pub customer_account_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
    /// Total of credit notes against it.
    pub credited_cents: i64,
}

/// # Errors
/// Database error.
pub async fn invoice_for_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("select id from invoices where order_id = $1", order_id)
        .fetch_optional(conn)
        .await
}

/// # Errors
/// Database error.
pub async fn list_invoices(
    conn: &mut PgConnection,
    limit: i64,
    offset: i64,
) -> Result<(Vec<InvoiceRow>, i64), sqlx::Error> {
    let rows = sqlx::query_as!(
        InvoiceRow,
        r#"select i.id as "id!", i.number as "number!", i.issued_at as "issued_at!", i.order_id as "order_id?", i.customer_account_id as "customer_account_id?",
                  a.business_name as "customer_name?",
                  i.subtotal_cents as "subtotal_cents!", i.vat_cents as "vat_cents!", i.total_cents as "total_cents!",
                  coalesce((select sum(c.total_cents) from credit_notes c where c.invoice_id = i.id), 0)::bigint as "credited_cents!"
           from invoices i left join customer_accounts a on a.id = i.customer_account_id
           order by i.number desc limit $1 offset $2"#,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await?;
    let total = sqlx::query_scalar!(r#"select count(*) as "n!" from invoices"#)
        .fetch_one(conn)
        .await?;
    Ok((rows, total))
}

pub struct InvoiceFull {
    pub row: InvoiceRow,
    pub snapshot: Value,
}

/// # Errors
/// Database error.
pub async fn invoice(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<InvoiceFull>, sqlx::Error> {
    let r = sqlx::query!(
        r#"select i.id as "id!", i.number as "number!", i.issued_at as "issued_at!", i.order_id as "order_id?", i.customer_account_id as "customer_account_id?",
                  a.business_name as "customer_name?",
                  i.subtotal_cents as "subtotal_cents!", i.vat_cents as "vat_cents!", i.total_cents as "total_cents!", i.snapshot as "snapshot!",
                  coalesce((select sum(c.total_cents) from credit_notes c where c.invoice_id = i.id), 0)::bigint as "credited_cents!"
           from invoices i left join customer_accounts a on a.id = i.customer_account_id where i.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| InvoiceFull {
        row: InvoiceRow {
            id: r.id,
            number: r.number,
            issued_at: r.issued_at,
            order_id: r.order_id,
            customer_account_id: r.customer_account_id,
            customer_name: r.customer_name,
            subtotal_cents: r.subtotal_cents,
            vat_cents: r.vat_cents,
            total_cents: r.total_cents,
            credited_cents: r.credited_cents,
        },
        snapshot: r.snapshot,
    }))
}

pub struct NewCreditNote<'a> {
    pub supplier_id: Uuid,
    pub invoice_id: Uuid,
    pub number: i64,
    pub issued_at: DateTime<Utc>,
    pub reason: &'a str,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
    pub snapshot: &'a Value,
}

/// # Errors
/// Database error.
pub async fn insert_credit_note(
    conn: &mut PgConnection,
    c: &NewCreditNote<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into credit_notes (supplier_id, invoice_id, number, issued_at, reason, subtotal_cents, vat_cents, total_cents, snapshot)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9) returning id",
        c.supplier_id,
        c.invoice_id,
        c.number,
        c.issued_at,
        c.reason,
        c.subtotal_cents,
        c.vat_cents,
        c.total_cents,
        c.snapshot
    )
    .fetch_one(conn)
    .await
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CreditNoteRow {
    pub id: Uuid,
    pub invoice_id: Uuid,
    pub number: i64,
    pub issued_at: DateTime<Utc>,
    pub reason: String,
    pub total_cents: i64,
    #[serde(skip)]
    pub snapshot: Value,
}

/// # Errors
/// Database error.
pub async fn credit_notes_for(
    conn: &mut PgConnection,
    invoice_id: Uuid,
) -> Result<Vec<CreditNoteRow>, sqlx::Error> {
    sqlx::query_as!(
        CreditNoteRow,
        "select id, invoice_id, number, issued_at, reason, total_cents, snapshot from credit_notes where invoice_id = $1 order by number",
        invoice_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn credit_note(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CreditNoteRow>, sqlx::Error> {
    sqlx::query_as!(
        CreditNoteRow,
        "select id, invoice_id, number, issued_at, reason, total_cents, snapshot from credit_notes where id = $1",
        id
    )
    .fetch_optional(conn)
    .await
}

/// Who the invoice is from, as it must be printed.
#[derive(Debug, Clone)]
pub struct SupplierForInvoice {
    pub name: String,
    pub trading_name: Option<String>,
    pub vat_number: Option<String>,
    pub address: Option<String>,
    pub settings: Value,
}

/// # Errors
/// Database error.
pub async fn supplier_for_invoice(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<SupplierForInvoice>, sqlx::Error> {
    sqlx::query_as!(
        SupplierForInvoice,
        "select name, trading_name, vat_number, address, settings from suppliers where id = $1",
        id
    )
    .fetch_optional(conn)
    .await
}

/// Who it is to.
#[derive(Debug, Clone)]
pub struct CustomerForInvoice {
    pub business_name: String,
    pub account_code: String,
    pub vat_number: Option<String>,
    pub billing_address: Option<String>,
    pub delivery_address: Option<String>,
}

/// # Errors
/// Database error.
pub async fn customer_for_invoice(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CustomerForInvoice>, sqlx::Error> {
    sqlx::query_as!(
        CustomerForInvoice,
        "select business_name, account_code, vat_number, billing_address, delivery_address from customer_accounts where id = $1",
        id
    )
    .fetch_optional(conn)
    .await
}

/// Day the invoice is dated (South African time).
#[must_use]
pub fn sast_date(at: DateTime<Utc>) -> NaiveDate {
    (at + chrono::Duration::hours(2)).date_naive()
}
