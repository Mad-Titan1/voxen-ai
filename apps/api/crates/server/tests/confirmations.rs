#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Phase 5: confirmation messages, the WhatsApp Confirm button, email links and staff alerts.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::Ctx;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const SECRET: &str = "test-app-secret";

async fn place_order(ctx: &Ctx, cond: &str) -> (String, String) {
    let phone = ctx.phone_where(cond).await;
    let (call_id, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call_id, &who).await;
    ctx.add(&order, "Coca-Cola Original 2L", 2).await;
    let (status, res) = ctx
        .req("POST", &format!("/agent/v1/orders/{order}/submit"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    (order, phone)
}

async fn run_jobs(ctx: &Ctx) -> usize {
    let state = server::AppState::new(ctx.pool.clone(), "Voxen", common::TOKEN);
    let queues = server::notify::queue_names();
    let handler = |job| {
        let st = state.clone();
        async move { server::notify::handle(&st, job).await }
    };
    let mut n = 0;
    while jobs::run_once(&ctx.pool, &queues, &handler).await.unwrap() {
        n += 1;
    }
    n
}

async fn webhook(ctx: &Ctx, body: &Value, secret: &str) -> StatusCode {
    let raw = body.to_string();
    let sig = integrations::whatsapp::sign(secret, raw.as_bytes());
    ctx.app
        .clone()
        .oneshot(
            Request::post("/webhooks/whatsapp")
                .header("content-type", "application/json")
                .header("x-hub-signature-256", sig)
                .body(Body::from(raw))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

fn tap(from: &str, payload: &str, text: &str, context: &str) -> Value {
    json!({"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"messages","value":{
        "messages":[{"from": from.trim_start_matches('+'), "id":"wamid.in","type":"button",
                     "context":{"id": context}, "button":{"payload": payload, "text": text}}]}}]}]})
}

async fn status_of(ctx: &Ctx, order: &str) -> (String, Option<String>) {
    let r = sqlx::query("select status, confirmed_via from orders where id = $1::uuid")
        .bind(order)
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    (r.get(0), r.get(1))
}

