//! Queries behind the staff dashboard. All run inside [`crate::begin_tenant`],
//! so row-level security limits them to the signed-in supplier.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

// ---------- today ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct Today {
    pub calls: i64,
    pub orders: i64,
    pub order_value_cents: i64,
    /// Orders on hold or waiting on the customer for over 2 hours.
    pub needs_attention: i64,
    pub open_tasks: i64,
    pub suggestion_lines: i64,
    pub lost_sales: i64,
}

/// # Errors
/// Database error.
pub async fn today(conn: &mut PgConnection, since: DateTime<Utc>) -> Result<Today, sqlx::Error> {
    sqlx::query_as!(
        Today,
        r#"select
             (select count(*) from calls where started_at >= $1) as "calls!",
             (select count(*) from orders where created_at >= $1 and status <> 'draft') as "orders!",
             (select coalesce(sum(total_cents), 0)::bigint from orders where created_at >= $1 and status not in ('draft','cancelled')) as "order_value_cents!",
             (select count(*) from orders where status = 'on_hold'
                or (status = 'awaiting_confirmation' and created_at < now() - interval '2 hours')) as "needs_attention!",
             (select count(*) from tasks where status = 'open') as "open_tasks!",
             (select count(*) from order_lines where created_at >= $1 and source = 'suggestion') as "suggestion_lines!",
             (select count(*) from lost_sales where created_at >= $1) as "lost_sales!""#,
        since
    )
    .fetch_one(conn)
    .await
}

// ---------- orders ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct OrderRow {
    pub id: Uuid,
    pub order_number: Option<i64>,
    pub status: String,
    pub hold_reason: Option<String>,
    pub customer_account_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub account_code: Option<String>,
    pub total_cents: i64,
    pub line_count: i64,
    pub delivery_date: Option<NaiveDate>,
    pub created_at: DateTime<Utc>,
    /// Red/amber in the list: on hold, unverified, or unconfirmed for 2 hours.
    pub needs_attention: bool,
}

