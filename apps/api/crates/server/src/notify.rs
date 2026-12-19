//! Order confirmations, dispatch notices and staff alerts, sent by background jobs.

use chrono::Utc;
use db::messaging::{self as m, NewMessage, OrderForMessage, order_ref};
use hmac::{Hmac, KeyInit, Mac};
use integrations::email::EmailMessage;
use integrations::whatsapp::{TemplateMessage, templates};
use jobs::{Job, JobError, queues};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::AppState;

/// Every queue this module handles.
#[must_use]
pub fn queue_names() -> Vec<String> {
    [
        queues::ORDER_CONFIRMATION,
        queues::CONFIRMATION_CHECK,
        queues::DISPATCH_NOTICE,
        queues::STAFF_ALERT,
        queues::INVOICE_NOTICE,
        queues::ACCOUNTING_PUSH_ORDER,
        queues::ACCOUNTING_INVOICE,
        queues::ACCOUNTING_SYNC,
        queues::CALL_REVIEW,
        queues::MAINTENANCE,
        queues::PAYMENT_LINK_NOTICE,
    ]
    .iter()
    .map(|q| (*q).to_string())
    .collect()
}

fn uuid_field(payload: &Value, key: &str) -> Result<Uuid, JobError> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| JobError::Fail(format!("payload has no {key}")))
}

/// Runs one job.
///
/// # Errors
/// `Retry` for temporary failures, `Fail` when retrying can't help.
pub async fn handle(state: &AppState, job: Job) -> Result<(), JobError> {
    let sid = uuid_field(&job.payload, "supplier_id")?;
    match job.queue.as_str() {
        queues::ORDER_CONFIRMATION => {
            let resend = job
                .payload
                .get("resend")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            send_order_confirmation(state, sid, uuid_field(&job.payload, "order_id")?, resend).await
        }
        queues::CONFIRMATION_CHECK => {
            check_confirmed(state, sid, uuid_field(&job.payload, "order_id")?).await
        }
        queues::DISPATCH_NOTICE => {
            send_dispatch_notice(state, sid, uuid_field(&job.payload, "order_id")?).await
        }
        queues::INVOICE_NOTICE => {
            send_invoice_notice(
                state,
                sid,
                uuid_field(&job.payload, "order_id")?,
                uuid_field(&job.payload, "invoice_id")?,
            )
            .await
        }
        queues::STAFF_ALERT => {
            let subject = job
                .payload
                .get("subject")
                .and_then(Value::as_str)
                .unwrap_or("Voxen alert");
            let body = job
                .payload
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default();
            send_staff_alert(state, sid, subject, body, &job.id.to_string()).await
        }
        queues::ACCOUNTING_PUSH_ORDER => {
            crate::accounting::push_order(state, sid, uuid_field(&job.payload, "order_id")?, &job)
                .await
        }
        queues::ACCOUNTING_INVOICE => {
            crate::accounting::invoice_order(
                state,
                sid,
                uuid_field(&job.payload, "order_id")?,
                &job,
            )
            .await
        }
        queues::ACCOUNTING_SYNC => crate::accounting::sync(state, sid).await,
        queues::CALL_REVIEW => {
            crate::qa_review::review_call(state, sid, uuid_field(&job.payload, "call_id")?).await
        }
        queues::MAINTENANCE => crate::privacy::maintenance(state, sid).await,
        queues::PAYMENT_LINK_NOTICE => {
            crate::billing::send_payment_link(state, sid, uuid_field(&job.payload, "order_id")?)
                .await
        }
        other => Err(JobError::Fail(format!("no handler for queue {other}"))),
    }
}

/// WhatsApp template language for a contact's preferred language.
#[must_use]
pub fn wa_language(preferred: Option<&str>) -> &'static str {
    match preferred {
        Some("af-ZA") => "af",
        Some("zu-ZA") => "zu",
        _ => "en",
    }
}

