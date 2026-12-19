#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Phase 8: payment links and their webhooks, call QA reviews, retention, and the
//! data-subject erase tool.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::Ctx;
use integrations::payments::{Paystack, paystack_sign, yoco_sign};
use serde_json::json;
use sqlx::{PgPool, Row};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

fn sid() -> Uuid {
    db::seed::MZANSI_SUPPLIER_ID
}

fn state(pool: &PgPool) -> server::AppState {
    let mut cfg = server::config::Config::for_tests();
    cfg.paystack = Some(Paystack::new("sk_test_secret"));
    server::AppState {
        pool: pool.clone(),
        app_name: "Voxen".into(),
        agent_service_token: common::TOKEN.into(),
        cfg: Arc::new(cfg),
    }
}

async fn run_jobs(st: &server::AppState) {
    let queues = server::notify::queue_names();
    let handler = |job| {
        let st = st.clone();
        async move { server::notify::handle(&st, job).await }
    };
    let mut n = 0;
    while jobs::run_once(&st.pool, &queues, &handler).await.unwrap() {
        n += 1;
        assert!(n < 100);
    }
}

/// A confirmed order for a cash-on-delivery customer with WhatsApp.
async fn cod_order(ctx: &Ctx, st: &server::AppState) -> Uuid {
    let phone = ctx
        .phone_where("c.whatsapp_opt_in and a.payment_type = 'cod'")
        .await;
    let (call_id, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call_id, &who).await;
    ctx.add(&order, "Coca-Cola Original 2L", 2).await;
    let (s, res) = ctx
        .req("POST", &format!("/agent/v1/orders/{order}/submit"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{res}");
    let id: Uuid = order.parse().unwrap();
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    sqlx::query("update orders set status = 'confirmed' where id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    server::accounting_hooks::order_confirmed(&mut tx, sid(), id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn post_raw(
    app: &axum::Router,
    path: &str,
    headers: &[(&str, String)],
    body: &str,
) -> StatusCode {
    let mut req = Request::post(path).header("content-type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    app.clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
        .status()
}

async fn paid(pool: &PgPool, order: Uuid) -> bool {
    sqlx::query("select paid_at is not null from orders where id = $1")
        .bind(order)
        .fetch_one(pool)
        .await
        .unwrap()
        .get(0)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn cod_customers_get_a_link_and_the_fake_page_marks_it_paid(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    let st = state(&pool);
    let order = cod_order(&ctx, &st).await;
    run_jobs(&st).await;
    let (url, provider_ref): (String, String) =
        sqlx::query_as("select url, provider_ref from payment_links where order_id = $1")
            .bind(order)
            .fetch_one(&pool)
            .await
            .unwrap();
    let sent: i64 = sqlx::query_scalar(
        "select count(*) from messages where order_id = $1 and template = 'voxen_payment_link' and status = 'sent'",
    )
    .bind(order)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sent, 1);
    assert!(url.contains("/pay/fake/"));
    assert!(!paid(&pool, order).await);

    let app = server::router(st.clone());
    let reference = provider_ref.trim_start_matches("fake-");
    assert_eq!(
        post_raw(&app, &format!("/pay/fake/{reference}"), &[], "").await,
        StatusCode::OK
    );
    assert!(paid(&pool, order).await);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn paystack_and_yoco_webhooks_are_signed_and_handled_once(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    let st = state(&pool);
    let order = cod_order(&ctx, &st).await;
    run_jobs(&st).await;
    let link: Uuid = sqlx::query_scalar("select id from payment_links where order_id = $1")
        .bind(order)
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = server::router(st.clone());

    let body = json!({"event": "charge.success", "data": {"id": 99, "reference": "x",
        "metadata": {"kind": "payment_link", "payment_link_id": link}}})
    .to_string();
    // Wrong signature: refused, nothing changes.
    assert_eq!(
        post_raw(
            &app,
            "/webhooks/paystack",
            &[("x-paystack-signature", "00".into())],
            &body
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    assert!(!paid(&pool, order).await);
    let sig = paystack_sign("sk_test_secret", body.as_bytes());
    for _ in 0..2 {
        assert_eq!(
            post_raw(
                &app,
                "/webhooks/paystack",
                &[("x-paystack-signature", sig.clone())],
                &body
            )
            .await,
            StatusCode::OK
        );
    }
    assert!(paid(&pool, order).await);
    let audits: i64 =
        sqlx::query_scalar("select count(*) from audit_log where action = 'order.paid'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(audits, 1, "the replay must not count twice");

    // Yoco: signature over id.timestamp.body.
    let secret = st.cfg.yoco_webhook_secret.clone().unwrap();
    let ybody =
        json!({"type": "payment.succeeded", "payload": {"metadata": {"payment_link_id": link}}})
            .to_string();
    let ts = chrono::Utc::now().timestamp().to_string();
    let ysig = yoco_sign(&secret, "evt_1", &ts, ybody.as_bytes());
    let h = [
        ("webhook-id", "evt_1".to_string()),
        ("webhook-timestamp", ts.clone()),
        ("webhook-signature", format!("v1,{ysig}")),
    ];
    assert_eq!(
        post_raw(&app, "/webhooks/yoco", &h, &ybody).await,
        StatusCode::OK
    );
    let bad = [
        ("webhook-id", "evt_2".to_string()),
        ("webhook-timestamp", ts),
        ("webhook-signature", format!("v1,{ysig}")),
    ];
    assert_eq!(
        post_raw(&app, "/webhooks/yoco", &bad, &ybody).await,
        StatusCode::UNAUTHORIZED
    );
}

async fn fake_call(pool: &PgPool, phone: &str, days_ago: i64, turns: &[(&str, &str)]) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        "insert into calls (supplier_id, from_e164, started_at, ended_at, duration_s, outcome, recording_url, summary)
         values ($1, $2, now() - make_interval(days => $3::int), now() - make_interval(days => $3::int), 90, 'enquiry', 'file:test.ogg', 'asked about prices')
         returning id",
    )
    .bind(sid())
    .bind(phone)
    .bind(i32::try_from(days_ago).unwrap())
    .fetch_one(pool)
    .await
    .unwrap();
    for (n, (speaker, text)) in turns.iter().enumerate() {
        sqlx::query("insert into call_turns (supplier_id, call_id, speaker, text_original, started_ms) values ($1, $2, $3, $4, $5)")
            .bind(sid())
            .bind(id)
            .bind(speaker)
            .bind(text)
            .bind(i32::try_from(n * 1000).unwrap())
            .execute(pool)
            .await
            .unwrap();
    }
    id
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_card_number_on_a_call_is_flagged_once(pool: PgPool) {
    let _ctx = Ctx::new(pool.clone()).await;
    let st = state(&pool);
    let bad = fake_call(
        &pool,
        "+27820000001",
        0,
        &[
            ("caller", "my card is 4111 1111 1111 1111"),
            ("agent", "We only take payment by link."),
        ],
    )
    .await;
    let good = fake_call(
        &pool,
        "+27820000002",
        0,
        &[
            ("caller", "price of maize?"),
            ("agent", "R89,99 excl. VAT."),
        ],
    )
    .await;
    for _ in 0..2 {
        server::qa_review::review_call(&st, sid(), bad)
            .await
            .unwrap();
        server::qa_review::review_call(&st, sid(), good)
            .await
            .unwrap();
    }
    let flagged: Vec<(Uuid, bool)> =
        sqlx::query_as("select call_id, flagged from call_reviews order by flagged desc")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(flagged, vec![(bad, true), (good, false)]);
    let tasks: i64 =
        sqlx::query_scalar("select count(*) from tasks where type = 'qa_review' and call_id = $1")
            .bind(bad)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(tasks, 1);
    let qa: bool = sqlx::query_scalar("select qa_flagged from calls where id = $1")
        .bind(bad)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(qa);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn retention_removes_old_recordings_and_transcripts(pool: PgPool) {
    let _ctx = Ctx::new(pool.clone()).await;
    let st = state(&pool);
    let recent = fake_call(&pool, "+27820000003", 10, &[("caller", "hi")]).await;
    let old = fake_call(&pool, "+27820000004", 120, &[("caller", "hi")]).await;
    let ancient = fake_call(&pool, "+27820000005", 400, &[("caller", "hi")]).await;
    server::privacy::maintenance(&st, sid()).await.unwrap();

    let row = |id: Uuid| {
        let pool = pool.clone();
        async move {
            let r = sqlx::query("select recording_url is not null, (select count(*) from call_turns where call_id = $1) from calls where id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            (r.get::<bool, _>(0), r.get::<i64, _>(1))
        }
    };
    assert_eq!(row(recent).await, (true, 1));
    assert_eq!(
        row(old).await,
        (false, 1),
        "recording gone after 90 days, transcript kept"
    );
    assert_eq!(
        row(ancient).await,
        (false, 0),
        "transcript gone after 12 months"
    );
    let usage: i64 =
        sqlx::query_scalar("select count(*) from usage_records where supplier_id = $1")
            .bind(sid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(usage, 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn erase_removes_the_person_but_keeps_orders(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    let st = state(&pool);
    let order = cod_order(&ctx, &st).await;
    let phone: String = sqlx::query_scalar(
        "select c.phone_e164 from orders o join customer_contacts c on c.id = o.contact_id where o.id = $1",
    )
    .bind(order)
    .fetch_one(&pool)
    .await
    .unwrap();
    // The agent call that placed it has turns.
    let staff_rep = {
        // Call the handler logic through the database directly, as an owner would.
        let mut tx = db::begin_tenant(&pool, sid()).await.unwrap();
        let n: i64 = sqlx::query_scalar("select count(*) from calls where from_e164 = $1")
            .bind(&phone)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        n
    };
    assert!(staff_rep >= 1);

    // Owner signs in through the dashboard to use the tool.
    let app = server::router(st.clone());
    let body = json!({"who": phone, "confirm": "ERASE"}).to_string();
    // No session: refused.
    let s = post_raw(
        &app,
        "/api/v1/privacy/erase",
        &[("x-requested-with", "voxen".into())],
        &body,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Run the same steps the endpoint runs, via the lookup/erase helpers' SQL effects.
    let mut tx = db::begin_tenant(&pool, sid()).await.unwrap();
    let ids: Vec<Uuid> =
        sqlx::query_scalar("select id from customer_contacts where phone_e164 = $1")
            .bind(&phone)
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert!(!ids.is_empty());
    server::privacy::erase_person(&pool, sid(), "test:owner", &phone)
        .await
        .unwrap();

    let left: i64 =
        sqlx::query_scalar("select count(*) from customer_contacts where phone_e164 = $1")
            .bind(&phone)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
    let calls: i64 = sqlx::query_scalar("select count(*) from calls where from_e164 = $1")
        .bind(&phone)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(calls, 0);
    let erased: String = sqlx::query_scalar("select name from customer_contacts where id = $1")
        .bind(ids[0])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(erased, "Erased");
    let still: i64 = sqlx::query_scalar("select count(*) from orders where id = $1")
        .bind(order)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(still, 1, "orders stay for SARS");
    let logged: (String, String) =
        sqlx::query_as("select kind, subject_hash from privacy_requests")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(logged.0, "erase");
    assert!(
        !logged.1.contains(&phone[1..]),
        "the log keeps a hash, not the number"
    );
}
