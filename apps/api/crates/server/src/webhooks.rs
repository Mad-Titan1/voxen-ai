//! Public endpoints that outside services call: the WhatsApp webhook and the
//! email "confirm order" link. No login; each request proves itself (Meta's
//! signature, or a signed token in the link).

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Form, Router};
use db::messaging::{self as m, NewMessage, order_ref};
use integrations::whatsapp::{InboundEvent, parse_webhook, verify_signature};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::notify::{confirm_token_ok, queue_staff_alert};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/webhooks/whatsapp", get(verify).post(receive))
        .route(
            "/confirm/{order_id}/{token}",
            get(confirm_page).post(confirm_submit),
        )
}

#[derive(Deserialize)]
pub struct VerifyQuery {
    #[serde(rename = "hub.mode")]
    mode: Option<String>,
    #[serde(rename = "hub.verify_token")]
    token: Option<String>,
    #[serde(rename = "hub.challenge")]
    challenge: Option<String>,
}

/// Meta's one-time subscription check.
async fn verify(State(st): State<AppState>, Query(q): Query<VerifyQuery>) -> Response {
    let expected = &st.cfg.whatsapp_verify_token;
    if !expected.is_empty()
        && q.mode.as_deref() == Some("subscribe")
        && q.token.as_deref() == Some(expected.as_str())
    {
        return q.challenge.unwrap_or_default().into_response();
    }
    StatusCode::FORBIDDEN.into_response()
}

/// Button taps, customer texts and delivery statuses.
async fn receive(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let sig = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok());
    let secret = &st.cfg.whatsapp_app_secret;
    if secret.is_empty() {
        if st.cfg.is_production() {
            tracing::error!("WHATSAPP_APP_SECRET is not set: refusing webhook");
            return StatusCode::FORBIDDEN;
        }
        tracing::warn!(
            "WHATSAPP_APP_SECRET is not set: accepting unsigned webhook (development only)"
        );
    } else if !verify_signature(secret, &body, sig) {
        return StatusCode::UNAUTHORIZED;
    }
    for event in parse_webhook(&body) {
        if let Err(e) = handle_event(&st, event).await {
            // Meta retries on non-2xx; a bad event shouldn't block the rest.
            tracing::error!(error = %e, "whatsapp webhook event failed");
        }
    }
    StatusCode::OK
}

enum Action {
    Confirm,
    Change,
}

fn parse_button(payload: &str, text: &str) -> (Option<Action>, Option<Uuid>) {
    let (kind, id) = payload.split_once(':').unwrap_or((payload, ""));
    let id = id.parse().ok();
    let kind = kind.to_lowercase();
    let text = text.to_lowercase();
    let action = if kind == "confirm"
        || text.starts_with("confirm")
        || text == "bevestig"
        || text == "qinisekisa"
    {
        Some(Action::Confirm)
    } else if kind == "change"
        || text.starts_with("change")
        || text == "verander"
        || text == "shintsha"
    {
        Some(Action::Change)
    } else {
        None
    };
    (action, id)
}

async fn handle_event(st: &AppState, event: InboundEvent) -> Result<(), sqlx::Error> {
    let mut conn = st.pool.acquire().await?;
    match event {
        InboundEvent::Status {
            provider_id,
            status,
        } => {
            m::system_set_message_status(&mut conn, &provider_id, &status).await?;
        }
        InboundEvent::Button {
            from,
            payload,
            text,
            context_id,
        } => {
            let (action, mut order_id) = parse_button(&payload, &text);
            if order_id.is_none()
                && let Some(ctx) = context_id.as_deref()
            {
                order_id = m::system_message_by_provider(&mut conn, ctx)
                    .await?
                    .and_then(|(_, o)| o);
            }
            let (Some(action), Some(order_id)) = (action, order_id) else {
                tracing::warn!(%payload, "button tap we can't match to an order");
                return Ok(());
            };
            let Some(sid) = m::system_order_supplier(&mut conn, order_id).await? else {
                return Ok(());
            };
            drop(conn);
            let mut tx = db::begin_tenant(&st.pool, sid).await?;
            let allowed = m::order_contact_phones(&mut tx, order_id).await?;
            if !allowed.iter().any(|p| p == &from) {
                tracing::warn!(%order_id, "button tap from a number not on the account: ignored");
                return Ok(());
            }
            let Some(o) = m::order_for_message(&mut tx, order_id).await? else {
                return Ok(());
            };
            let reference = order_ref(o.order_number, order_id);
            inbound(&mut tx, sid, &from, Some(order_id), o.contact_id, &text).await?;
            match action {
                Action::Confirm => {
                    if m::confirm_order(&mut tx, order_id, "whatsapp").await? {
                        crate::accounting_hooks::order_confirmed(&mut tx, sid, order_id).await?;
                    }
                }
                Action::Change => {
                    let body = format!(
                        "{} asked to change order {reference} ({}). Please call them on {from}.",
                        o.business_name.as_deref().unwrap_or("A customer"),
                        domain::format_rand(o.total_cents)
                    );
                    m::create_task(
                        &mut tx,
                        sid,
                        "order_change",
                        o.customer_account_id,
                        o.contact_id,
                        &body,
                    )
                    .await?;
                    queue_staff_alert(
                        &mut tx,
                        sid,
                        &format!("Change requested on {reference}"),
                        &body,
                    )
                    .await?;
                }
            }
            tx.commit().await?;
        }
        InboundEvent::Text { from, body } => {
            let Some((sid, order_id)) = m::system_last_outbound_to(&mut conn, &from).await? else {
                tracing::info!("WhatsApp text from a number we never messaged: ignored");
                return Ok(());
            };
            drop(conn);
            let mut tx = db::begin_tenant(&st.pool, sid).await?;
            let o = match order_id {
                Some(id) => m::order_for_message(&mut tx, id).await?,
                None => None,
            };
            let contact = o.as_ref().and_then(|o| o.contact_id);
            inbound(&mut tx, sid, &from, order_id, contact, &body).await?;
            let who = o
                .as_ref()
                .and_then(|o| o.business_name.clone())
                .unwrap_or_else(|| from.clone());
            let task = format!("WhatsApp from {who} ({from}): {body}");
            m::create_task(
                &mut tx,
                sid,
                "message",
                o.as_ref().and_then(|o| o.customer_account_id),
                contact,
                &task,
            )
            .await?;
            queue_staff_alert(&mut tx, sid, &format!("WhatsApp message from {who}"), &task).await?;
            tx.commit().await?;
        }
    }
    Ok(())
}

