#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Queue behaviour against a real Postgres.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use jobs::{JobError, enqueue, run_once};
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn dedupe_retry_and_give_up(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    let first = enqueue(&mut conn, "t", &json!({"n": 1}), None, Some("k1"))
        .await
        .unwrap();
    let again = enqueue(&mut conn, "t", &json!({"n": 1}), None, Some("k1"))
        .await
        .unwrap();
    assert!(first.is_some());
    assert!(again.is_none(), "same dedupe key is queued once");
    sqlx::query("update jobs set max_attempts = 2")
        .execute(&pool)
        .await
        .unwrap();

    let queues = vec!["t".to_string()];
    let runs = Arc::new(AtomicUsize::new(0));
    let r = runs.clone();
    let handler = move |_job| {
        let r = r.clone();
        async move {
            r.fetch_add(1, Ordering::SeqCst);
            Err::<(), _>(JobError::Retry("provider down".into()))
        }
    };
    assert!(run_once(&pool, &queues, &handler).await.unwrap());
    // Scheduled in the future: nothing to do right now.
    assert!(!run_once(&pool, &queues, &handler).await.unwrap());
    sqlx::query("update jobs set run_at = now()")
        .execute(&pool)
        .await
        .unwrap();
    assert!(run_once(&pool, &queues, &handler).await.unwrap());
    let (failed, err): (bool, Option<String>) =
        sqlx::query_as("select failed_at is not null, last_error from jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(failed, "gave up after max_attempts");
    assert!(err.unwrap().contains("provider down"));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn success_marks_done_and_skip_locked(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    for i in 0..3 {
        enqueue(&mut conn, "t", &json!({"n": i}), None, None)
            .await
            .unwrap();
    }
    let queues = vec!["t".to_string()];
    // Two workers at once never take the same job.
    let a = jobs::claim(&pool, &queues, std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let b = jobs::claim(&pool, &queues, std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(a.id, b.id);
    jobs::complete(&pool, a.id).await.unwrap();
    let ok = |_job| async { Ok::<(), JobError>(()) };
    assert!(run_once(&pool, &queues, &ok).await.unwrap());
    assert!(
        !run_once(&pool, &queues, &ok).await.unwrap(),
        "b is still locked"
    );
    let done: i64 = sqlx::query_scalar("select count(*) from jobs where done_at is not null")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(done, 2);
}
