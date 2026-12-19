//! Phase 8: Voxen's own subscription (Paystack), usage, and payment links that
//! suppliers send to cash-on-delivery customers (Yoco or Paystack).
//!
//! No card number is ever spoken, captured or stored: customers pay on the
//! provider's page and we only hear back through signed webhooks.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Utc};
use integrations::email::EmailMessage;
use integrations::payments::{CheckoutReq, PaymentLinks, paystack_signature_ok, yoco_signature_ok};
use integrations::whatsapp::{TemplateMessage, templates};
use jobs::{JobError, queues};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::Staff;
use crate::notify::{already_sent, record, supplier_name, wa_language};

/// Voxen's plans. Prices in cents incl. VAT; minutes of calls included per month.
pub const PLANS: &[(&str, &str, i64, i64)] = &[
    ("starter", "Starter", 149_900, 500),
    ("growth", "Growth", 299_900, 1_500),
    ("scale", "Scale", 699_900, 5_000),
];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/billing", get(billing))
        .route("/api/v1/billing/subscribe", post(subscribe))
        .route(
            "/api/v1/orders/{id}/payment-link",
            post(create_payment_link),
        )
        .route("/webhooks/paystack", post(paystack_webhook))
        .route("/webhooks/yoco", post(yoco_webhook))
        .route("/pay/fake/{reference}", get(fake_page).post(fake_pay))
}

// ---------- usage ----------

#[derive(Debug, Serialize, ToSchema, Default)]
pub struct Usage {
    /// First day of the month, SAST.
    pub month: String,
    pub calls: i64,
    /// Rounded up per call, like phone billing.
    pub minutes: i64,
    pub orders: i64,
}

fn month_start(now: DateTime<Utc>) -> chrono::NaiveDate {
    let sast = now + chrono::Duration::hours(2);
    chrono::NaiveDate::from_ymd_opt(sast.year(), sast.month(), 1).unwrap_or_default()
}

/// This month's calls, minutes and phone orders.
///
/// # Errors
/// Database error.
pub async fn usage(conn: &mut PgConnection, now: DateTime<Utc>) -> Result<Usage, sqlx::Error> {
    let month = month_start(now);
    let r = sqlx::query!(
        r#"select count(*) as "calls!", coalesce(sum((coalesce(duration_s, 0) + 59) / 60), 0)::bigint as "minutes!",
                  (select count(*) from orders o where o.call_id is not null and o.status not in ('draft','cancelled')
                     and o.created_at >= ($1::date::timestamp at time zone 'Africa/Johannesburg')) as "orders!"
           from calls where started_at >= ($1::date::timestamp at time zone 'Africa/Johannesburg')"#,
        month
    )
    .fetch_one(conn)
    .await?;
    Ok(Usage {
        month: month.to_string(),
        calls: r.calls,
        minutes: r.minutes,
        orders: r.orders,
    })
}