async fn count(ctx: &Ctx, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&ctx.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn tapping_confirm_moves_the_order_to_confirmed(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let (order, phone) = place_order(
        &ctx,
        "c.whatsapp_opt_in and a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 1000000",
    )
    .await;
    assert_eq!(status_of(&ctx, &order).await.0, "awaiting_confirmation");

    // The background job sends the WhatsApp (fake provider in tests).
    assert!(run_jobs(&ctx).await >= 1);
    let wamid: String = sqlx::query_scalar(
        "select provider_id from messages where order_id = $1::uuid and channel = 'whatsapp' and status = 'sent'",
    )
    .bind(&order)
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(
        count(&ctx, &format!("select count(*) from jobs where queue = 'confirmation_check' and payload->>'order_id' = '{order}' and run_at > now()")).await,
        1,
        "reminder check is scheduled for later"
    );

    // Bad signature: refused, nothing changes.
    assert_eq!(
        webhook(
            &ctx,
            &tap(&phone, &format!("confirm:{order}"), "Confirm", &wamid),
            "wrong"
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    // A number that isn't on the account can't confirm.
    webhook(
        &ctx,
        &tap(
            "+27829999999",
            &format!("confirm:{order}"),
            "Confirm",
            &wamid,
        ),
        SECRET,
    )
    .await;
    assert_eq!(status_of(&ctx, &order).await.0, "awaiting_confirmation");

    // The customer taps Confirm.
    assert_eq!(
        webhook(
            &ctx,
            &tap(&phone, &format!("confirm:{order}"), "Confirm", &wamid),
            SECRET
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        status_of(&ctx, &order).await,
        ("confirmed".to_string(), Some("whatsapp".to_string()))
    );
    // A second tap does nothing harmful.
    webhook(
        &ctx,
        &tap(&phone, &format!("confirm:{order}"), "Confirm", &wamid),
        SECRET,
    )
    .await;
    assert_eq!(status_of(&ctx, &order).await.0, "confirmed");

    // Delivery status updates the message.
    let status =
        json!({"entry":[{"changes":[{"value":{"statuses":[{"id": wamid, "status":"read"}]}}]}]});
    webhook(&ctx, &status, SECRET).await;
    assert_eq!(
        count(
            &ctx,
            &format!(
                "select count(*) from messages where provider_id = '{wamid}' and status = 'read'"
            )
        )
        .await,
        1
    );

    // Later the reminder check runs and finds nothing to do.
    sqlx::query("update jobs set run_at = now() where queue = 'confirmation_check'")
        .execute(&ctx.pool)
        .await
        .unwrap();
    run_jobs(&ctx).await;
    assert_eq!(
        count(
            &ctx,
            "select count(*) from tasks where type = 'unconfirmed_order'"
        )
        .await,
        0
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn change_button_and_texts_become_staff_tasks(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let (order, phone) = place_order(
        &ctx,
        "c.whatsapp_opt_in and a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 1000000",
    )
    .await;
    run_jobs(&ctx).await;
    // Button payload is only the label: we find the order from the message it belongs to.
    let wamid: String =
        sqlx::query_scalar("select provider_id from messages where order_id = $1::uuid")
            .bind(&order)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
    webhook(
        &ctx,
        &tap(&phone, "Change something", "Change something", &wamid),
        SECRET,
    )
    .await;
    assert_eq!(
        count(
            &ctx,
            "select count(*) from tasks where type = 'order_change'"
        )
        .await,
        1
    );
    let text = json!({"entry":[{"changes":[{"value":{"messages":[
        {"from": phone.trim_start_matches('+'), "id":"wamid.t","type":"text","text":{"body":"Add 2 Jik please"}}]}}]}]});
    webhook(&ctx, &text, SECRET).await;
    assert_eq!(
        count(
            &ctx,
            "select count(*) from tasks where type = 'message' and body like '%Add 2 Jik please%'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &ctx,
            "select count(*) from messages where direction = 'inbound'"
        )
        .await,
        2
    );
    assert!(
        count(
            &ctx,
            "select count(*) from jobs where queue = 'staff_alert'"
        )
        .await
            >= 2
    );
    assert_eq!(status_of(&ctx, &order).await.0, "awaiting_confirmation");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn email_fallback_link_confirms(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let cond = "not c.whatsapp_opt_in and a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 1000000";
    let phone = ctx.phone_where(cond).await;
    sqlx::query("update customer_contacts set email = 'buyer@example.test' where phone_e164 = $1")
        .bind(&phone)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (order, _) = place_order(&ctx, &format!("c.phone_e164 = '{phone}'")).await;
    run_jobs(&ctx).await;
    assert_eq!(
        count(&ctx, &format!("select count(*) from messages where order_id = '{order}' and channel = 'email' and status = 'sent'")).await,
        1
    );

    let cfg = server::config::Config::for_tests();
    let token = server::notify::confirm_token(&cfg.session_secret, order.parse().unwrap());
    let get = |uri: String| {
        let app = ctx.app.clone();
        async move {
            let res = app
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = res.status();
            let body =
                String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
                    .unwrap();
            (status, body)
        }
    };
    let (s, page) = get(format!("/confirm/{order}/{token}")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(page.contains("Confirm order"));
    assert_eq!(
        status_of(&ctx, &order).await.0,
        "awaiting_confirmation",
        "opening the link alone changes nothing"
    );
    let (s, _) = get(format!("/confirm/{order}/{}", "0".repeat(32))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let res = ctx
        .app
        .clone()
        .oneshot(
            Request::post(format!("/confirm/{order}/{token}"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("ok=1"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        status_of(&ctx, &order).await,
        ("confirmed".into(), Some("email".into()))
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn holds_and_no_contact_details_alert_staff(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let (held, _) = place_order(&ctx, "a.overdue_cents > 0").await;
    assert_eq!(status_of(&ctx, &held).await.0, "on_hold");
    assert_eq!(
        count(&ctx, "select count(*) from tasks where type = 'order_hold'").await,
        1
    );
    assert_eq!(
        count(
            &ctx,
            "select count(*) from jobs where queue = 'order_confirmation'"
        )
        .await,
        0
    );

    // No WhatsApp opt-in and no email: staff must phone the customer.
    let (_, _) = place_order(
        &ctx,
        "not c.whatsapp_opt_in and c.email is null and a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 1000000",
    )
    .await;
    run_jobs(&ctx).await;
    assert_eq!(
        count(
            &ctx,
            "select count(*) from tasks where type = 'unconfirmed_order'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &ctx,
            "select count(*) from jobs where queue = 'staff_alert' and done_at is not null"
        )
        .await,
        2,
        "both alerts sent (fake email)"
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn webhook_subscription_check(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let ok = ctx
        .app
        .clone()
        .oneshot(
            Request::get("/webhooks/whatsapp?hub.mode=subscribe&hub.verify_token=test-verify&hub.challenge=123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(
        &ok.into_body().collect().await.unwrap().to_bytes()[..],
        b"123"
    );
    let bad = ctx
        .app
        .clone()
        .oneshot(
            Request::get(
                "/webhooks/whatsapp?hub.mode=subscribe&hub.verify_token=nope&hub.challenge=1",
            )
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::FORBIDDEN);
}
