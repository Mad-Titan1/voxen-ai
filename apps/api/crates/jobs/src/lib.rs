//! Postgres-backed job queue.
//!
//! Jobs live in the `jobs` table. Workers claim one at a time with
//! `FOR UPDATE SKIP LOCKED`, so several workers never run the same job. A failed
//! job is retried with exponential backoff until `max_attempts`, then marked
//! `failed_at` for a person to look at. Enqueue with a `dedupe_key` to make it
//! idempotent: the same key is only ever queued once.

use std::future::Future;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Queue names.
pub mod queues {
    /// Payload: `{"supplier_id", "order_id"}`.
    pub const ORDER_CONFIRMATION: &str = "order_confirmation";
    /// Payload: `{"supplier_id", "order_id"}`. Runs a while after the confirmation.
    pub const CONFIRMATION_CHECK: &str = "confirmation_check";
    /// Payload: `{"supplier_id", "order_id"}`.
    pub const DISPATCH_NOTICE: &str = "dispatch_notice";
    /// Payload: `{"supplier_id", "subject", "body"}`.
    pub const STAFF_ALERT: &str = "staff_alert";
    /// Payload: `{"supplier_id", "order_id"}`. Phase 7.
    pub const ACCOUNTING_PUSH_ORDER: &str = "accounting_push_order";
    /// Payload: `{"supplier_id", "order_id"}`. Phase 7.
    pub const ACCOUNTING_INVOICE: &str = "accounting_invoice";
    /// Payload: `{"supplier_id"}`. Phase 7, scheduled.
    pub const ACCOUNTING_SYNC: &str = "accounting_sync";
    /// Payload: `{"supplier_id", "call_id"}`. Phase 8: QA review of a finished call.
    pub const CALL_REVIEW: &str = "call_review";
    /// Payload: `{"supplier_id"}`. Phase 8: daily retention and usage.
    pub const MAINTENANCE: &str = "maintenance";
    /// Payload: `{"supplier_id", "order_id", "link_id"}`. Phase 8.
    pub const PAYMENT_LINK_NOTICE: &str = "payment_link_notice";
    /// Payload: `{"supplier_id", "invoice_id"}`.
    pub const INVOICE_NOTICE: &str = "invoice_notice";
    /// Payload: `{}`. Phase 8, nightly.
    pub const RETENTION: &str = "retention";
    /// Payload: `{"supplier_id", "call_id"}`. Phase 8.
    pub const CALL_QA: &str = "call_qa";
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: Uuid,
    pub queue: String,
    pub payload: Value,
    pub attempts: i32,
    pub max_attempts: i32,
}

/// What a handler tells the queue when it can't finish.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// Try again later with backoff.
    #[error("retry: {0}")]
    Retry(String),
    /// Don't retry; mark the job failed now.
    #[error("failed: {0}")]
    Fail(String),
}

impl From<sqlx::Error> for JobError {
    fn from(e: sqlx::Error) -> Self {
        Self::Retry(e.to_string())
    }
}

/// Adds a job. Returns `None` when a job with the same `dedupe_key` already exists.
///
/// # Errors
/// Database error.
pub async fn enqueue(
    conn: &mut PgConnection,
    queue: &str,
    payload: &Value,
    run_at: Option<DateTime<Utc>>,
    dedupe_key: Option<&str>,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"insert into jobs (queue, payload, run_at, dedupe_key)
           values ($1, $2, coalesce($3, now()), $4)
           on conflict (dedupe_key) where dedupe_key is not null do nothing
           returning id"#,
        queue,
        payload,
        run_at,
        dedupe_key
    )
    .fetch_optional(conn)
    .await
}