/// Signed token for the email "Confirm order" link.
#[must_use]
pub fn confirm_token(secret: &str, order_id: Uuid) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(b"confirm-order:");
    mac.update(order_id.as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..16])
}

/// Constant-time check of a confirm token.
#[must_use]
pub fn confirm_token_ok(secret: &str, order_id: Uuid, token: &str) -> bool {
    let Ok(given) = hex::decode(token) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(b"confirm-order:");
    mac.update(order_id.as_bytes());
    mac.verify_truncated_left(&given).is_ok() && given.len() == 16
}

/// A short signed token for a public link to one record (`purpose` keeps links for
/// different things apart).
#[must_use]
pub fn signed_token(secret: &str, purpose: &str, id: Uuid) -> String {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(purpose.as_bytes());
    mac.update(b":");
    mac.update(id.as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..16])
}

/// Constant-time check of [`signed_token`].
#[must_use]
pub fn signed_token_ok(secret: &str, purpose: &str, id: Uuid, token: &str) -> bool {
    let Ok(given) = hex::decode(token) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(purpose.as_bytes());
    mac.update(b":");
    mac.update(id.as_bytes());
    given.len() == 16 && mac.verify_truncated_left(&given).is_ok()
}

/// Queues a staff alert. Call inside the transaction that caused it.
///
/// # Errors
/// Database error.
pub async fn queue_staff_alert(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    subject: &str,
    body: &str,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::STAFF_ALERT,
        &json!({"supplier_id": supplier_id, "subject": subject, "body": body}),
        None,
        None,
    )
    .await?;
    Ok(())
}

/// Queues the customer's confirmation message. Safe to call twice.
///
/// # Errors
/// Database error.
pub async fn queue_order_confirmation(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::ORDER_CONFIRMATION,
        &json!({"supplier_id": supplier_id, "order_id": order_id}),
        None,
        Some(&format!("confirm:{order_id}")),
    )
    .await?;
    Ok(())
}

/// Sends the confirmation again (staff pressed "resend").
///
/// # Errors
/// Database error.
pub async fn queue_resend_confirmation(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::ORDER_CONFIRMATION,
        &json!({"supplier_id": supplier_id, "order_id": order_id, "resend": true}),
        None,
        None,
    )
    .await?;
    Ok(())
}

/// Sends the customer a link to their tax invoice.
///
/// # Errors
/// Database error.
pub async fn queue_invoice_notice(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
    invoice_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::INVOICE_NOTICE,
        &json!({"supplier_id": supplier_id, "order_id": order_id, "invoice_id": invoice_id}),
        None,
        Some(&format!("invoice-notice:{invoice_id}")),
    )
    .await?;
    Ok(())
}

/// Tells the customer their order is on its way.
///
/// # Errors
/// Database error.
pub async fn queue_dispatch_notice(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::DISPATCH_NOTICE,
        &json!({"supplier_id": supplier_id, "order_id": order_id}),
        None,
        Some(&format!("dispatch:{order_id}")),
    )
    .await?;
    Ok(())
}

fn items_text(lines: &[db::agent::LineRow]) -> String {
    let mut s = lines
        .iter()
        .map(|l| format!("{} x {}", l.qty, l.description))
        .collect::<Vec<_>>()
        .join(", ");
    if s.chars().count() > 700 {
        s = s.chars().take(690).collect::<String>() + "...";
    }
    s
}

fn delivery_text(o: &OrderForMessage) -> String {
    o.delivery_date.map_or_else(
        || "to be confirmed".into(),
        |d| d.format("%A %-d %B").to_string(),
    )
}

pub(crate) async fn supplier_name(conn: &mut PgConnection) -> Result<String, JobError> {
    Ok(db::agent::supplier_settings(conn)
        .await?
        .map(|s| s.trading_name.unwrap_or(s.name))
        .unwrap_or_else(|| "your supplier".into()))
}

