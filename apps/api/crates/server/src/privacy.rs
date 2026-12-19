//! Phase 8: POPIA. Retention (recordings and transcripts are deleted on schedule)
//! and the data-subject tool (find and erase everything about one phone number or email).
//!
//! Orders and tax invoices are kept: SARS requires records for five years. Erasing a
//! person removes their name and contact details, recordings, transcripts and message
//! addresses; the order keeps the business account and amounts.

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use integrations::crypto::sha256_hex;
use jobs::JobError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::Staff;

/// Recordings are kept this many days unless the supplier chooses 30 to 365.
pub const DEFAULT_RECORDING_DAYS: i64 = 90;
/// Transcripts (and call summaries) are kept 12 months.
pub const TRANSCRIPT_DAYS: i64 = 365;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/privacy/lookup", post(lookup))
        .route("/api/v1/privacy/erase", post(erase))
}

fn recordings_dir() -> std::path::PathBuf {
    std::env::var("RECORDINGS_DIR")
        .unwrap_or_else(|_| ".recordings".into())
        .into()
}

/// Deletes a local recording file. Cloud (https) recordings are removed by the
/// storage account's own lifecycle rule (see infra/azure).
async fn delete_recording_file(url: &str) {
    if url.starts_with("https://") {
        return;
    }
    let name = url.strip_prefix("file:").unwrap_or(url);
    if name.contains('/') || name.contains("..") || name.contains('\\') || name.is_empty() {
        return;
    }
    if let Err(e) = tokio::fs::remove_file(recordings_dir().join(name)).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, "could not delete a recording file");
    }
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct RetentionCounts {
    pub recordings_deleted: usize,
    pub transcripts_deleted: usize,
    pub links_expired: u64,
}

/// Daily housekeeping for one supplier: retention, expired payment links, usage.
///
/// # Errors
/// Database error.
pub async fn run_retention(
    conn: &mut PgConnection,
    now: DateTime<Utc>,
) -> Result<RetentionCounts, sqlx::Error> {
    let days = sqlx::query_scalar!(
        "select (settings->>'recording_retention_days')::bigint from suppliers where id = current_supplier_id()"
    )
    .fetch_optional(&mut *conn)
    .await?
    .flatten()
    .unwrap_or(DEFAULT_RECORDING_DAYS)
    .clamp(30, 365);
    let recordings_deleted = usize::try_from(
        sqlx::query!(
            "update calls set recording_url = null, recording_deleted_at = $1
             where recording_url is not null and started_at < $1::timestamptz - make_interval(days => $2::int)",
            now,
            i32::try_from(days).unwrap_or(90)
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),
    )
    .unwrap_or(0);
    let transcripts = sqlx::query_scalar!(
        r#"update calls set summary = null, transcript_deleted_at = $1
           where transcript_deleted_at is null and started_at < $1::timestamptz - make_interval(days => $2::int)
           returning id"#,
        now,
        i32::try_from(TRANSCRIPT_DAYS).unwrap_or(365)
    )
    .fetch_all(&mut *conn)
    .await?;
    if !transcripts.is_empty() {
        sqlx::query!(
            "delete from call_turns where call_id = any($1)",
            &transcripts
        )
        .execute(&mut *conn)
        .await?;
    }
    let links_expired = sqlx::query!(
        "update payment_links set status = 'expired' where status = 'open' and created_at < $1::timestamptz - interval '14 days'",
        now
    )
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(RetentionCounts {
        recordings_deleted,
        transcripts_deleted: transcripts.len(),
        links_expired,
    })
}

/// Job: the daily run for one supplier.
///
/// # Errors
/// Retry on database errors.
pub async fn maintenance(st: &AppState, sid: Uuid) -> Result<(), JobError> {
    let now = Utc::now();
    let mut tx = db::begin_tenant(&st.pool, sid)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    // File names before they're cleared.
    let files: Vec<String> = sqlx::query_scalar!(
        r#"select recording_url as "url!" from calls where recording_url is not null
           and started_at < $1::timestamptz - make_interval(days => coalesce(
             (select least(greatest((settings->>'recording_retention_days')::int, 30), 365) from suppliers where id = $2),
             90))"#,
        now,
        sid
    )
    .fetch_all(&mut *tx)
    .await?;
    let counts = run_retention(&mut tx, now).await?;
    crate::billing::record_usage(&mut tx, sid, now).await?;
    tx.commit().await?;
    for f in &files {
        delete_recording_file(f).await;
    }
    tracing::info!(%sid, ?counts, "daily maintenance done");
    Ok(())
}

/// Queues the daily run for every supplier (once per SAST day).
///
/// # Errors
/// Database error.
pub async fn queue_daily(st: &AppState, now: DateTime<Utc>) -> Result<usize, sqlx::Error> {
    let day = (now + chrono::Duration::hours(2)).date_naive();
    let mut conn = st.pool.acquire().await?;
    let ids: Vec<Uuid> = sqlx::query_scalar!("select id from suppliers")
        .fetch_all(&mut *conn)
        .await?;
    for id in &ids {
        jobs::enqueue(
            &mut conn,
            jobs::queues::MAINTENANCE,
            &json!({"supplier_id": id}),
            None,
            Some(&format!("maintenance:{id}:{day}")),
        )
        .await?;
    }
    Ok(ids.len())
}

// ---------- data-subject requests ----------

#[derive(Debug, Deserialize, ToSchema)]
pub struct SubjectReq {
    /// Phone number in any South African format, or an email address.
    pub who: String,
    /// For erase: must be the word ERASE.
    pub confirm: Option<String>,
}

#[derive(Debug, Serialize, ToSchema, Default)]
pub struct SubjectContact {
    pub id: Uuid,
    pub name: String,
    pub business_name: Option<String>,
}