/// Claims the next ready job on any of `queues`, locking it for `lock_for`.
///
/// # Errors
/// Database error.
pub async fn claim(
    pool: &PgPool,
    queues: &[String],
    lock_for: Duration,
) -> Result<Option<Job>, sqlx::Error> {
    let lock_secs = f64::from(u32::try_from(lock_for.as_secs()).unwrap_or(u32::MAX));
    sqlx::query_as!(
        Job,
        r#"update jobs set attempts = attempts + 1,
                  locked_until = now() + make_interval(secs => $2)
           where id = (
             select id from jobs
             where queue = any($1) and done_at is null and failed_at is null
               and run_at <= now() and (locked_until is null or locked_until < now())
             order by run_at
             for update skip locked
             limit 1)
           returning id, queue, payload, attempts, max_attempts"#,
        queues,
        lock_secs
    )
    .fetch_optional(pool)
    .await
}

/// Marks a job done.
///
/// # Errors
/// Database error.
pub async fn complete(pool: &PgPool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update jobs set done_at = now(), locked_until = null, last_error = null where id = $1",
        id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Backoff before retry `attempt` (1-based): 30 s, 1 min, 2 min, ... capped at 1 hour.
#[must_use]
pub fn backoff(attempt: i32) -> Duration {
    let exp = u32::try_from(attempt.clamp(1, 20) - 1).unwrap_or(0);
    Duration::from_secs(30u64.saturating_mul(2u64.saturating_pow(exp)).min(3600))
}

/// Records a failure: schedules a retry, or gives up after `max_attempts` or on `JobError::Fail`.
///
/// # Errors
/// Database error.
pub async fn fail(pool: &PgPool, job: &Job, err: &JobError) -> Result<(), sqlx::Error> {
    let give_up = matches!(err, JobError::Fail(_)) || job.attempts >= job.max_attempts;
    let delay = f64::from(u32::try_from(backoff(job.attempts).as_secs()).unwrap_or(3600));
    sqlx::query!(
        r#"update jobs set last_error = $2, locked_until = null,
                  failed_at = case when $3 then now() else null end,
                  run_at = case when $3 then run_at else now() + make_interval(secs => $4) end
           where id = $1"#,
        job.id,
        err.to_string(),
        give_up,
        delay
    )
    .execute(pool)
    .await?;
    if give_up {
        tracing::error!(job = %job.id, queue = %job.queue, error = %err, "job gave up");
    } else {
        tracing::warn!(job = %job.id, queue = %job.queue, error = %err, attempt = job.attempts, "job will retry");
    }
    Ok(())
}

/// Runs one claimed job through `handler` and records the result.
/// Returns false when there was nothing to do.
///
/// # Errors
/// Database error while claiming or recording.
pub async fn run_once<F, Fut>(
    pool: &PgPool,
    queues: &[String],
    handler: &F,
) -> Result<bool, sqlx::Error>
where
    F: Fn(Job) -> Fut,
    Fut: Future<Output = Result<(), JobError>>,
{
    let Some(job) = claim(pool, queues, Duration::from_secs(300)).await? else {
        return Ok(false);
    };
    match handler(job.clone()).await {
        Ok(()) => complete(pool, job.id).await?,
        Err(e) => fail(pool, &job, &e).await?,
    }
    Ok(true)
}

/// Works the queues until `shutdown` resolves. Sleeps `idle` when there's nothing to do.
pub async fn run_worker<F, Fut, S>(
    pool: PgPool,
    queues: Vec<String>,
    handler: F,
    idle: Duration,
    shutdown: S,
) where
    F: Fn(Job) -> Fut,
    Fut: Future<Output = Result<(), JobError>>,
    S: Future<Output = ()>,
{
    tokio::pin!(shutdown);
    loop {
        let worked = tokio::select! {
            () = &mut shutdown => return,
            r = run_once(&pool, &queues, &handler) => r,
        };
        match worked {
            Ok(true) => {}
            Ok(false) => {
                tokio::select! {
                    () = &mut shutdown => return,
                    () = tokio::time::sleep(idle) => {}
                }
            }
            Err(e) => {
                tracing::error!(error = %e, "job queue error");
                tokio::time::sleep(idle).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_secs(30));
        assert_eq!(backoff(2), Duration::from_secs(60));
        assert_eq!(backoff(4), Duration::from_secs(240));
        assert_eq!(backoff(10), Duration::from_secs(3600));
        assert_eq!(backoff(0), Duration::from_secs(30));
    }
}