/// `status` "attention" means everything that needs a person.
///
/// # Errors
/// Database error.
pub async fn list_orders(
    conn: &mut PgConnection,
    status: Option<&str>,
    q: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<OrderRow>, i64), sqlx::Error> {
    let q = q.map(|s| format!("%{}%", s.trim().to_lowercase()));
    let rows = sqlx::query_as!(
        OrderRow,
        r#"select o.id, o.order_number, o.status, o.hold_reason, o.customer_account_id,
                  a.business_name as "customer_name?", a.account_code as "account_code?",
                  o.total_cents, (select count(*) from order_lines l where l.order_id = o.id) as "line_count!",
                  o.delivery_date, o.created_at,
                  (o.status = 'on_hold' or (o.status = 'awaiting_confirmation' and o.created_at < now() - interval '2 hours')) as "needs_attention!"
           from orders o left join customer_accounts a on a.id = o.customer_account_id
           where (o.status <> 'draft' or o.call_id is null or $1 = 'draft')
             and ($1::text is null or o.status = $1
                  or ($1 = 'attention' and (o.status = 'on_hold' or (o.status = 'awaiting_confirmation' and o.created_at < now() - interval '2 hours'))))
             and ($2::text is null or lower(a.business_name) like $2 or lower(a.account_code) like $2
                  or ('vx-' || lpad(o.order_number::text, 5, '0')) like $2)
           order by o.created_at desc limit $3 offset $4"#,
        status,
        q,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await?;
    let total = sqlx::query_scalar!(
        r#"select count(*) as "n!" from orders o left join customer_accounts a on a.id = o.customer_account_id
           where (o.status <> 'draft' or o.call_id is null or $1 = 'draft')
             and ($1::text is null or o.status = $1
                  or ($1 = 'attention' and (o.status = 'on_hold' or (o.status = 'awaiting_confirmation' and o.created_at < now() - interval '2 hours'))))
             and ($2::text is null or lower(a.business_name) like $2 or lower(a.account_code) like $2
                  or ('vx-' || lpad(o.order_number::text, 5, '0')) like $2)"#,
        status,
        q
    )
    .fetch_one(conn)
    .await?;
    Ok((rows, total))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OrderHead {
    pub id: Uuid,
    pub order_number: Option<i64>,
    pub status: String,
    pub hold_reason: Option<String>,
    pub delivery_date: Option<NaiveDate>,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
    pub verified_caller: bool,
    pub call_id: Option<Uuid>,
    pub customer_account_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub account_code: Option<String>,
    pub delivery_address: Option<String>,
    pub contact_id: Option<Uuid>,
    pub contact_name: Option<String>,
    pub contact_phone: Option<String>,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub confirmed_via: Option<String>,
    pub dispatched_at: Option<DateTime<Utc>>,
    pub external_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub accounting_status: String,
    pub accounting_error: Option<String>,
    pub accounting_invoice_ref: Option<String>,
    pub invoice_id: Option<Uuid>,
    pub paid_at: Option<DateTime<Utc>>,
}

/// # Errors
/// Database error.
pub async fn order_head(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<OrderHead>, sqlx::Error> {
    sqlx::query_as!(
        OrderHead,
        r#"select o.id as "id!", o.order_number, o.status as "status!", o.hold_reason, o.delivery_date,
                  o.subtotal_cents as "subtotal_cents!", o.vat_cents as "vat_cents!",
                  o.total_cents as "total_cents!", o.verified_caller as "verified_caller!", o.call_id, o.customer_account_id,
                  a.business_name as "customer_name?", a.account_code as "account_code?", a.delivery_address as "delivery_address?",
                  o.contact_id, c.name as "contact_name?", c.phone_e164 as "contact_phone?",
                  o.confirmed_at, o.confirmed_via, o.dispatched_at, o.external_ref, o.created_at as "created_at!",
                  o.accounting_status as "accounting_status!", o.accounting_error, o.accounting_invoice_ref,
                  (select i.id from invoices i where i.order_id = o.id) as "invoice_id?", o.paid_at
           from orders o left join customer_accounts a on a.id = o.customer_account_id
           left join customer_contacts c on c.id = o.contact_id where o.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OrderLineRow {
    pub id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub vat_rate_bp: i32,
    pub line_total_cents: i64,
    pub source: String,
    pub spoken_text: Option<String>,
    pub match_confidence: Option<f32>,
    /// Below 0.8 the agent wasn't sure: worth a look.
    pub unclear: bool,
}

/// # Errors
/// Database error.
pub async fn order_line_rows(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<OrderLineRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderLineRow,
        r#"select l.id, l.product_id, p.sku, p.description, p.pack_size, l.qty, l.unit_price_excl_vat_cents,
                  l.vat_rate_bp, l.line_total_cents, l.source, l.spoken_text, l.match_confidence,
                  coalesce(l.match_confidence < 0.8, false) as "unclear!"
           from order_lines l join products p on p.id = l.product_id
           where l.order_id = $1 order by l.created_at, l.id"#,
        id
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HoldRow {
    pub id: Uuid,
    pub reason: String,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

/// # Errors
/// Database error.
pub async fn order_holds(conn: &mut PgConnection, id: Uuid) -> Result<Vec<HoldRow>, sqlx::Error> {
    sqlx::query_as!(
        HoldRow,
        "select id, reason, created_at, resolved_at from holds where order_id = $1 order by created_at",
        id
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MessageRow {
    pub id: Uuid,
    pub channel: String,
    pub direction: String,
    pub template: Option<String>,
    pub to: String,
    pub status: String,
    pub body: Option<String>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// # Errors
/// Database error.
pub async fn order_messages(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<MessageRow>, sqlx::Error> {
    sqlx::query_as!(
        MessageRow,
        r#"select id, channel, direction, template, "to", status, body, error, created_at
           from messages where order_id = $1 order by created_at"#,
        id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn resolve_holds(
    conn: &mut PgConnection,
    order_id: Uuid,
    user_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update holds set resolved_at = now(), resolved_by = $2 where order_id = $1 and resolved_at is null",
        order_id,
        user_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Moves an order between statuses. Returns false if it wasn't in one of `from`.
///
/// # Errors
/// Database error.
pub async fn set_status(
    conn: &mut PgConnection,
    id: Uuid,
    from: &[&str],
    to: &str,
    confirmed_via: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let from: Vec<String> = from.iter().map(|s| (*s).to_string()).collect();
    Ok(sqlx::query_scalar!(
        r#"update orders set status = $3,
                  hold_reason = case when $3 = 'on_hold' then hold_reason else null end,
                  confirmed_at = case when $3 = 'confirmed' then now() else confirmed_at end,
                  confirmed_via = case when $3 = 'confirmed' then coalesce($4, confirmed_via) else confirmed_via end,
                  dispatched_at = case when $3 = 'dispatched' then now() else dispatched_at end
           where id = $1 and status = any($2) returning id"#,
        id,
        &from,
        to,
        confirmed_via
    )
    .fetch_optional(conn)
    .await?
    .is_some())
}

/// # Errors
/// Database error.
pub async fn audit(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    actor: &str,
    action: &str,
    entity: &str,
    entity_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into audit_log (supplier_id, actor, action, entity, entity_id) values ($1, $2, $3, $4, $5)",
        supplier_id,
        actor,
        action,
        entity,
        entity_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------- calls ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct CallRow {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub duration_s: Option<i32>,
    pub from_e164: Option<String>,
    pub customer_account_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub language_detected: Option<String>,
    pub outcome: Option<String>,
    pub summary: Option<String>,
    pub order_id: Option<Uuid>,
    pub qa_flagged: bool,
}

/// # Errors
/// Database error.
pub async fn list_calls(
    conn: &mut PgConnection,
    outcome: Option<&str>,
    q: Option<&str>,
    flagged: bool,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CallRow>, i64), sqlx::Error> {
    let q = q.map(|s| format!("%{}%", s.trim().to_lowercase()));
    let rows = sqlx::query_as!(
        CallRow,
        r#"select c.id as "id!", c.started_at as "started_at!", c.duration_s, c.from_e164, c.customer_account_id,
                  a.business_name as "customer_name?", c.language_detected, c.outcome, c.summary,
                  (select o.id from orders o where o.call_id = c.id order by o.created_at desc limit 1) as "order_id?",
                  c.qa_flagged as "qa_flagged!"
           from calls c left join customer_accounts a on a.id = c.customer_account_id
           where ($1::text is null or c.outcome = $1) and (not $3 or c.qa_flagged)
             and ($2::text is null or lower(a.business_name) like $2 or c.from_e164 like $2)
           order by c.started_at desc limit $4 offset $5"#,
        outcome,
        q,
        flagged,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await?;
    let total = sqlx::query_scalar!(
        r#"select count(*) as "n!" from calls c left join customer_accounts a on a.id = c.customer_account_id
           where ($1::text is null or c.outcome = $1) and (not $3 or c.qa_flagged)
             and ($2::text is null or lower(a.business_name) like $2 or c.from_e164 like $2)"#,
        outcome,
        q,
        flagged
    )
    .fetch_one(conn)
    .await?;
    Ok((rows, total))
}

/// # Errors
/// Database error.
pub async fn call_row(conn: &mut PgConnection, id: Uuid) -> Result<Option<CallRow>, sqlx::Error> {
    sqlx::query_as!(
        CallRow,
        r#"select c.id as "id!", c.started_at as "started_at!", c.duration_s, c.from_e164, c.customer_account_id,
                  a.business_name as "customer_name?", c.language_detected, c.outcome, c.summary,
                  (select o.id from orders o where o.call_id = c.id order by o.created_at desc limit 1) as "order_id?",
                  c.qa_flagged as "qa_flagged!"
           from calls c left join customer_accounts a on a.id = c.customer_account_id where c.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn call_recording(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    Ok(
        sqlx::query_scalar!("select recording_url from calls where id = $1", id)
            .fetch_optional(conn)
            .await?
            .flatten(),
    )
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TurnRow {
    pub speaker: String,
    pub text_english: Option<String>,
    pub text_original: Option<String>,
    pub language: Option<String>,
    pub started_ms: Option<i32>,
    pub latency_ms: Option<i32>,
    pub tool_name: Option<String>,
}

/// # Errors
/// Database error.
pub async fn call_turns(conn: &mut PgConnection, id: Uuid) -> Result<Vec<TurnRow>, sqlx::Error> {
    sqlx::query_as!(
        TurnRow,
        "select speaker, text_english, text_original, language, started_ms, latency_ms, tool_name
         from call_turns where call_id = $1 order by started_ms nulls last, created_at",
        id
    )
    .fetch_all(conn)
    .await
}

// ---------- customers ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct CustomerRow {
    pub id: Uuid,
    pub account_code: String,
    pub business_name: String,
    pub route_name: Option<String>,
    pub price_list_name: Option<String>,
    pub payment_type: String,
    pub credit_limit_cents: i64,
    pub balance_cents: i64,
    pub overdue_cents: i64,
    pub status: String,
    pub contacts: i64,
    pub last_order_at: Option<DateTime<Utc>>,
}

/// # Errors
/// Database error.
pub async fn list_customers(
    conn: &mut PgConnection,
    q: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CustomerRow>, i64), sqlx::Error> {
    let q = q.map(|s| format!("%{}%", s.trim().to_lowercase()));
    let rows = sqlx::query_as!(
        CustomerRow,
        r#"select a.id, a.account_code, a.business_name, r.name as "route_name?", pl.name as "price_list_name?",
                  a.payment_type, a.credit_limit_cents, a.balance_cents, a.overdue_cents, a.status,
                  (select count(*) from customer_contacts c where c.customer_account_id = a.id) as "contacts!",
                  (select max(o.created_at) from orders o where o.customer_account_id = a.id and o.status <> 'draft') as "last_order_at?"
           from customer_accounts a left join routes r on r.id = a.route_id left join price_lists pl on pl.id = a.price_list_id
           where $1::text is null or lower(a.business_name) like $1 or lower(a.account_code) like $1
              or exists (select 1 from customer_contacts c where c.customer_account_id = a.id
                         and (lower(c.name) like $1 or c.phone_e164 like $1))
           order by a.business_name limit $2 offset $3"#,
        q,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await?;
    let total = sqlx::query_scalar!(
        r#"select count(*) as "n!" from customer_accounts a
           where $1::text is null or lower(a.business_name) like $1 or lower(a.account_code) like $1
              or exists (select 1 from customer_contacts c where c.customer_account_id = a.id
                         and (lower(c.name) like $1 or c.phone_e164 like $1))"#,
        q
    )
    .fetch_one(conn)
    .await?;
    Ok((rows, total))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CustomerDetail {
    pub id: Uuid,
    pub account_code: String,
    pub business_name: String,
    pub vat_number: Option<String>,
    pub billing_address: Option<String>,
    pub delivery_address: Option<String>,
    pub route_id: Option<Uuid>,
    pub route_name: Option<String>,
    pub price_list_id: Option<Uuid>,
    pub price_list_name: Option<String>,
    pub credit_limit_cents: i64,
    pub balance_cents: i64,
    pub overdue_cents: i64,
    pub terms: Option<String>,
    pub payment_type: String,
    pub status: String,
    pub external_ref: Option<String>,
}

/// # Errors
/// Database error.
pub async fn customer(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<CustomerDetail>, sqlx::Error> {
    sqlx::query_as!(
        CustomerDetail,
        r#"select a.id, a.account_code, a.business_name, a.vat_number, a.billing_address, a.delivery_address,
                  a.route_id, r.name as "route_name?", a.price_list_id, pl.name as "price_list_name?",
                  a.credit_limit_cents, a.balance_cents, a.overdue_cents, a.terms, a.payment_type, a.status, a.external_ref
           from customer_accounts a left join routes r on r.id = a.route_id left join price_lists pl on pl.id = a.price_list_id
           where a.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ContactRow {
    pub id: Uuid,
    pub name: String,
    pub phone_e164: Option<String>,
    pub email: Option<String>,
    pub whatsapp_opt_in: bool,
    pub can_order: bool,
    pub can_hear_balance: bool,
    pub preferred_language: String,
}

/// # Errors
/// Database error.
pub async fn contacts(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Vec<ContactRow>, sqlx::Error> {
    sqlx::query_as!(
        ContactRow,
        "select id, name, phone_e164, email, whatsapp_opt_in, can_order, can_hear_balance, preferred_language
         from customer_contacts where customer_account_id = $1 order by name",
        account_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn customer_orders(
    conn: &mut PgConnection,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"select o.id, o.order_number, o.status, o.hold_reason, o.customer_account_id,
                  a.business_name as "customer_name?", a.account_code as "account_code?",
                  o.total_cents, (select count(*) from order_lines l where l.order_id = o.id) as "line_count!",
                  o.delivery_date, o.created_at, (o.status = 'on_hold') as "needs_attention!"
           from orders o left join customer_accounts a on a.id = o.customer_account_id
           where o.customer_account_id = $1 and o.status <> 'draft' order by o.created_at desc limit $2"#,
        account_id,
        limit
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn customer_calls(
    conn: &mut PgConnection,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<CallRow>, sqlx::Error> {
    sqlx::query_as!(
        CallRow,
        r#"select c.id as "id!", c.started_at as "started_at!", c.duration_s, c.from_e164, c.customer_account_id,
                  a.business_name as "customer_name?", c.language_detected, c.outcome, c.summary,
                  (select o.id from orders o where o.call_id = c.id order by o.created_at desc limit 1) as "order_id?",
                  c.qa_flagged as "qa_flagged!"
           from calls c left join customer_accounts a on a.id = c.customer_account_id
           where c.customer_account_id = $1 order by c.started_at desc limit $2"#,
        account_id,
        limit
    )
    .fetch_all(conn)
    .await
}

pub struct CustomerPatch<'a> {
    pub business_name: Option<&'a str>,
    pub vat_number: Option<&'a str>,
    pub billing_address: Option<&'a str>,
    pub delivery_address: Option<&'a str>,
    pub route_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub credit_limit_cents: Option<i64>,
    pub terms: Option<&'a str>,
    pub payment_type: Option<&'a str>,
    pub status: Option<&'a str>,
}

/// Updates only the fields given.
///
/// # Errors
/// Database error (including bad route or price list ids).
pub async fn update_customer(
    conn: &mut PgConnection,
    id: Uuid,
    p: &CustomerPatch<'_>,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "update customer_accounts set
           business_name = coalesce($2, business_name), vat_number = coalesce($3, vat_number),
           billing_address = coalesce($4, billing_address), delivery_address = coalesce($5, delivery_address),
           route_id = coalesce($6, route_id), price_list_id = coalesce($7, price_list_id),
           credit_limit_cents = coalesce($8, credit_limit_cents), terms = coalesce($9, terms),
           payment_type = coalesce($10, payment_type), status = coalesce($11, status)
         where id = $1",
        id,
        p.business_name,
        p.vat_number,
        p.billing_address,
        p.delivery_address,
        p.route_id,
        p.price_list_id,
        p.credit_limit_cents,
        p.terms,
        p.payment_type,
        p.status
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

/// # Errors
/// Database error (duplicate account code).
pub async fn create_customer(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    account_code: &str,
    business_name: &str,
    payment_type: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into customer_accounts (supplier_id, account_code, business_name, payment_type, price_list_id)
         values ($1, upper($2), $3, $4, (select id from price_lists where supplier_id = $1 and is_default)) returning id",
        supplier_id,
        account_code.trim(),
        business_name.trim(),
        payment_type
    )
    .fetch_one(conn)
    .await
}

pub struct ContactInput<'a> {
    pub name: &'a str,
    pub phone_e164: Option<&'a str>,
    pub email: Option<&'a str>,
    pub whatsapp_opt_in: bool,
    pub can_order: bool,
    pub can_hear_balance: bool,
    pub preferred_language: &'a str,
}

/// # Errors
/// Database error.
pub async fn add_contact(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    account_id: Uuid,
    c: &ContactInput<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into customer_contacts (supplier_id, customer_account_id, name, phone_e164, email, whatsapp_opt_in, can_order, can_hear_balance, preferred_language)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9) returning id",
        supplier_id,
        account_id,
        c.name,
        c.phone_e164,
        c.email,
        c.whatsapp_opt_in,
        c.can_order,
        c.can_hear_balance,
        c.preferred_language
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn update_contact(
    conn: &mut PgConnection,
    id: Uuid,
    c: &ContactInput<'_>,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "update customer_contacts set name = $2, phone_e164 = $3, email = $4, whatsapp_opt_in = $5, can_order = $6,
           can_hear_balance = $7, preferred_language = $8 where id = $1",
        id,
        c.name,
        c.phone_e164,
        c.email,
        c.whatsapp_opt_in,
        c.can_order,
        c.can_hear_balance,
        c.preferred_language
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

/// # Errors
/// Database error.
pub async fn delete_contact(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    // Keep history: orders and calls still point at the contact, so unlink first.
    sqlx::query!(
        "update orders set contact_id = null where contact_id = $1",
        id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update tasks set contact_id = null where contact_id = $1",
        id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update messages set contact_id = null where contact_id = $1",
        id
    )
    .execute(&mut *conn)
    .await?;
    Ok(
        sqlx::query!("delete from customer_contacts where id = $1", id)
            .execute(conn)
            .await?
            .rows_affected()
            > 0,
    )
}

#[allow(dead_code)]
fn _time_type_check(_: NaiveTime) {}