async fn inbound(
    conn: &mut sqlx::PgConnection,
    sid: Uuid,
    from: &str,
    order_id: Option<Uuid>,
    contact_id: Option<Uuid>,
    body: &str,
) -> Result<(), sqlx::Error> {
    m::insert_message(
        conn,
        &NewMessage {
            supplier_id: sid,
            channel: "whatsapp",
            direction: "inbound",
            template: None,
            to: from,
            status: "received",
            provider_id: None,
            order_id,
            contact_id,
            body: Some(body),
            error: None,
        },
    )
    .await?;
    Ok(())
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>body{{font-family:system-ui,sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem;color:#1f2937}}\
         button{{font-size:1.1rem;padding:.7rem 1.4rem;border:0;border-radius:.5rem;background:#047857;color:#fff;cursor:pointer}}</style>\
         </head><body>{body}</body></html>"
    ))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn load_for_link(
    st: &AppState,
    order_id: Uuid,
    token: &str,
) -> Option<(Uuid, m::OrderForMessage)> {
    if st.cfg.session_secret.is_empty()
        || !confirm_token_ok(&st.cfg.session_secret, order_id, token)
    {
        return None;
    }
    let mut conn = st.pool.acquire().await.ok()?;
    let sid = m::system_order_supplier(&mut conn, order_id).await.ok()??;
    drop(conn);
    let mut tx = db::begin_tenant(&st.pool, sid).await.ok()?;
    let o = m::order_for_message(&mut tx, order_id).await.ok()??;
    Some((sid, o))
}

/// The email link opens a page with a button. Mail scanners that open links
/// don't confirm anything; only the button (a POST) does.
async fn confirm_page(
    State(st): State<AppState>,
    Path((order_id, token)): Path<(Uuid, String)>,
) -> Response {
    let Some((_, o)) = load_for_link(&st, order_id, &token).await else {
        return (
            StatusCode::NOT_FOUND,
            page(
                "Link not valid",
                "<h1>This link isn't valid</h1><p>Please call us to confirm your order.</p>",
            ),
        )
            .into_response();
    };
    let reference = order_ref(o.order_number, order_id);
    if o.status != "awaiting_confirmation" {
        return page("Order", &format!("<h1>Order {reference}</h1><p>This order doesn't need confirming any more (status: {}).</p>", escape(&o.status))).into_response();
    }
    page(
        "Confirm order",
        &format!(
            "<h1>Confirm order {reference}</h1><p>{} &middot; total {} incl. VAT</p>\
             <form method=post><input type=hidden name=ok value=1><button>Confirm order</button></form>",
            escape(o.business_name.as_deref().unwrap_or("")),
            domain::format_rand(o.total_cents)
        ),
    )
    .into_response()
}

#[derive(Deserialize)]
pub struct ConfirmForm {
    #[allow(dead_code)]
    ok: Option<String>,
}

async fn confirm_submit(
    State(st): State<AppState>,
    Path((order_id, token)): Path<(Uuid, String)>,
    Form(_f): Form<ConfirmForm>,
) -> Response {
    let Some((sid, o)) = load_for_link(&st, order_id, &token).await else {
        return (
            StatusCode::NOT_FOUND,
            page("Link not valid", "<h1>This link isn't valid</h1>"),
        )
            .into_response();
    };
    let reference = order_ref(o.order_number, order_id);
    let result: Result<bool, sqlx::Error> = async {
        let mut tx = db::begin_tenant(&st.pool, sid).await?;
        let ok = m::confirm_order(&mut tx, order_id, "email").await?;
        if ok {
            crate::accounting_hooks::order_confirmed(&mut tx, sid, order_id).await?;
        }
        tx.commit().await?;
        Ok(ok)
    }
    .await;
    match result {
        Ok(true) => page(
            "Confirmed",
            &format!("<h1>Thank you!</h1><p>Order {reference} is confirmed.</p>"),
        )
        .into_response(),
        Ok(false) => page(
            "Order",
            &format!(
                "<h1>Order {reference}</h1><p>This order was already confirmed or changed.</p>"
            ),
        )
        .into_response(),
        Err(e) => {
            tracing::error!(error = %e, "email confirm failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                page(
                    "Sorry",
                    "<h1>Something went wrong</h1><p>Please try again or call us.</p>",
                ),
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons() {
        let id = Uuid::new_v4();
        let (a, o) = parse_button(&format!("confirm:{id}"), "Confirm");
        assert!(matches!(a, Some(Action::Confirm)));
        assert_eq!(o, Some(id));
        let (a, o) = parse_button("Change something", "Change something");
        assert!(matches!(a, Some(Action::Change)));
        assert_eq!(o, None);
        let (a, _) = parse_button("Bevestig", "Bevestig");
        assert!(matches!(a, Some(Action::Confirm)));
        assert!(parse_button("Unsubscribe", "Unsubscribe").0.is_none());
    }
}