/// Saves this month's usage for the founder's reports and billing. Runs daily.
///
/// # Errors
/// Database error.
pub async fn record_usage(
    conn: &mut PgConnection,
    sid: Uuid,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    let u = usage(conn, now).await?;
    let month = month_start(now);
    sqlx::query!(
        "insert into usage_records (supplier_id, month, minutes_used, calls, seconds_used, orders)
         values ($1, $2, $3::bigint, $4, $5, $6)
         on conflict (supplier_id, month) do update set minutes_used = excluded.minutes_used,
           calls = excluded.calls, seconds_used = excluded.seconds_used, orders = excluded.orders",
        sid,
        month,
        u.minutes,
        i32::try_from(u.calls).unwrap_or(i32::MAX),
        u.minutes * 60,
        i32::try_from(u.orders).unwrap_or(i32::MAX)
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------- subscription ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct PlanOut {
    pub code: String,
    pub name: String,
    pub price_cents: i64,
    pub minutes: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BillingOut {
    /// trial | starter | growth | scale
    pub plan: String,
    /// trialing | active | past_due | cancelled
    pub status: String,
    pub current_period_end: Option<DateTime<Utc>>,
    pub usage: Usage,
    pub included_minutes: Option<i64>,
    pub plans: Vec<PlanOut>,
    /// False when Paystack isn't set up: subscribing is simulated.
    pub live: bool,
    pub can_edit: bool,
    /// Who makes payment links for customers: yoco | paystack | fake
    pub payment_links: String,
}

async fn billing_out(
    st: &AppState,
    staff: &Staff,
    conn: &mut PgConnection,
) -> Result<BillingOut, ApiError> {
    let plan: String = sqlx::query_scalar!(
        "select plan from suppliers where id = $1",
        staff.supplier_id
    )
    .fetch_one(&mut *conn)
    .await?;
    let sub = sqlx::query!(
        "select status, current_period_end from subscriptions where supplier_id = $1",
        staff.supplier_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    let usage = usage(conn, Utc::now()).await?;
    Ok(BillingOut {
        included_minutes: PLANS.iter().find(|p| p.0 == plan).map(|p| p.3),
        plan,
        status: sub
            .as_ref()
            .map_or_else(|| "trialing".into(), |s| s.status.clone()),
        current_period_end: sub.and_then(|s| s.current_period_end),
        usage,
        plans: PLANS
            .iter()
            .map(|(code, name, price, minutes)| PlanOut {
                code: (*code).into(),
                name: (*name).into(),
                price_cents: *price,
                minutes: *minutes,
            })
            .collect(),
        live: st.cfg.paystack.is_some(),
        can_edit: staff.require(&[]).is_ok(),
        payment_links: st.cfg.payment_links.provider().into(),
    })
}

/// Plan, subscription status and this month's usage.
#[utoipa::path(get, path = "/api/v1/billing", responses((status = 200, body = BillingOut)), tag = "dashboard")]
pub async fn billing(State(st): State<AppState>, staff: Staff) -> ApiResult<BillingOut> {
    staff.require(&["accounts"])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    let out = billing_out(&st, &staff, &mut tx).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SubscribeReq {
    /// starter | growth | scale
    pub plan: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SubscribeRes {
    /// Send the browser here (Paystack's page, or back to Settings in test mode).
    pub url: String,
}

async fn activate(
    conn: &mut PgConnection,
    sid: Uuid,
    plan: &str,
    customer_ref: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into subscriptions (supplier_id, provider, plan_code, status, provider_customer_ref, current_period_end)
         values ($1, 'paystack', $2, 'active', $3, now() + interval '1 month')
         on conflict (supplier_id) do update set plan_code = excluded.plan_code, status = 'active',
           provider_customer_ref = coalesce(excluded.provider_customer_ref, subscriptions.provider_customer_ref),
           current_period_end = excluded.current_period_end",
        sid,
        plan,
        customer_ref
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!("update suppliers set plan = $2 where id = $1", sid, plan)
        .execute(conn)
        .await?;
    Ok(())
}

/// Starts a subscription on Paystack (owner only).
#[utoipa::path(post, path = "/api/v1/billing/subscribe", request_body = SubscribeReq, responses((status = 200, body = SubscribeRes)), tag = "dashboard")]
pub async fn subscribe(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<SubscribeReq>,
) -> ApiResult<SubscribeRes> {
    staff.require(&[])?;
    let Some((code, _, price, _)) = PLANS.iter().find(|p| p.0 == req.plan) else {
        return Err(ApiError::BadRequest("Unknown plan.".into()));
    };
    let back = format!("{}/settings?tab=Billing", st.cfg.app_base_url);
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    let url = match (
        &st.cfg.paystack,
        st.cfg.paystack_plans.iter().find(|p| p.0 == *code),
    ) {
        (Some(paystack), Some((_, plan_code))) => {
            let checkout = paystack
                .initialize(&CheckoutReq {
                    reference: format!("sub-{}-{}", staff.supplier_id.simple(), Utc::now().timestamp()),
                    amount_cents: *price,
                    email: staff.session.email.clone(),
                    return_url: back,
                    metadata: json!({"kind": "subscription", "supplier_id": staff.supplier_id, "plan": code}),
                    plan: Some(plan_code.clone()),
                })
                .await
                .map_err(|e| ApiError::Conflict(format!("Couldn't reach Paystack: {e}")))?;
            checkout.url
        }
        (Some(_), None) => {
            return Err(ApiError::Conflict(format!(
                "Paystack plan code for {code} isn't set (PAYSTACK_PLAN_{}).",
                code.to_uppercase()
            )));
        }
        (None, _) => {
            // Test mode: no money moves.
            activate(&mut tx, staff.supplier_id, code, None).await?;
            format!("{back}&subscribed=test")
        }
    };
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "billing.subscribe",
        code,
        None,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(SubscribeRes { url }))
}

// ---------- payment links ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct PaymentLinkOut {
    pub id: Uuid,
    pub url: String,
    /// open | paid | expired | cancelled
    pub status: String,
    pub amount_cents: i64,
    /// yoco | paystack | fake
    pub provider: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("{0}")]
    NotReady(String),
    #[error(transparent)]
    Provider(#[from] integrations::ProviderError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl From<LinkError> for ApiError {
    fn from(e: LinkError) -> Self {
        match e {
            LinkError::NotReady(m) => Self::Conflict(m),
            LinkError::Provider(p) => Self::Conflict(format!("The payment provider said: {p}")),
            LinkError::Db(d) => d.into(),
        }
    }
}

/// The order's open link, or a new one. Inside the caller's tenant transaction.
///
/// # Errors
/// Order not payable, provider refused, or database error.
pub async fn ensure_link(
    st: &AppState,
    conn: &mut PgConnection,
    sid: Uuid,
    order_id: Uuid,
) -> Result<PaymentLinkOut, LinkError> {
    if let Some(l) = sqlx::query_as!(
        PaymentLinkOut,
        r#"select id, url, status, amount_cents, provider from payment_links
           where order_id = $1 and status in ('open','paid') order by created_at desc limit 1"#,
        order_id
    )
    .fetch_optional(&mut *conn)
    .await?
    {
        return Ok(l);
    }
    let o = sqlx::query!(
        r#"select o.status as "status!", o.total_cents as "total_cents!", o.paid_at, o.order_number,
                  c.email as "email?"
           from orders o left join customer_contacts c on c.id = o.contact_id
           left join customer_accounts a on a.id = o.customer_account_id where o.id = $1"#,
        order_id
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LinkError::NotReady("Order not found.".into()))?;
    if o.paid_at.is_some() {
        return Err(LinkError::NotReady("This order is already paid.".into()));
    }
    if matches!(o.status.as_str(), "draft" | "cancelled") || o.total_cents <= 0 {
        return Err(LinkError::NotReady(
            "Only confirmed orders with a total can get a payment link.".into(),
        ));
    }
    let id = Uuid::new_v4();
    let reference = format!("pl-{}", id.simple());
    let checkout = st
        .cfg
        .payment_links
        .create(&CheckoutReq {
            reference: reference.clone(),
            amount_cents: o.total_cents,
            // Paystack insists on an email; customers without one get a per-order alias.
            email: o
                .email
                .unwrap_or_else(|| format!("pay+{}@voxen.invalid", id.simple())),
            return_url: format!("{}/paid", st.cfg.public_api_url),
            metadata: json!({"kind": "payment_link", "payment_link_id": id, "supplier_id": sid, "order_id": order_id}),
            plan: None,
        })
        .await?;
    let provider = st.cfg.payment_links.provider();
    sqlx::query!(
        "insert into payment_links (id, supplier_id, order_id, provider, provider_ref, url, amount_cents)
         values ($1, $2, $3, $4, $5, $6, $7)",
        id,
        sid,
        order_id,
        provider,
        checkout.provider_ref,
        checkout.url,
        o.total_cents
    )
    .execute(&mut *conn)
    .await?;
    Ok(PaymentLinkOut {
        id,
        url: checkout.url,
        status: "open".into(),
        amount_cents: o.total_cents,
        provider: provider.into(),
    })
}

/// Queues sending the customer a payment link (made in the job if needed).
///
/// # Errors
/// Database error.
pub async fn queue_payment_link(
    conn: &mut PgConnection,
    sid: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::PAYMENT_LINK_NOTICE,
        &json!({"supplier_id": sid, "order_id": order_id}),
        None,
        Some(&format!("payment-link:{order_id}")),
    )
    .await?;
    Ok(())
}

/// After confirmation: cash-on-delivery customers get a link automatically,
/// unless the supplier turned `auto_payment_links` off.
///
/// # Errors
/// Database error.
pub async fn order_confirmed(
    conn: &mut PgConnection,
    sid: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    let r = sqlx::query!(
        r#"select a.payment_type as "payment_type?", (s.settings->>'auto_payment_links') as auto
           from orders o join suppliers s on s.id = o.supplier_id
           left join customer_accounts a on a.id = o.customer_account_id where o.id = $1"#,
        order_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(r) = r
        && r.payment_type.as_deref() == Some("cod")
        && r.auto.as_deref() != Some("false")
    {
        queue_payment_link(conn, sid, order_id).await?;
    }
    Ok(())
}

/// Makes a payment link for an order and sends it to the customer.
#[utoipa::path(post, path = "/api/v1/orders/{id}/payment-link", params(("id" = Uuid, Path)), responses((status = 200, body = PaymentLinkOut), (status = 409)), tag = "dashboard")]
pub async fn create_payment_link(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<PaymentLinkOut> {
    staff.require(&["sales", "accounts"])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    let link = ensure_link(&st, &mut tx, staff.supplier_id, id).await?;
    queue_payment_link(&mut tx, staff.supplier_id, id).await?;
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "order.payment_link",
        "order",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(link))
}

/// Job: make sure there's a link, then WhatsApp it (or email it).
///
/// # Errors
/// Retry on temporary failures.
pub async fn send_payment_link(st: &AppState, sid: Uuid, order_id: Uuid) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&st.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if already_sent(&mut tx, order_id, templates::PAYMENT_LINK).await? {
        return Ok(());
    }
    let link = match ensure_link(st, &mut tx, sid, order_id).await {
        Ok(l) => l,
        Err(LinkError::NotReady(m)) => return Err(JobError::Fail(m)),
        Err(LinkError::Provider(p)) if p.is_temporary() => {
            return Err(JobError::Retry(p.to_string()));
        }
        Err(e) => return Err(JobError::Fail(e.to_string())),
    };
    if link.status == "paid" {
        tx.commit().await?;
        return Ok(());
    }
    let Some(o) = db::messaging::order_for_message(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    let name = supplier_name(&mut tx).await?;
    let reference = db::messaging::order_ref(o.order_number, order_id);
    let amount = domain::format_rand(link.amount_cents);
    let tpl = templates::PAYMENT_LINK;
    if let (true, Some(phone)) = (o.whatsapp_opt_in, o.contact_phone.as_deref()) {
        let msg = TemplateMessage {
            to_e164: phone.to_string(),
            template: tpl,
            language: wa_language(o.language.as_deref()).into(),
            body_params: vec![name, reference, amount, link.url.clone()],
            button_payloads: vec![],
        };
        match st.cfg.whatsapp.send_template(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    tpl,
                    phone,
                    "sent",
                    Some(&id),
                    None,
                )
                .await?
            }
            Err(e) if e.is_temporary() => return Err(JobError::Retry(e.to_string())),
            Err(e) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    tpl,
                    phone,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?;
            }
        }
    } else if let Some(email) = o.contact_email.clone() {
        let msg = EmailMessage {
            to: vec![email.clone()],
            subject: format!("Pay for order {reference} from {name}"),
            text: format!(
                "Order {reference} from {name} comes to {amount}. Pay securely here: {}\n\nWe never ask for card details by phone.",
                link.url
            ),
            html: None,
            idempotency_key: Some(format!("payment-link-{}", link.id)),
        };
        match st.cfg.email.send(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    tpl,
                    &email,
                    "sent",
                    Some(&id),
                    None,
                )
                .await?
            }
            Err(e) if e.is_temporary() => return Err(JobError::Retry(e.to_string())),
            Err(e) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    tpl,
                    &email,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Marks a link (and its order) paid. Safe to call twice.
async fn mark_paid(st: &AppState, link_id: Uuid, provider: &str) -> Result<(), ApiError> {
    let mut conn = st.pool.acquire().await?;
    let Some(sid) = sqlx::query_scalar!(
        "select supplier_id from payment_links where id = $1",
        link_id
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        tracing::warn!(%link_id, "payment for an unknown link");
        return Ok(());
    };
    drop(conn);
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order_id = sqlx::query_scalar!(
        "update payment_links set status = 'paid', paid_at = now() where id = $1 and status <> 'paid' returning order_id",
        link_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(order_id) = order_id {
        sqlx::query!(
            "update orders set paid_at = now() where id = $1 and paid_at is null",
            order_id
        )
        .execute(&mut *tx)
        .await?;
        db::dash::audit(
            &mut tx,
            sid,
            &format!("webhook:{provider}"),
            "order.paid",
            "order",
            Some(order_id),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Records a provider event id; false if we've seen it before.
async fn first_time(st: &AppState, provider: &str, event_id: &str) -> Result<bool, ApiError> {
    let mut conn = st.pool.acquire().await?;
    Ok(sqlx::query!(
        "insert into webhook_events (provider, event_id) values ($1, $2) on conflict do nothing",
        provider,
        event_id
    )
    .execute(&mut *conn)
    .await?
    .rows_affected()
        == 1)
}

fn meta_uuid(v: &Value, key: &str) -> Option<Uuid> {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
}

/// Paystack events: subscription payments and payment links.
async fn paystack_webhook(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let Some(paystack) = &st.cfg.paystack else {
        return Ok(StatusCode::NOT_FOUND);
    };
    let sig = headers
        .get("x-paystack-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !paystack_signature_ok(&paystack.secret_key, &body, sig) {
        return Ok(StatusCode::UNAUTHORIZED);
    }
    let v: Value =
        serde_json::from_slice(&body).map_err(|_| ApiError::BadRequest("bad JSON".into()))?;
    let event = v["event"].as_str().unwrap_or("");
    let data = &v["data"];
    let event_id = format!(
        "{event}:{}",
        data["id"]
            .as_i64()
            .map_or_else(|| data["reference"].to_string(), |i| i.to_string())
    );
    if !first_time(&st, "paystack", &event_id).await? {
        return Ok(StatusCode::OK);
    }
    let meta = &data["metadata"];
    let customer_code = data["customer"]["customer_code"].as_str();
    match event {
        "charge.success" => match meta["kind"].as_str() {
            Some("payment_link") => {
                if let Some(id) = meta_uuid(meta, "payment_link_id") {
                    mark_paid(&st, id, "paystack").await?;
                }
            }
            Some("subscription") => {
                if let (Some(sid), Some(plan)) =
                    (meta_uuid(meta, "supplier_id"), meta["plan"].as_str())
                {
                    let mut tx = db::begin_tenant(&st.pool, sid).await?;
                    activate(&mut tx, sid, plan, customer_code).await?;
                    db::dash::audit(&mut tx, sid, "webhook:paystack", "billing.paid", plan, None)
                        .await?;
                    tx.commit().await?;
                }
            }
            _ => {}
        },
        "subscription.create"
        | "invoice.payment_failed"
        | "subscription.disable"
        | "subscription.not_renew" => {
            let status = match event {
                "subscription.create" => "active",
                "invoice.payment_failed" => "past_due",
                _ => "cancelled",
            };
            let code = data["subscription_code"]
                .as_str()
                .or_else(|| data["subscription"]["subscription_code"].as_str());
            let next = data["next_payment_date"]
                .as_str()
                .and_then(|d| d.parse::<DateTime<Utc>>().ok());
            let mut conn = st.pool.acquire().await?;
            sqlx::query!(
                "update subscriptions set status = $1,
                   provider_ref = coalesce($2, provider_ref),
                   email_token = coalesce($3, email_token),
                   current_period_end = coalesce($4, current_period_end)
                 where provider_customer_ref = $5 or ($2::text is not null and provider_ref = $2)",
                status,
                code,
                data["email_token"].as_str(),
                next,
                customer_code
            )
            .execute(&mut *conn)
            .await?;
        }
        _ => {}
    }
    Ok(StatusCode::OK)
}

/// Yoco events: a customer paid a link.
async fn yoco_webhook(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let Some(secret) = &st.cfg.yoco_webhook_secret else {
        return Ok(StatusCode::NOT_FOUND);
    };
    let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
    let id = h("webhook-id");
    if !yoco_signature_ok(
        secret,
        id,
        h("webhook-timestamp"),
        &body,
        h("webhook-signature"),
        Utc::now().timestamp(),
    ) {
        return Ok(StatusCode::UNAUTHORIZED);
    }
    if !first_time(&st, "yoco", id).await? {
        return Ok(StatusCode::OK);
    }
    let v: Value =
        serde_json::from_slice(&body).map_err(|_| ApiError::BadRequest("bad JSON".into()))?;
    if v["type"].as_str() == Some("payment.succeeded") {
        let meta = &v["payload"]["metadata"];
        let link = match meta_uuid(meta, "payment_link_id") {
            Some(id) => Some(id),
            None => match meta["checkoutId"].as_str() {
                Some(checkout) => {
                    let mut conn = st.pool.acquire().await?;
                    sqlx::query_scalar!(
                        "select id from payment_links where provider = 'yoco' and provider_ref = $1",
                        checkout
                    )
                    .fetch_optional(&mut *conn)
                    .await?
                }
                None => None,
            },
        };
        if let Some(link) = link {
            mark_paid(&st, link, "yoco").await?;
        }
    }
    Ok(StatusCode::OK)
}

// ---------- pretend payment page (no keys) ----------

async fn fake_link(
    st: &AppState,
    reference: &str,
) -> Result<Option<(Uuid, i64, String)>, ApiError> {
    if !matches!(st.cfg.payment_links, PaymentLinks::Fake(..)) {
        return Ok(None);
    }
    let mut conn = st.pool.acquire().await?;
    Ok(sqlx::query!(
        "select id, amount_cents, status from payment_links where provider = 'fake' and provider_ref = $1",
        format!("fake-{reference}")
    )
    .fetch_optional(&mut *conn)
    .await?
    .map(|r| (r.id, r.amount_cents, r.status)))
}

async fn fake_page(
    State(st): State<AppState>,
    Path(reference): Path<String>,
) -> Result<Response, ApiError> {
    let Some((_, amount, status)) = fake_link(&st, &reference).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let amount = domain::format_rand(amount);
    let body = if status == "paid" {
        format!("<p>Paid {amount}. Thank you.</p>")
    } else {
        format!(
            "<p><strong>Test payment page.</strong> No real money moves.</p><p>Amount: {amount}</p>\
             <form method=post><button>Pretend to pay</button></form>"
        )
    };
    Ok(Html(format!(
        "<!doctype html><meta name=viewport content='width=device-width'><title>Voxen test payment</title>\
         <body style='font-family:system-ui;max-width:28rem;margin:3rem auto'>{body}</body>"
    ))
    .into_response())
}

async fn fake_pay(
    State(st): State<AppState>,
    Path(reference): Path<String>,
) -> Result<Response, ApiError> {
    let Some((id, ..)) = fake_link(&st, &reference).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    mark_paid(&st, id, "fake").await?;
    fake_page(State(st), Path(reference)).await
}