pub(crate) async fn already_sent(
    conn: &mut PgConnection,
    order_id: Uuid,
    template: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        "select exists(select 1 from messages where order_id = $1 and template = $2 and direction = 'outbound' and status <> 'failed')",
        order_id,
        template
    )
    .fetch_one(conn)
    .await?
    .unwrap_or(false))
}

async fn send_order_confirmation(
    state: &AppState,
    sid: Uuid,
    order_id: Uuid,
    resend: bool,
) -> Result<(), JobError> {
    let cfg = &state.cfg;
    let mut tx = db::begin_tenant(&state.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let Some(o) = m::order_for_message(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    if o.status != "awaiting_confirmation" {
        return Ok(());
    }
    if !resend && already_sent(&mut tx, order_id, templates::ORDER_CONFIRMATION).await? {
        return Ok(());
    }
    let lines = db::agent::order_lines(&mut tx, order_id).await?;
    let name = supplier_name(&mut tx).await?;
    let reference = order_ref(o.order_number, order_id);
    let total = domain::format_rand(o.total_cents);
    let mut sent = false;

    if let (true, Some(phone)) = (o.whatsapp_opt_in, o.contact_phone.as_deref()) {
        let msg = TemplateMessage {
            to_e164: phone.to_string(),
            template: templates::ORDER_CONFIRMATION,
            language: wa_language(o.language.as_deref()).into(),
            body_params: vec![
                name.clone(),
                reference.clone(),
                items_text(&lines),
                total.clone(),
                delivery_text(&o),
            ],
            button_payloads: vec![format!("confirm:{order_id}"), format!("change:{order_id}")],
        };
        match cfg.whatsapp.send_template(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    templates::ORDER_CONFIRMATION,
                    phone,
                    "sent",
                    Some(&id),
                    None,
                )
                .await?;
                sent = true;
            }
            Err(e) if e.is_temporary() => return Err(JobError::Retry(e.to_string())),
            Err(e) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    templates::ORDER_CONFIRMATION,
                    phone,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?;
            }
        }
    }

    if !sent && let Some(email) = o.contact_email.clone() {
        let link = format!(
            "{}/confirm/{order_id}/{}",
            cfg.public_api_url.trim_end_matches('/'),
            confirm_token(&cfg.session_secret, order_id)
        );
        let text = format!(
            "Hi {},\n\nThanks for your order {reference} with {name}.\n\n{}\n\nTotal incl. VAT: {total}\nDelivery: {}\n\nPlease confirm it here: {link}\n\nIf something is wrong, just reply to this email or call us.\n",
            o.contact_name.as_deref().unwrap_or("there"),
            lines
                .iter()
                .map(|l| format!("- {} x {}", l.qty, l.description))
                .collect::<Vec<_>>()
                .join("\n"),
            delivery_text(&o),
        );
        let msg = EmailMessage {
            to: vec![email.clone()],
            subject: format!("Please confirm your order {reference}"),
            text,
            html: None,
            idempotency_key: (!resend).then(|| format!("confirm-{order_id}")),
        };
        match cfg.email.send(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    templates::ORDER_CONFIRMATION,
                    &email,
                    "sent",
                    Some(&id),
                    None,
                )
                .await?;
                sent = true;
            }
            Err(e) if e.is_temporary() => return Err(JobError::Retry(e.to_string())),
            Err(e) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    templates::ORDER_CONFIRMATION,
                    &email,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?;
            }
        }
    }

    if sent {
        jobs::enqueue(
            &mut tx,
            queues::CONFIRMATION_CHECK,
            &json!({"supplier_id": sid, "order_id": order_id}),
            Some(Utc::now() + cfg.confirmation_check_after),
            Some(&format!("check:{order_id}")),
        )
        .await?;
    } else {
        let body = format!(
            "Order {reference} for {} ({total}) needs a phone confirmation: no WhatsApp or email on file, or sending failed.",
            o.business_name.as_deref().unwrap_or("an unknown customer")
        );
        m::create_task(
            &mut tx,
            sid,
            "unconfirmed_order",
            o.customer_account_id,
            o.contact_id,
            &body,
        )
        .await?;
        queue_staff_alert(
            &mut tx,
            sid,
            &format!("Confirm order {reference} by phone"),
            &body,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn record(
    conn: &mut PgConnection,
    sid: Uuid,
    o: &OrderForMessage,
    channel: &str,
    template: &str,
    to: &str,
    status: &str,
    provider_id: Option<&str>,
    error: Option<&str>,
) -> Result<(), sqlx::Error> {
    m::insert_message(
        conn,
        &NewMessage {
            supplier_id: sid,
            channel,
            direction: "outbound",
            template: Some(template),
            to,
            status,
            provider_id,
            order_id: Some(o.order_id),
            contact_id: o.contact_id,
            body: None,
            error,
        },
    )
    .await?;
    Ok(())
}

async fn check_confirmed(state: &AppState, sid: Uuid, order_id: Uuid) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&state.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let Some(o) = m::order_for_message(&mut tx, order_id).await? else {
        return Ok(());
    };
    if o.status != "awaiting_confirmation" {
        return Ok(());
    }
    let reference = order_ref(o.order_number, order_id);
    let body = format!(
        "Order {reference} for {} ({}) hasn't been confirmed yet. Please give them a call.",
        o.business_name.as_deref().unwrap_or("a customer"),
        domain::format_rand(o.total_cents)
    );
    m::create_task(
        &mut tx,
        sid,
        "unconfirmed_order",
        o.customer_account_id,
        o.contact_id,
        &body,
    )
    .await?;
    queue_staff_alert(
        &mut tx,
        sid,
        &format!("Order {reference} not confirmed"),
        &body,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn send_dispatch_notice(state: &AppState, sid: Uuid, order_id: Uuid) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&state.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let Some(o) = m::order_for_message(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    if already_sent(&mut tx, order_id, templates::DISPATCH_NOTICE).await? {
        return Ok(());
    }
    let name = supplier_name(&mut tx).await?;
    let reference = order_ref(o.order_number, order_id);
    if let (true, Some(phone)) = (o.whatsapp_opt_in, o.contact_phone.as_deref()) {
        let msg = TemplateMessage {
            to_e164: phone.to_string(),
            template: templates::DISPATCH_NOTICE,
            language: wa_language(o.language.as_deref()).into(),
            body_params: vec![name, reference, delivery_text(&o)],
            button_payloads: vec![],
        };
        match state.cfg.whatsapp.send_template(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    templates::DISPATCH_NOTICE,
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
                    templates::DISPATCH_NOTICE,
                    phone,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?
            }
        }
    } else if let Some(email) = o.contact_email.clone() {
        let msg = EmailMessage {
            to: vec![email.clone()],
            subject: format!("Your order {reference} is on its way"),
            text: format!(
                "Your order {reference} from {name} has been dispatched for {}.",
                delivery_text(&o)
            ),
            html: None,
            idempotency_key: Some(format!("dispatch-{order_id}")),
        };
        match state.cfg.email.send(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    templates::DISPATCH_NOTICE,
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
                    templates::DISPATCH_NOTICE,
                    &email,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn send_invoice_notice(
    state: &AppState,
    sid: Uuid,
    order_id: Uuid,
    invoice_id: Uuid,
) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&state.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let Some(o) = m::order_for_message(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    if already_sent(&mut tx, order_id, templates::INVOICE).await? {
        return Ok(());
    }
    let name = supplier_name(&mut tx).await?;
    let reference = order_ref(o.order_number, order_id);
    let Some((number, total)) = sqlx::query!(
        "select number, total_cents from invoices where id = $1",
        invoice_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| {
        (
            crate::invoices::invoice_display_number(r.number),
            r.total_cents,
        )
    }) else {
        return Err(JobError::Fail("invoice not found".into()));
    };
    let link = crate::invoices::public_link(state, invoice_id);
    if let (true, Some(phone)) = (o.whatsapp_opt_in, o.contact_phone.as_deref()) {
        let msg = TemplateMessage {
            to_e164: phone.to_string(),
            template: templates::INVOICE,
            language: wa_language(o.language.as_deref()).into(),
            body_params: vec![
                name.clone(),
                number.clone(),
                domain::format_rand(total),
                link.clone(),
            ],
            button_payloads: vec![],
        };
        match state.cfg.whatsapp.send_template(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "whatsapp",
                    templates::INVOICE,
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
                    templates::INVOICE,
                    phone,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?
            }
        }
    } else if let Some(email) = o.contact_email.clone() {
        let msg = EmailMessage {
            to: vec![email.clone()],
            subject: format!("Tax invoice {number} from {name}"),
            text: format!(
                "Tax invoice {number} for order {reference} ({}) from {name}: {link}",
                domain::format_rand(total)
            ),
            html: None,
            idempotency_key: Some(format!("invoice-{invoice_id}")),
        };
        match state.cfg.email.send(&msg).await {
            Ok(id) => {
                record(
                    &mut tx,
                    sid,
                    &o,
                    "email",
                    templates::INVOICE,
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
                    templates::INVOICE,
                    &email,
                    "failed",
                    None,
                    Some(&e.to_string()),
                )
                .await?
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn send_staff_alert(
    state: &AppState,
    sid: Uuid,
    subject: &str,
    body: &str,
    key: &str,
) -> Result<(), JobError> {
    let mut conn = state.pool.acquire().await?;
    let mut to = m::system_staff_emails(&mut conn, sid).await?;
    let settings = m::system_supplier(&mut conn, sid)
        .await?
        .map(|(_, s)| s)
        .unwrap_or_default();
    if let Some(extra) = settings.get("alert_emails").and_then(Value::as_array) {
        to.extend(extra.iter().filter_map(Value::as_str).map(str::to_string));
    }
    to.sort();
    to.dedup();
    if !to.is_empty() {
        let msg = EmailMessage {
            to,
            subject: format!("[Voxen] {subject}"),
            text: format!("{body}\n\nOpen the dashboard: {}", state.cfg.app_base_url),
            html: None,
            idempotency_key: Some(format!("alert-{key}")),
        };
        state.cfg.email.send(&msg).await.map_err(|e| {
            if e.is_temporary() {
                JobError::Retry(e.to_string())
            } else {
                JobError::Fail(e.to_string())
            }
        })?;
    }
    if let Some(phone) = settings.get("alert_whatsapp").and_then(Value::as_str) {
        let msg = TemplateMessage {
            to_e164: phone.to_string(),
            template: templates::STAFF_ALERT,
            language: "en".into(),
            body_params: vec![format!("{subject}: {body}").chars().take(900).collect()],
            button_payloads: vec![],
        };
        if let Err(e) = state.cfg.whatsapp.send_template(&msg).await {
            tracing::warn!(error = %e, "staff WhatsApp alert failed; email was still sent");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_tokens() {
        let id = Uuid::new_v4();
        let t = confirm_token("s", id);
        assert_eq!(t.len(), 32);
        assert!(confirm_token_ok("s", id, &t));
        assert!(!confirm_token_ok("other", id, &t));
        assert!(!confirm_token_ok("s", Uuid::new_v4(), &t));
        assert!(!confirm_token_ok("s", id, &t[..30]));
        assert!(!confirm_token_ok("s", id, "zz"));
    }

    #[test]
    fn languages() {
        assert_eq!(wa_language(Some("af-ZA")), "af");
        assert_eq!(wa_language(Some("zu-ZA")), "zu");
        assert_eq!(wa_language(None), "en");
    }
}