#[derive(Debug, Serialize, ToSchema, Default)]
pub struct SubjectReport {
    /// What we searched for, as stored (e.g. +27821234567).
    pub matched: String,
    pub contacts: Vec<SubjectContact>,
    pub calls: i64,
    pub recordings: i64,
    pub transcript_lines: i64,
    pub messages: i64,
    /// Orders are kept for SARS (5 years); erasing only unlinks the person.
    pub orders: i64,
}

fn normalise(who: &str) -> Result<String, ApiError> {
    let w = who.trim();
    if w.contains('@') {
        return Ok(w.to_lowercase());
    }
    domain::normalize_phone(w).ok_or_else(|| {
        ApiError::BadRequest("Enter a phone number (e.g. 082 123 4567) or an email address.".into())
    })
}

async fn report(conn: &mut PgConnection, who: &str) -> Result<SubjectReport, sqlx::Error> {
    let contacts = sqlx::query_as!(
        SubjectContact,
        r#"select c.id as "id!", c.name as "name!", a.business_name as "business_name?" from customer_contacts c
           left join customer_accounts a on a.id = c.customer_account_id
           where c.phone_e164 = $1 or lower(c.email) = $1"#,
        who
    )
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = contacts.iter().map(|c| c.id).collect();
    let r = sqlx::query!(
        r#"select
             (select count(*) from calls where from_e164 = $1) as "calls!",
             (select count(*) from calls where from_e164 = $1 and recording_url is not null) as "recordings!",
             (select count(*) from call_turns t join calls c on c.id = t.call_id where c.from_e164 = $1) as "turns!",
             (select count(*) from messages where "to" = $1 or contact_id = any($2)) as "messages!",
             (select count(*) from orders where contact_id = any($2)) as "orders!""#,
        who,
        &ids
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(SubjectReport {
        matched: who.into(),
        contacts,
        calls: r.calls,
        recordings: r.recordings,
        transcript_lines: r.turns,
        messages: r.messages,
        orders: r.orders,
    })
}

async fn log_request(
    conn: &mut PgConnection,
    sid: Uuid,
    actor: &str,
    kind: &str,
    who: &str,
    rep: &SubjectReport,
) -> Result<(), sqlx::Error> {
    // Store a hash, not the number: the log must not keep what was erased.
    sqlx::query!(
        "insert into privacy_requests (supplier_id, kind, subject_hash, actor, summary) values ($1, $2, $3, $4, $5)",
        sid,
        kind,
        sha256_hex(who),
        actor,
        json!({"contacts": rep.contacts.len(), "calls": rep.calls, "messages": rep.messages, "orders": rep.orders})
    )
    .execute(&mut *conn)
    .await?;
    db::dash::audit(conn, sid, actor, &format!("privacy.{kind}"), "person", None).await
}

/// Everything Voxen holds about one phone number or email (owner only).
#[utoipa::path(post, path = "/api/v1/privacy/lookup", request_body = SubjectReq, responses((status = 200, body = SubjectReport)), tag = "dashboard")]
pub async fn lookup(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<SubjectReq>,
) -> ApiResult<SubjectReport> {
    staff.require(&[])?;
    let who = normalise(&req.who)?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    let rep = report(&mut tx, &who).await?;
    log_request(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "lookup",
        &who,
        &rep,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(rep))
}

/// Erases one person: contact details, recordings, transcripts, message addresses.
/// Orders and invoices stay (SARS), without the person's name.
#[utoipa::path(post, path = "/api/v1/privacy/erase", request_body = SubjectReq, responses((status = 200, body = SubjectReport)), tag = "dashboard")]
pub async fn erase(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<SubjectReq>,
) -> ApiResult<SubjectReport> {
    staff.require(&[])?;
    if req.confirm.as_deref() != Some("ERASE") {
        return Err(ApiError::BadRequest("Type ERASE to confirm.".into()));
    }
    let who = normalise(&req.who)?;
    Ok(Json(
        erase_person(&st.pool, staff.supplier_id, &staff.actor(), &who).await?,
    ))
}

/// Erases one person (already normalised phone or lower-case email) for a supplier.
///
/// # Errors
/// Database error.
pub async fn erase_person(
    pool: &sqlx::PgPool,
    sid: Uuid,
    actor: &str,
    who: &str,
) -> Result<SubjectReport, ApiError> {
    let mut tx = db::begin_tenant(pool, sid).await?;
    let rep = report(&mut tx, who).await?;
    let ids: Vec<Uuid> = rep.contacts.iter().map(|c| c.id).collect();
    let files: Vec<String> = sqlx::query_scalar!(
        r#"select recording_url as "u!" from calls where from_e164 = $1 and recording_url is not null"#,
        who
    )
    .fetch_all(&mut *tx)
    .await?;
    let calls: Vec<Uuid> = sqlx::query_scalar!(
        "update calls set from_e164 = null, summary = null, recording_url = null,
           recording_deleted_at = coalesce(recording_deleted_at, now()), transcript_deleted_at = now()
         where from_e164 = $1 returning id",
        who
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query!("delete from call_turns where call_id = any($1)", &calls)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        r#"update messages set "to" = 'erased' where "to" = $1 or contact_id = any($2)"#,
        who,
        &ids
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update customer_contacts set name = 'Erased', phone_e164 = null, email = null,
           whatsapp_opt_in = false, can_order = false, erased_at = now()
         where id = any($1)",
        &ids
    )
    .execute(&mut *tx)
    .await?;
    log_request(&mut tx, sid, actor, "erase", who, &rep).await?;
    tx.commit().await?;
    for f in &files {
        delete_recording_file(f).await;
    }
    Ok(rep)
}
