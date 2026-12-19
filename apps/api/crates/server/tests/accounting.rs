#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Phase 7: accounting sync and order writes (against the in-memory fake), SARS tax
//! invoices with gap-free numbers, and credit note limits.

mod common;

use axum::http::StatusCode;
use common::Ctx;
use integrations::accounting::FakeAccounting;
use serde_json::json;
use sqlx::{PgPool, Row};
use std::sync::Arc;
use uuid::Uuid;

fn state(ctx: &Ctx, fake: &FakeAccounting) -> server::AppState {
    let mut cfg = server::config::Config::for_tests();
    cfg.accounting_fake = Some(fake.clone());
    server::AppState {
        pool: ctx.pool.clone(),
        app_name: "Voxen".into(),
        agent_service_token: common::TOKEN.into(),
        cfg: Arc::new(cfg),
    }
}

fn sid() -> Uuid {
    db::seed::MZANSI_SUPPLIER_ID
}

async fn connect_fake_sage(st: &server::AppState) {
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    db::accounting::save_sage(&mut tx, sid(), b"u", b"p", "1", "Fake Books (test)")
        .await
        .unwrap();
    // Customers already exist in the books (as after a first sync).
    sqlx::query("update customer_accounts set external_ref = 'ext-' || account_code")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn run_jobs(st: &server::AppState) -> usize {
    let queues = server::notify::queue_names();
    let handler = |job| {
        let st = st.clone();
        async move { server::notify::handle(&st, job).await }
    };
    let mut n = 0;
    while jobs::run_once(&st.pool, &queues, &handler).await.unwrap() {
        n += 1;
        assert!(n < 100, "job loop");
    }
    n
}

/// Places an order through the agent and marks it confirmed the way staff would.
async fn confirmed_order(ctx: &Ctx, st: &server::AppState) -> Uuid {
    let phone = ctx.phone_where("a.payment_type = 'account'").await;
    let (call_id, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call_id, &who).await;
    ctx.add(&order, "Coca-Cola Original 2L", 3).await;
    ctx.add(&order, "Iwisa Super Maize Meal 10kg", 2).await;
    let (s, res) = ctx
        .req("POST", &format!("/agent/v1/orders/{order}/submit"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{res}");
    let id: Uuid = order.parse().unwrap();
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    sqlx::query("update orders set status = 'confirmed', confirmed_at = now() where id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    server::accounting::order_confirmed(&mut tx, sid(), id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn dispatch(st: &server::AppState, id: Uuid) {
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    sqlx::query("update orders set status = 'dispatched', dispatched_at = now() where id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    server::accounting::order_dispatched(&mut tx, sid(), id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn acct_status(pool: &PgPool, id: Uuid) -> String {
    sqlx::query("select accounting_status from orders where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
        .get(0)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn sync_is_idempotent(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let fake = FakeAccounting::with_sample_data();
    let st = state(&ctx, &fake);
    connect_fake_sage(&st).await;
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    let c = db::accounting::active_connection(&mut tx)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();

    let first = server::accounting::run_sync(&st, sid(), &c).await.unwrap();
    assert_eq!(first.customers_added, 1, "{first:?}");
    assert_eq!(first.products_added, 1, "{first:?}");
    let second = server::accounting::run_sync(&st, sid(), &c).await.unwrap();
    assert_eq!(
        (
            second.customers_added,
            second.customers_updated,
            second.contacts_added,
            second.products_added,
            second.products_updated,
            second.prices_updated,
            second.stock_updated
        ),
        (0, 0, 0, 0, 0, 0, 0),
        "{second:?}"
    );

    // A changed balance comes through on the next sync.
    fake.lock().customers[0].balance_cents = Some(300_000);
    let third = server::accounting::run_sync(&st, sid(), &c).await.unwrap();
    assert_eq!(third.customers_updated, 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn confirmed_order_is_written_then_invoiced(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let fake = FakeAccounting::default();
    let st = state(&ctx, &fake);
    connect_fake_sage(&st).await;
    let id = confirmed_order(&ctx, &st).await;
    assert_eq!(acct_status(&ctx.pool, id).await, "pending");
    run_jobs(&st).await;
    let err: Option<String> =
        sqlx::query_scalar("select accounting_error from orders where id = $1")
            .bind(id)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
    assert_eq!(acct_status(&ctx.pool, id).await, "sent", "{err:?}");
    assert_eq!(fake.lock().written.len(), 1);

    dispatch(&st, id).await;
    run_jobs(&st).await;
    assert_eq!(acct_status(&ctx.pool, id).await, "invoiced");
    let kinds: Vec<String> = fake.lock().written.iter().map(|w| w.0.clone()).collect();
    assert_eq!(kinds.len(), 2, "{kinds:?}");

    // Running the same job again writes nothing new.
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    server::accounting::requeue_push(&mut tx, sid(), id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    run_jobs(&st).await;
    assert_eq!(fake.lock().written.len(), 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn accounting_down_makes_a_task_after_three_tries(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let fake = FakeAccounting::default();
    fake.lock().down = true;
    let st = state(&ctx, &fake);
    connect_fake_sage(&st).await;
    let id = confirmed_order(&ctx, &st).await;
    let tasks = || async {
        sqlx::query_scalar::<_, i64>("select count(*) from tasks where type = 'accounting'")
            .fetch_one(&ctx.pool)
            .await
            .unwrap()
    };
    for attempts in 1..=2 {
        let job = jobs::Job {
            id: Uuid::new_v4(),
            queue: "accounting_push_order".into(),
            payload: json!({}),
            attempts,
            max_attempts: 10,
        };
        assert!(
            server::accounting::push_order(&st, sid(), id, &job)
                .await
                .is_err()
        );
        assert_eq!(tasks().await, 0, "no task yet after {attempts} tries");
    }
    let job = jobs::Job {
        id: Uuid::new_v4(),
        queue: "accounting_push_order".into(),
        payload: json!({}),
        attempts: 3,
        max_attempts: 10,
    };
    assert!(matches!(
        server::accounting::push_order(&st, sid(), id, &job).await,
        Err(jobs::JobError::Retry(_))
    ));
    assert_eq!(tasks().await, 1);
    assert_eq!(acct_status(&ctx.pool, id).await, "failed");
    // A fourth failure doesn't make a second task.
    let job = jobs::Job { attempts: 4, ..job };
    let _ = server::accounting::push_order(&st, sid(), id, &job).await;
    assert_eq!(tasks().await, 1);

    // Back up: the next try goes through.
    fake.lock().down = false;
    let job = jobs::Job { attempts: 5, ..job };
    server::accounting::push_order(&st, sid(), id, &job)
        .await
        .unwrap();
    assert_eq!(acct_status(&ctx.pool, id).await, "sent");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn voxen_invoices_are_numbered_without_gaps_and_cannot_change(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let fake = FakeAccounting::default();
    let st = state(&ctx, &fake);
    let a = confirmed_order(&ctx, &st).await;
    let b = confirmed_order(&ctx, &st).await;
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    let (ia, new_a) = server::invoices::issue_for_order(&mut tx, sid(), a)
        .await
        .unwrap();
    let (ib, _) = server::invoices::issue_for_order(&mut tx, sid(), b)
        .await
        .unwrap();
    let (again, new_again) = server::invoices::issue_for_order(&mut tx, sid(), a)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(new_a && !new_again);
    assert_eq!(ia, again);
    let nums: Vec<i64> =
        sqlx::query_scalar("select number from invoices where id = any($1) order by number")
            .bind(vec![ia, ib])
            .fetch_all(&ctx.pool)
            .await
            .unwrap();
    assert_eq!(nums, vec![1, 2]);

    let changed = sqlx::query("update invoices set total_cents = 1 where id = $1")
        .bind(ia)
        .execute(&ctx.pool)
        .await;
    assert!(changed.is_err(), "invoices must be immutable");

    // Credit notes can't return more than was invoiced.
    let mut tx = db::begin_tenant(&st.pool, sid()).await.unwrap();
    let ok = server::invoices::issue_credit_note(
        &mut tx,
        sid(),
        ia,
        &server::invoices::CreditNoteReq {
            lines: vec![server::invoices::CreditLine { line: 0, qty: 2 }],
            reason: "2 returned damaged".into(),
        },
    )
    .await;
    assert!(ok.is_ok(), "{ok:?}");
    let too_many = server::invoices::issue_credit_note(
        &mut tx,
        sid(),
        ia,
        &server::invoices::CreditNoteReq {
            lines: vec![server::invoices::CreditLine { line: 0, qty: 2 }],
            reason: "more".into(),
        },
    )
    .await;
    assert!(
        matches!(too_many, Err(server::invoices::IssueError::NotReady(_))),
        "{too_many:?}"
    );
    tx.commit().await.unwrap();
}
