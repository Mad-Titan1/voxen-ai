//! Queries for confirmations, inbound WhatsApp and staff alerts.
//!
//! Functions named `system_*` run on the owner connection (no tenant set) and
//! always filter by an explicit supplier or id. They are for webhooks and
//! background jobs, which arrive without a logged-in supplier.

use chrono::NaiveDate;
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct OrderForMessage {
    pub order_id: Uuid,
    pub order_number: Option<i64>,
    pub status: String,
    pub total_cents: i64,
    pub delivery_date: Option<NaiveDate>,
    pub customer_account_id: Option<Uuid>,
    pub business_name: Option<String>,
    pub contact_id: Option<Uuid>,
    pub contact_name: Option<String>,
    pub contact_phone: Option<String>,
    pub whatsapp_opt_in: bool,
    pub contact_email: Option<String>,
    pub language: Option<String>,
}

/// Human order reference, e.g. "VX-00042".
#[must_use]
pub fn order_ref(number: Option<i64>, id: Uuid) -> String {
    match number {
        Some(n) => format!("VX-{n:05}"),
        None => id.simple().to_string()[..8].to_uppercase(),
    }
}

/// # Errors
/// Database error.
pub async fn order_for_message(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<OrderForMessage>, sqlx::Error> {
    sqlx::query_as!(
        OrderForMessage,
        r#"select o.id as "order_id!", o.order_number, o.status as "status!", o.total_cents as "total_cents!", o.delivery_date,
                  o.customer_account_id, a.business_name as "business_name?", o.contact_id,
                  c.name as "contact_name?", c.phone_e164 as "contact_phone?",
                  coalesce(c.whatsapp_opt_in, false) as "whatsapp_opt_in!", c.email as "contact_email?",
                  c.preferred_language as "language?"
           from orders o
           left join customer_accounts a on a.id = o.customer_account_id
           left join customer_contacts c on c.id = o.contact_id
           where o.id = $1"#,
        order_id
    )
    .fetch_optional(conn)
    .await
}

pub struct NewMessage<'a> {
    pub supplier_id: Uuid,
    pub channel: &'a str,
    pub direction: &'a str,
    pub template: Option<&'a str>,
    pub to: &'a str,
    pub status: &'a str,
    pub provider_id: Option<&'a str>,
    pub order_id: Option<Uuid>,
    pub contact_id: Option<Uuid>,
    pub body: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// # Errors
/// Database error.
pub async fn insert_message(
    conn: &mut PgConnection,
    m: &NewMessage<'_>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        r#"insert into messages (supplier_id, channel, direction, template, "to", status, provider_id, order_id, contact_id, body, error)
           values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           on conflict (provider_id) where provider_id is not null do update set status = excluded.status
           returning id"#,
        m.supplier_id,
        m.channel,
        m.direction,
        m.template,
        m.to,
        m.status,
        m.provider_id,
        m.order_id,
        m.contact_id,
        m.body,
        m.error
    )
    .fetch_one(conn)
    .await
}

/// Moves an order from awaiting confirmation to confirmed. Returns false when
/// it wasn't waiting (already confirmed, on hold, cancelled...).
///
/// # Errors
/// Database error.
pub async fn confirm_order(
    conn: &mut PgConnection,
    order_id: Uuid,
    via: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        r#"update orders set status = 'confirmed', confirmed_at = now(), confirmed_via = $2
           where id = $1 and status = 'awaiting_confirmation' returning id"#,
        order_id,
        via
    )
    .fetch_optional(conn)
    .await?
    .is_some())
}

/// Phone numbers allowed to confirm an order: every contact on its account.
///
/// # Errors
/// Database error.
pub async fn order_contact_phones(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        r#"select c.phone_e164 from orders o join customer_contacts c on c.customer_account_id = o.customer_account_id
           where o.id = $1 and c.phone_e164 is not null and c.can_order"#,
        order_id
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .flatten()
    .collect())
}

/// # Errors
/// Database error.
pub async fn create_task(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    kind: &str,
    account_id: Option<Uuid>,
    contact_id: Option<Uuid>,
    body: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into tasks (supplier_id, type, customer_account_id, contact_id, body) values ($1, $2, $3, $4, $5) returning id",
        supplier_id,
        kind,
        account_id,
        contact_id,
        body
    )
    .fetch_one(conn)
    .await
}

/// Which supplier and order an order id belongs to (webhooks).
///
/// # Errors
/// Database error.
pub async fn system_order_supplier(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("select supplier_id from orders where id = $1", order_id)
        .fetch_optional(conn)
        .await
}

/// The message we sent that a webhook refers to.
///
/// # Errors
/// Database error.
pub async fn system_message_by_provider(
    conn: &mut PgConnection,
    provider_id: &str,
) -> Result<Option<(Uuid, Option<Uuid>)>, sqlx::Error> {
    Ok(sqlx::query!(
        "select supplier_id, order_id from messages where provider_id = $1",
        provider_id
    )
    .fetch_optional(conn)
    .await?
    .map(|r| (r.supplier_id, r.order_id)))
}

/// The supplier that last messaged this number, for routing inbound texts.
///
/// # Errors
/// Database error.
pub async fn system_last_outbound_to(
    conn: &mut PgConnection,
    phone: &str,
) -> Result<Option<(Uuid, Option<Uuid>)>, sqlx::Error> {
    Ok(sqlx::query!(
        r#"select supplier_id, order_id from messages where "to" = $1 and direction = 'outbound'
           order by created_at desc limit 1"#,
        phone
    )
    .fetch_optional(conn)
    .await?
    .map(|r| (r.supplier_id, r.order_id)))
}

/// # Errors
/// Database error.
pub async fn system_set_message_status(
    conn: &mut PgConnection,
    provider_id: &str,
    status: &str,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "update messages set status = $2 where provider_id = $1 and direction = 'outbound'",
        provider_id,
        status
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Emails of the supplier's owners and sales staff, for alerts.
///
/// # Errors
/// Database error.
pub async fn system_staff_emails(
    conn: &mut PgConnection,
    supplier_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select u.email from memberships m join users u on u.id = m.user_id
           where m.supplier_id = $1 and m.role in ('owner','sales') order by u.email"#,
        supplier_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn system_supplier(
    conn: &mut PgConnection,
    supplier_id: Uuid,
) -> Result<Option<(String, serde_json::Value)>, sqlx::Error> {
    Ok(sqlx::query!(
        "select coalesce(trading_name, name) as \"name!\", settings from suppliers where id = $1",
        supplier_id
    )
    .fetch_optional(conn)
    .await?
    .map(|r| (r.name, r.settings)))
}
